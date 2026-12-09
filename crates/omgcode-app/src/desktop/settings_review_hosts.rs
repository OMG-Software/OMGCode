//! Review host changes from the `settings` window (ADR-0143).
//!
//! Each method calls the same core operation as the trusted `review-host`
//! commands, with the same expected-revision check, and records the same
//! events. The window adds no second rule:
//!
//! - Rust checks the request first. A name, kind, endpoint, or token that core
//!   would refuse is refused before any dialog opens, and the dialog shows the
//!   canonical values core parsed, never the typed text.
//! - Adding a host is confirmed natively. The confirmation names the kind, the
//!   one REST origin the token will be sent to, and that pull request content
//!   is downloaded from there. Removing a host is confirmed natively too and
//!   says that its stored token is deleted and how many reviews close.
//! - Setting a new token for a recorded host shows no dialog. It goes to the
//!   origin the host already names, so the audience of a request is unchanged,
//!   as for a connection's API key (ADR-0059).
//! - The token crosses the webview once, in a write-only field, as the text of
//!   a request that is zeroed when dropped. It is never part of a response, an
//!   error, a confirmation, or a log line.
//!
//! As for every settings change, the store is released before the dialog and
//! the change is applied with the revision the operator confirmed, so a change
//! made meanwhile is refused as `stale_revision`.

use omgcode_core::control::{
    ControlError, CredentialStore, NewReviewHost, ReviewHostCredentialError, Secret,
    valid_git_username,
};
use omgcode_core::review_host::{
    MAX_BASE_URL_BYTES, MAX_ORGANIZATION_BYTES, ReviewHostEndpoint, validate_review_token,
};
use omgcode_core::turn::display_safe_line;

use super::DesktopService;
use super::error::DesktopError;
use super::reviews::DesktopTurns;
use super::settings::overview_of;
use super::settings_changes::{
    ChangeGuard, Confirmation, MAX_NAME_INPUT_BYTES, SettingsPrompt, check_revision, confirm,
};
use super::wire::{
    ReviewHostAddRequest, ReviewHostRemoveRequest, ReviewHostTokenRequest, SettingsOverview,
};
use crate::review_host::remove_review_host_with;

/// Longest typed organization examined, in bytes. Core refuses a longer one
/// with its own reason; this bound only stops a larger text being copied.
const MAX_ORGANIZATION_INPUT_BYTES: usize = MAX_ORGANIZATION_BYTES + 1;

/// Longest typed base URL examined, in bytes.
const MAX_BASE_URL_INPUT_BYTES: usize = MAX_BASE_URL_BYTES + 1;

/// Refuse a token core would refuse, before any dialog or native write. The
/// reason is a fixed text that never contains the token.
fn check_token(secret: &Secret) -> Result<(), DesktopError> {
    validate_review_token(secret).map_err(|refusal| {
        DesktopError::from_control(&ControlError::ReviewHostRefused(refusal.reason()))
    })
}

/// A typed username, blank as `None`, refused before any dialog when core
/// would refuse it (ADR-0149).
fn checked_username(username: Option<String>) -> Result<Option<String>, DesktopError> {
    let username = username.filter(|text| !text.trim().is_empty());
    match username {
        Some(text) if text.len() > 1024 || !valid_git_username(&text) => {
            Err(DesktopError::invalid_request(
                "The username must be 1 to 256 characters, with no colon or control character.",
            ))
        }
        other => Ok(other),
    }
}

/// The unknown-host error every method gives for a name nothing records.
fn unknown_host() -> DesktopError {
    DesktopError::from_control(&ControlError::UnknownReviewHost)
}

/// What an add asks the operator to confirm. Every value is core's canonical,
/// display-safe text.
fn add_confirmation(name: &str, endpoint: &ReviewHostEndpoint) -> Confirmation {
    let self_hosted = if endpoint.kind().is_self_hosted() {
        "\n\nYou typed this address. A self-hosted host may be on a private network, so OMGCode will connect to whatever address its name resolves to, except a loopback or link-local one."
    } else {
        ""
    };
    Confirmation {
        title: "Add a review host and store its token",
        message: format!(
            "Add the review host {}, {}, and store its token?\n\nThe token is kept in this computer's protected credential store. OMGCode will send it only to {}, and will download pull request content from there.{self_hosted}",
            display_safe_line(name),
            display_safe_line(&endpoint.describe()),
            display_safe_line(&endpoint.rest_origin()),
        ),
    }
}

/// What a removal asks the operator to confirm.
fn removal_confirmation(name: &str, description: &str, closed_reviews: usize) -> Confirmation {
    let reviews = match closed_reviews {
        0 => String::new(),
        1 => "\n\nThis closes the 1 review bound to this host.".to_owned(),
        count => format!("\n\nThis closes the {count} reviews bound to this host."),
    };
    Confirmation {
        title: "Remove the review host and its token",
        message: format!(
            "Remove the review host {}, {}, and delete its stored token?\n\nThe token is deleted from this computer's credential store and cannot be recovered here.{reviews}",
            display_safe_line(name),
            display_safe_line(description),
        ),
    }
}

