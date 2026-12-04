//! Native provider setup for a session that has no journal yet.

use std::time::{Duration, Instant};

use omgcode_core::control::ProviderAuth;
use omgcode_core::turn::display_safe_line;
use uuid::Uuid;

use super::chat::models_for_connection;
use super::error::DesktopError;
use super::preferences;
use super::session_connections::{ChosenConnection, SessionRecord, check_model, reasoning_efforts};
use super::settings::connection_view;
use super::settings_changes::{
    ChangeGuard, Confirmation, SettingsPrompt, confirm, requested_choice,
};
use super::wire::{
    ConnectionSourceView, ConnectionView, SessionSetup, SessionSetupChoice, SessionSetupProvider,
};
use super::{DesktopService, Inner};

/// How long a confirmed setup is available for session creation.
const SETUP_LIFETIME: Duration = Duration::from_secs(600);

#[derive(Clone, Eq, PartialEq)]
struct PreparedProvider {
    connection: ConnectionView,
    record: ChosenConnection,
    confirmation: Option<Confirmation>,
}

pub(super) struct PreparedSession {
    id: Uuid,
    issued: Instant,
    target: SessionSetupProvider,
    provider: PreparedProvider,
    model: String,
}

fn inspect_provider(
    inner: &Inner,
    target: &SessionSetupProvider,
) -> Result<PreparedProvider, DesktopError> {
    let store = inner.open_control()?;
    let name = match target {
        SessionSetupProvider::Follow => {
            return Ok(PreparedProvider {
                connection: connection_view(inner, store.as_ref()),
                record: ChosenConnection::Follow {},
                confirmation: None,
            });
        }
        SessionSetupProvider::Default => None,
        SessionSetupProvider::Profile { name } => Some(name.as_str()),
        SessionSetupProvider::Refresh { .. } => {
            return Err(DesktopError::invalid_request(
                "Provider setup cannot refresh itself.",
            ));
        }
    };
    if inner.token.is_fixed() {
        return Err(DesktopError::connection_fixed());
    }
    let (choice, confirmation) = requested_choice(store.as_ref(), name, &inner.endpoint)
        .map_err(|error| DesktopError::from_control(&error))?;
    let record = choice.record(&inner.endpoint);
    let endpoint = match &record {
        ChosenConnection::Follow {} => &inner.endpoint,
        ChosenConnection::Default { endpoint } | ChosenConnection::Profile { endpoint, .. } => {
            endpoint
        }
    };
    let profile = name
        .and_then(|name| store.as_ref()?.provider_profile(name))
        .map(|status| status.profile());
    Ok(PreparedProvider {
        connection: ConnectionView {
            endpoint: display_safe_line(endpoint),
            source: ConnectionSourceView::Active,
            profile: name.map(display_safe_line),
            kind: profile.map(|profile| profile.kind().as_str()),
            subscription: profile
                .is_some_and(|profile| profile.auth() == ProviderAuth::Subscription),
            selectable: true,
        },
        record,
        confirmation: Some(confirmation),
    })
}

impl DesktopService {
    /// Prepare the chosen provider and list its models before creating a
    /// session. A provider picked in the dialog uses the same native
    /// confirmation as a change to an existing session. Following the
    /// current connection needs no second authorization.
    ///
    /// The latest setup is the only one that can be used. Listing is outside
    /// the settings guard. Its failure leaves a valid setup without a list.
    ///
    /// # Errors
    ///
    /// The settings store or confirmation failed, or the provider changed
    /// before the list request was sent.
    pub fn session_setup(
        &self,
        request: SessionSetupProvider,
        prompt: &dyn SettingsPrompt,
    ) -> Result<SessionSetup, DesktopError> {
        let inner = &self.inner;
        let guard = ChangeGuard::take(&inner.settings_change)?;
        let (target, provider) = match request {
            SessionSetupProvider::Refresh { setup_id } => {
                let setup = inner
                    .session_setup
                    .lock()
                    .map_err(|_| DesktopError::poisoned())?;
                let prepared = current_setup(setup.as_ref(), setup_id)?;
                let target = prepared.target.clone();
                let provider = prepared.provider.clone();
                (target, provider)
            }
            target => {
                let provider = inspect_provider(inner, &target)?;
                if let Some(confirmation) = &provider.confirmation {
                    confirm(prompt, confirmation)?;
                }
                (target, provider)
            }
        };
        if inspect_provider(inner, &target)? != provider {
            return Err(DesktopError::stale_revision());
        }
        let model = if target == SessionSetupProvider::Follow {
            preferences::load(&inner.data_root)
                .ok()
                .flatten()
                .map(|saved| saved.model)
                .unwrap_or_default()
        } else {
            String::new()
        };
        let resolved = inner.resolve_connection_choice(Some(&provider.record));
        if resolved.as_ref().is_ok_and(|resolved| {
            display_safe_line(&resolved.connection.endpoint) != provider.connection.endpoint
        }) || inspect_provider(inner, &target)? != provider
        {
            return Err(DesktopError::stale_revision());
        }
        let setup_id = Uuid::new_v4();
        let connection = provider.connection.clone();
        let reasoning_efforts = reasoning_efforts(&connection.endpoint);
        *inner
            .session_setup
            .lock()
            .map_err(|_| DesktopError::poisoned())? = Some(PreparedSession {
            id: setup_id,
            issued: Instant::now(),
            target,
            provider,
            model: model.clone(),
        });
        drop(guard);
        let (models, list_error) =
            match resolved.and_then(|resolved| models_for_connection(&resolved)) {
                Ok(models) => (models, None),
                Err(error) => (
                    Vec::new(),
                    Some(format!("{} ({})", error.message(), error.code())),
                ),
            };
        Ok(SessionSetup {
            setup_id,
            connection,
            model,
            models,
            reasoning_efforts,
            list_error,
        })
    }
}

impl Inner {
    /// Check a choice against the current prepared provider without using it
    /// up: the model is acceptable, the setup is the latest and has not
    /// expired, and the connection takes the effort. A review start calls it
    /// before its long fetch so a choice that is already unusable fails at
    /// once; [`Self::take_session_setup`] checks again when it redeems.
    pub(super) fn check_session_setup(
        &self,
        request: &SessionSetupChoice,
    ) -> Result<(), DesktopError> {
        check_model(&request.model)?;
        let setup = self
            .session_setup
            .lock()
            .map_err(|_| DesktopError::poisoned())?;
        check_choice(current_setup(setup.as_ref(), request.setup_id)?, request)
    }

    /// Validate and take the prepared provider choice. The caller holds the
    /// settings-change guard until it publishes the journal.
    pub(super) fn take_session_setup(
        &self,
        request: SessionSetupChoice,
    ) -> Result<Option<SessionRecord>, DesktopError> {
        check_model(&request.model)?;
        let mut setup = self
            .session_setup
            .lock()
            .map_err(|_| DesktopError::poisoned())?;
        check_choice(current_setup(setup.as_ref(), request.setup_id)?, &request)?;
        let prepared = setup.take().ok_or_else(DesktopError::poisoned)?;
        drop(setup);
        if inspect_provider(self, &prepared.target)? != prepared.provider {
            return Err(DesktopError::stale_revision());
        }
        if prepared.target == SessionSetupProvider::Follow
            && request.model.is_empty()
            && prepared.model.is_empty()
            && request.reasoning_effort.is_none()
        {
            return Ok(None);
        }
        Ok(Some(SessionRecord {
            connection: prepared.provider.record,
            model: request.model,
            reasoning_effort: request.reasoning_effort,
        }))
    }
}

/// Refuse an effort the prepared connection does not take.
fn check_choice(
    prepared: &PreparedSession,
    request: &SessionSetupChoice,
) -> Result<(), DesktopError> {
    if request.reasoning_effort.is_some_and(|effort| {
        !reasoning_efforts(&prepared.provider.connection.endpoint).contains(&effort)
    }) {
        return Err(DesktopError::invalid_request(
            "This connection does not take that reasoning effort.",
        ));
    }
    Ok(())
}

fn current_setup(
    setup: Option<&PreparedSession>,
    setup_id: Uuid,
) -> Result<&PreparedSession, DesktopError> {
    setup
        .filter(|prepared| prepared.id == setup_id && prepared.issued.elapsed() <= SETUP_LIFETIME)
        .ok_or_else(|| {
            DesktopError::invalid_request("Provider setup expired. Choose the provider again.")
        })
}