impl DesktopService {
    /// `settings` only. Record a review host and store its token, through
    /// `ControlStore::add_review_host`, as the CLI's `review-host add` does:
    /// the token is stored, then one journal event binds it to the host.
    ///
    /// The operator confirms natively first; the confirmation names the kind,
    /// the REST origin the token goes to, and that pull request content is
    /// downloaded from there. The token is handled as in
    /// [`settings_add_connection`](Self::settings_add_connection).
    ///
    /// # Errors
    ///
    /// `invalid_request` for a value that is too long or a token that is
    /// empty, too long, or has a control character; `control` with core's
    /// reason (a bad name, a kind and endpoint that do not fit, a duplicate,
    /// the limit of 16, or a token core refuses); `cancelled`;
    /// `credential_unavailable`, `credential_locked`, `credential_io`,
    /// `credential_orphaned`, `credential_binding_uncertain`;
    /// `stale_revision`; `settings_change_running`; `busy`.
    pub fn settings_add_review_host(
        &self,
        request: ReviewHostAddRequest,
        prompt: &dyn SettingsPrompt,
    ) -> Result<SettingsOverview, DesktopError> {
        let ReviewHostAddRequest {
            revision,
            name,
            kind,
            base_url,
            organization,
            token,
            username,
        } = request;
        let username = checked_username(username)?;
        if name.len() > MAX_NAME_INPUT_BYTES
            || base_url
                .as_ref()
                .is_some_and(|text| text.len() > MAX_BASE_URL_INPUT_BYTES)
            || organization
                .as_ref()
                .is_some_and(|text| text.len() > MAX_ORGANIZATION_INPUT_BYTES)
        {
            return Err(DesktopError::invalid_request("A value is too long."));
        }
        let secret = token
            .into_secret()
            .ok_or_else(DesktopError::malformed_token_input)?;
        check_token(&secret)?;
        let _guard = ChangeGuard::take(&self.inner.settings_change)?;
        let new_host = NewReviewHost {
            name: &name,
            kind,
            base_url: base_url.as_deref(),
            organization: organization.as_deref(),
        };
        let confirmation = {
            let store = self.inner.open_or_create_control()?;
            check_revision(&store, revision)?;
            let endpoint = store
                .plan_review_host(&new_host)
                .map_err(|error| DesktopError::from_control(&error))?;
            add_confirmation(&name, &endpoint)
        };
        // Open the native store before asking, so an unavailable or locked
        // store refuses the change instead of a dialog that cannot be honoured.
        let credentials = CredentialStore::open(&self.inner.data_root)
            .map_err(|error| DesktopError::from_credential(&error))?;
        confirm(prompt, &confirmation)?;
        // Core checks the revision and every rule again, so a change made
        // during the dialog is a conflict, not a record the operator did not
        // confirm.
        self.apply_checked(|store| {
            store
                .add_token_account(
                    &credentials,
                    &new_host,
                    &secret,
                    username.as_deref(),
                    revision,
                )
                .map(drop)
                .map_err(|error| DesktopError::from_review_host_credential(&error))
        })
    }

    /// `settings` only. Replace the stored token of a recorded review host
    /// through `ControlStore::set_review_host_token`, as the CLI's
    /// `review-host set-token` does: the new item is stored, then bound, then
    /// the replaced item is deleted.
    ///
    /// No dialog is shown. The token goes only to the REST origin the host
    /// already records, and that origin cannot be edited.
    ///
    /// # Errors
    ///
    /// `invalid_request` for a token that is empty, too long, or has a control
    /// character; `control` for an unknown host or a token core refuses;
    /// `credential_unavailable`, `credential_locked`, `credential_io`,
    /// `credential_orphaned` (the new token is bound but the replaced item
    /// could not be deleted), `credential_binding_uncertain`;
    /// `stale_revision`; `settings_change_running`; `busy`.
    pub fn settings_set_review_host_token(
        &self,
        request: ReviewHostTokenRequest,
    ) -> Result<SettingsOverview, DesktopError> {
        let ReviewHostTokenRequest {
            revision,
            name,
            token,
            username,
        } = request;
        let username = checked_username(username)?;
        if name.len() > MAX_NAME_INPUT_BYTES {
            return Err(DesktopError::invalid_request("A value is too long."));
        }
        let secret = token
            .into_secret()
            .ok_or_else(DesktopError::malformed_token_input)?;
        check_token(&secret)?;
        let _guard = ChangeGuard::take(&self.inner.settings_change)?;
        let credentials = CredentialStore::open(&self.inner.data_root)
            .map_err(|error| DesktopError::from_credential(&error))?;
        // A start in flight holds the token being replaced, so it ends, but only
        // once the new binding is recorded, or may be (a journal write whose
        // outcome is uncertain). A request that core refuses (a host that is
        // gone, a revision that has passed, a store that cannot be used) ends no
        // start, whichever of those happens while this call waits for the store.
        let recorded = std::cell::Cell::new(false);
        let outcome = self.apply_checked(|store| {
            match store.set_account_token(
                &credentials,
                &name,
                &secret,
                username.as_deref(),
                revision,
            ) {
                Ok(set) => {
                    recorded.set(true);
                    // The host now names the new token, so only these
                    // identifiers find the old one's items, a GitHub
                    // sign-in's second slot included (ADR-0148).
                    let orphans: Vec<&omgcode_core::control::CredentialId> =
                        [&set.orphan, &set.slot_orphan]
                            .into_iter()
                            .flatten()
                            .map(|orphan| &orphan.id)
                            .collect();
                    if orphans.is_empty() {
                        Ok(())
                    } else {
                        Err(DesktopError::replaced_token_orphaned(&orphans))
                    }
                }
                Err(error) => {
                    recorded.set(matches!(
                        error,
                        ReviewHostCredentialError::BindingUncertain { .. }
                    ));
                    Err(DesktopError::from_review_host_credential(&error))
                }
            }
        });
        if recorded.get() {
            self.inner.cancel_review_starts();
        }
        outcome
    }

    /// `settings` only. Remove a recorded review host and delete its token, as
    /// the CLI's `review-host remove` does, through the one removal function
    /// both share: one journal record removes the host, ends the token's
    /// binding, and names the reviews it closes; those reviews are closed; and
    /// only then is the native item deleted.
    ///
    /// The operator confirms natively first. The confirmation says that the
    /// token is deleted and how many reviews the removal closes.
    ///
    /// # Errors
    ///
    /// `control` for an unknown host; `cancelled`; `stale_revision`;
    /// `credential_unavailable` or `credential_locked` (the native store is
    /// checked before anything is removed); `credential_orphaned` (the host is
    /// removed but its native item was not deleted); `review_removal_incomplete`
    /// (the host is removed and its reviews are closed, but a review's folder
    /// was not deleted; removing the review retries; the message also names
    /// any item that was not deleted); `settings_change_running`;
    /// `busy`.
    pub fn settings_remove_review_host(
        &self,
        request: ReviewHostRemoveRequest,
        prompt: &dyn SettingsPrompt,
    ) -> Result<SettingsOverview, DesktopError> {
        let ReviewHostRemoveRequest { revision, name } = request;
        if name.len() > MAX_NAME_INPUT_BYTES {
            return Err(DesktopError::invalid_request("A value is too long."));
        }
        let _guard = ChangeGuard::take(&self.inner.settings_change)?;
        let confirmation = {
            let store = self.inner.open_or_create_control()?;
            check_revision(&store, revision)?;
            let status = store.review_host(&name).ok_or_else(unknown_host)?;
            let closed = store.reviews_bound_to_review_host(status.id()).len();
            removal_confirmation(&name, &status.endpoint().describe(), closed)
        };
        confirm(prompt, &confirmation)?;
        // A start in flight holds this host's token in memory. The shared
        // removal ends it (`DesktopTurns::host_unbound`) as soon as the record
        // is written, before the turns of the reviews it closes are stopped and
        // before the token is deleted. It opens the native store before it
        // records anything and checks the host and the revision again under the
        // journal's lock, so a removal that the dialog outlived is refused
        // first and ends no start.
        // The reviews the removal closes lose their running turns before their
        // folders and the host's token go, as for a review that is removed.
        let removal = remove_review_host_with(
            &self.inner.data_root,
            &name,
            revision,
            &DesktopTurns(&self.inner),
        )
        .map_err(|error| DesktopError::from_review_host_credential(&error))?;
        let orphans: Vec<&omgcode_core::control::CredentialId> =
            [&removal.orphan, &removal.slot_orphan]
                .into_iter()
                .flatten()
                .map(|orphan| &orphan.id)
                .collect();
        // The host is gone either way. A closed review whose folder stayed is
        // retried from its own session, so say how many are waiting, beside
        // any item that could not be deleted.
        // A folder left is `review_removal_incomplete`, which names any item
        // left too.
        let left = removal.incomplete().len();
        if left > 0 {
            return Err(DesktopError::review_folders_left(left, &orphans));
        }
        if !orphans.is_empty() {
            return Err(DesktopError::removed_token_orphaned(&orphans));
        }
        let store = self.inner.open_or_create_control()?;
        Ok(overview_of(&self.inner, store))
    }
}

#[cfg(test)]
mod tests;
