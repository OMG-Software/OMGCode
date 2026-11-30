//! ChatGPT sign-in, sign-out, and plan-backed connections for the trusted
//! front ends (ADR-0093).
//!
//! Only the CLI and the desktop `settings` window call these. The settings
//! store is never held during the browser step or a network request: a
//! sign-in reads what it sends, closes the store, runs the browser flow, and
//! reopens the store to record the result. A sign-out takes the session lock
//! first, then revokes, then opens the store, so the lock order is always the
//! session lock before the settings store.

use std::fmt;
use std::path::Path;
use std::sync::Arc;

use omgcode_core::control::{
    ControlError, ControlStore, CredentialId, CredentialStore, ProviderCredentialError,
    ProviderCredentialUseError,
};
use omgcode_core::provider::chatgpt::{
    self, AuthEndpoints, ChatGptTokens, SessionLock, SignInError, SignInRequest,
};
use omgcode_core::provider::{
    AccessTokenSource, ListedModel, list_local_models, list_subscription_models,
};
use omgcode_core::turn::CancelToken;

use crate::credential_source::{LmToken, LocalConnection};
use crate::error::{AppError, ErrorKind};

/// The token source of one signed-in profile for one turn. `Debug` names no
/// token.
#[derive(Clone)]
pub struct PlanSession(Arc<ChatGptTokens>);

impl PlanSession {
    pub(crate) fn new(tokens: ChatGptTokens) -> Self {
        Self(Arc::new(tokens))
    }

    /// The source a plan-backed model client asks for each request's token.
    #[must_use]
    pub fn tokens(&self) -> Arc<dyn AccessTokenSource> {
        Arc::clone(&self.0) as Arc<dyn AccessTokenSource>
    }
}

impl fmt::Debug for PlanSession {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("PlanSession(<tokens>)")
    }
}

/// A recorded sign-in. Nothing here is secret.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SignInOutcome {
    /// The profile's recorded name.
    pub profile: String,
    /// The account's email, for display only, when the ID token held one.
    pub account_label: Option<String>,
    /// The token store binding's identifier.
    pub credential_id: String,
    /// The settings revision after the sign-in.
    pub revision: u64,
}

/// A recorded sign-out.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SignOutOutcome {
    /// Whether OpenAI confirmed the refresh token's revocation. When it did
    /// not, the operator can disconnect OMGCode in ChatGPT settings.
    pub revoked: bool,
    /// Every token slot that could not be deleted, by identifier.
    pub orphans: Vec<CredentialId>,
    /// The settings revision after the sign-out.
    pub revision: u64,
}

fn credential_error(message: String) -> AppError {
    AppError::new(ErrorKind::Credential, message)
}

fn sign_in_error(error: &SignInError) -> AppError {
    match error {
        SignInError::Cancelled => AppError::new(ErrorKind::Cancelled, error.to_string()),
        _ => credential_error(format!("{}: {error}", error.code())),
    }
}

fn control_error(error: &ControlError) -> AppError {
    credential_error(format!("settings: {error}"))
}

/// Open the existing settings store, waiting briefly for another holder.
fn open_settings(data_root: &Path) -> Result<ControlStore, AppError> {
    match ControlStore::open_existing_waiting(data_root) {
        Ok(Some(store)) => Ok(store),
        Ok(None) => Err(credential_error(
            "no settings store exists, so no provider profile can sign in".to_owned(),
        )),
        Err(error) => Err(control_error(&error)),
    }
}

fn check_revision(store: &ControlStore, expected: u64) -> Result<(), AppError> {
    if store.revision() == expected {
        Ok(())
    } else {
        Err(conflict_error(expected, store.revision()))
    }
}

fn conflict_error(expected: u64, actual: u64) -> AppError {
    AppError::new(
        ErrorKind::Control,
        format!(
            "conflict: the settings changed (revision {actual} is current, not {expected}); read them again"
        ),
    )
}

/// A settings refusal from the sign-in's checks, as before the browser step.
fn settings_refusal(error: &ControlError) -> AppError {
    match error {
        ControlError::Conflict { expected, actual } => conflict_error(*expected, *actual),
        other => AppError::new(ErrorKind::Control, format!("settings: {other}")),
    }
}

/// Sign the named `openai` subscription profile in with ChatGPT.
///
/// `open_browser` receives the authorization address. The CLI prints it and
/// opens it; the desktop shell only opens it.
///
/// # Errors
///
/// A `credential` error naming the sign-in's stable code, `cancelled` when
/// the operator cancelled, and `control` for a stale revision or a profile
/// that cannot sign in (not a ChatGPT connection, or already signed in).
pub fn sign_in_with_chatgpt(
    data_root: &Path,
    name: &str,
    expected_revision: u64,
    open_browser: &mut dyn FnMut(&str) -> Result<(), SignInError>,
    cancel: &CancelToken,
) -> Result<SignInOutcome, AppError> {
    let new_host = chatgpt::new_host_id().map_err(|error| sign_in_error(&error))?;
    let request: SignInRequest = {
        let store = open_settings(data_root)?;
        check_revision(&store, expected_revision)?;
        // A profile that cannot sign in is a settings refusal, as in the
        // desktop service and the other profile commands.
        store
            .subscription_sign_in_request(name, &new_host)
            .map_err(|error| settings_refusal(&error))?
    };
    // Fail before the browser step when no protected store can hold tokens.
    // The opened store is released at once.
    CredentialStore::open(data_root)
        .map(|_store| ())
        .map_err(|error| {
            credential_error(format!(
                "{}: {error}",
                ProviderCredentialUseError::native_code(&error)
            ))
        })?;
    let endpoints = AuthEndpoints::openai();
    let signed_in = chatgpt::sign_in(&endpoints, &request, open_browser, cancel)
        .map_err(|error| sign_in_error(&error))?;
    // A cancel that arrived after the browser step but before the tokens are
    // recorded is honoured: the unused session is ended, best effort, and
    // nothing is recorded. Recording is one local write, after which the
    // sign-in completes.
    if cancel.is_cancelled() {
        let _ = chatgpt::revoke(
            &endpoints,
            &signed_in.client_id,
            &signed_in.tokens.refresh_token,
            &CancelToken::new(),
        );
        return Err(sign_in_error(&SignInError::Cancelled));
    }
    // Set when the binding write's outcome is unknown: the profile may then be
    // signed in with these tokens, so they are kept and not revoked.
    let uncertain = std::cell::Cell::new(false);
    let recorded = (|| {
        let mut store = open_settings(data_root)?;
        let credentials = CredentialStore::open(data_root).map_err(|error| {
            credential_error(format!(
                "{}: {error}",
                ProviderCredentialUseError::native_code(&error)
            ))
        })?;
        let set = store
            .record_provider_subscription(
                &credentials,
                name,
                &request,
                &signed_in,
                expected_revision,
            )
            .map_err(|error| match error {
                // The API-key advice names provider-credential-remove, which
                // refuses a subscription profile; a session ends with sign-out.
                ProviderCredentialError::BindingUncertain { credential_id, .. } => {
                    uncertain.set(true);
                    credential_error(format!(
                        "signin_binding_uncertain: the sign-in's tokens were kept as {credential_id}, but whether the profile names them is uncertain. Run provider-profile-show: if it shows this identifier, the profile is signed in; to end the session, run provider-signout. Otherwise delete the item by hand and disconnect OMGCode in your ChatGPT settings, because that session cannot be revoked from here"
                    ))
                }
                // Only these two can leave a new token item behind.
                orphan @ (ProviderCredentialError::Unrecorded { .. }
                | ProviderCredentialError::Unstored { .. }) => {
                    credential_error(format!("signin_not_recorded: {orphan}"))
                }
                // A stale revision, a refusal from the re-run checks, or a
                // refused binding whose new item was deleted: no item remains.
                ProviderCredentialError::Control(error) => settings_refusal(&error),
                ProviderCredentialError::Credential(error) => credential_error(format!(
                    "{}: {error}",
                    ProviderCredentialUseError::native_code(&error)
                )),
            })?;
        let profile = store.provider_profile(name).map_or_else(
            || name.to_owned(),
            |status| status.profile().name().to_owned(),
        );
        Ok(SignInOutcome {
            profile,
            account_label: signed_in.email.clone(),
            credential_id: set.binding.id().as_str().to_owned(),
            revision: store.revision(),
        })
    })();
    if recorded.is_err() && !uncertain.get() {
        // The tokens were not recorded, so ask OpenAI to end them. Best
        // effort. An uncertain write keeps them, as `set_provider_credential`
        // keeps a key, because a recorded binding must name a live session.
        let _ = chatgpt::revoke(
            &endpoints,
            &signed_in.client_id,
            &signed_in.tokens.refresh_token,
            &CancelToken::new(),
        );
    }
    recorded
}

/// A sign-out that could not take the session lock. Nothing was changed.
fn sign_out_lock_error(error: &SignInError) -> AppError {
    match error {
        SignInError::Cancelled => AppError::new(
            ErrorKind::Cancelled,
            "the ChatGPT sign-out was cancelled; nothing was changed",
        ),
        SignInError::TokenStore => credential_error(
            "session_lock_unavailable: the ChatGPT session's lock could not be taken, usually because a running request held it for 40 seconds; nothing was changed; try again".to_owned(),
        ),
        other => sign_in_error(other),
    }
}

/// Add to a failure after the revocation what happened and what to do. The
/// sign-out was not recorded, so the profile still names its tokens, but
/// the sign-out marker already stops OMGCode from using them. Only the
/// refresh token is revoked: an access token OpenAI already issued may work
/// elsewhere until it expires, so the note never says the tokens are dead.
fn after_revocation(error: AppError, revoked: bool) -> AppError {
    error.with_note(if revoked {
        "OpenAI revoked the refresh token; the sign-out was not recorded, but OMGCode no longer uses this session's tokens; sign out again to record it and delete them"
    } else {
        "OpenAI did not confirm the revocation; the sign-out was not recorded, but OMGCode no longer uses this session's tokens; sign out again to record it and delete them, and disconnect OMGCode in your ChatGPT settings"
    })
}

/// Sign the named profile out: mark the session signed out, revoke its
/// refresh token once, record the sign-out, and delete both token slots, all
/// under the session lock. Once marked, the session gives no token even if a
/// later step fails; signing out again completes it.
///
/// # Errors
///
/// A `credential` error for a profile that is not signed in or a store that
/// cannot be used, and `control` for a revision that is stale before the
/// revocation. A settings change made during the revocation does not stop
/// the local sign-out. A failed revocation is not an error:
/// [`SignOutOutcome::revoked`] reports it.
pub fn sign_out_of_chatgpt(
    data_root: &Path,
    name: &str,
    expected_revision: u64,
    cancel: &CancelToken,
) -> Result<SignOutOutcome, AppError> {
    let connection = {
        let store = open_settings(data_root)?;
        check_revision(&store, expected_revision)?;
        store
            .provider_subscription(name)
            .map_err(|error| credential_error(format!("{}: {error}", error.code())))?
    };
    let lock = SessionLock::acquire(data_root, connection.binding.id(), cancel)
        .map_err(|error| sign_out_lock_error(&error))?;
    // A refresh may have held the lock meanwhile, so the revision and the
    // binding are checked again before the revocation, the one remote effect.
    // The settings store is released before the network call.
    {
        let store = open_settings(data_root)?;
        check_revision(&store, expected_revision)?;
        match store.provider_subscription(name) {
            Ok(current) if current.binding == connection.binding => {}
            _ => {
                return Err(AppError::new(
                    ErrorKind::Control,
                    "conflict: the profile's session changed; read the settings again",
                ));
            }
        }
    }
    let credentials = CredentialStore::open(data_root).map_err(|error| {
        credential_error(format!(
            "{}: {error}",
            ProviderCredentialUseError::native_code(&error)
        ))
    })?;
    // From here a token source already running for this session returns no
    // token and writes no record, even if a slot survives the deletion. A
    // marker that cannot be written stops the sign-out before any effect.
    lock.mark_signed_out().map_err(|error| {
        sign_in_error(&error)
            .with_note("the sign-out marker could not be written; nothing was revoked or recorded")
    })?;
    let revoked = chatgpt::revoke_current(
        &credentials,
        &AuthEndpoints::openai(),
        connection.binding.id(),
        &connection.client_id,
        &connection.subject,
        cancel,
    )
    .is_ok();
    // The operator's revision was checked before the revocation. Once OpenAI
    // may have revoked the session, a settings change made meanwhile must not
    // leave the dead tokens bound, so the sign-out is recorded against the
    // current revision. Deleting the tokens widens no access. It is recorded
    // only while the profile still names the session this call revoked. A
    // profile that core reports as not signed in was signed out meanwhile,
    // which is what the operator asked for. One that names another session
    // was signed in again: that session is live and was not revoked, so it is
    // a conflict. Any other failure records nothing and is reported, never
    // taken for a sign-out. Every failure from here on says what OpenAI did,
    // because the profile may now name tokens OpenAI no longer accepts.
    let revocation = |error: AppError| after_revocation(error, revoked);
    let mut store = open_settings(data_root).map_err(revocation)?;
    match store.provider_subscription(name) {
        Ok(current) if current.binding == connection.binding => {}
        Ok(_) => {
            return Err(AppError::new(
                ErrorKind::Control,
                format!(
                    "conflict: the profile was signed in to a new session during the sign-out, which was not revoked (OpenAI {} the old one); read the settings again and sign out again",
                    if revoked {
                        "revoked"
                    } else {
                        "did not confirm revoking"
                    }
                ),
            ));
        }
        Err(ProviderCredentialUseError::NotSignedIn { .. }) => {
            return Ok(SignOutOutcome {
                revoked,
                orphans: Vec::new(),
                revision: store.revision(),
            });
        }
        Err(error) => {
            return Err(revocation(credential_error(format!(
                "signout_not_recorded: {}: {error}",
                error.code()
            ))));
        }
    }
    let current_revision = store.revision();
    let removal = store
        .sign_out_provider_subscription(&credentials, name, current_revision)
        .map_err(|error| revocation(credential_error(format!("signout_not_recorded: {error}"))))?;
    let orphans: Vec<_> = removal
        .orphans
        .into_iter()
        .map(|orphan| orphan.id)
        .collect();
    if let Some(error) = removal.uncertain {
        return Err(sign_out_uncertain(&error.to_string(), &orphans, revoked));
    }
    Ok(SignOutOutcome {
        revoked,
        orphans,
        revision: store.revision(),
    })
}

/// A sign-out whose unbinding may or may not be recorded. Its slots were
/// deleted anyway, so it never says the sign-out was or was not recorded:
/// it names each slot that remains and asks the operator to look.
fn sign_out_uncertain(error: &str, orphans: &[CredentialId], revoked: bool) -> AppError {
    let tokens = if orphans.is_empty() {
        "its tokens were deleted".to_owned()
    } else {
        format!(
            "these token items could not be deleted and must be deleted by hand: {}",
            orphans
                .iter()
                .map(CredentialId::as_str)
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    credential_error(format!(
        "signout_uncertain: the sign-out may or may not have been recorded ({error}); {tokens}; OMGCode no longer uses this session's tokens. Read the settings again: if the profile still shows signed in, sign out again"
    ))
    .with_note(if revoked {
        "OpenAI revoked the refresh token"
    } else {
        "OpenAI did not confirm the revocation; disconnect OMGCode in your ChatGPT settings"
    })
}

/// Build the token source of a signed-in profile from an open settings store.
pub(crate) fn plan_session(
    control: &ControlStore,
    data_root: &Path,
    name: &str,
) -> Result<(String, PlanSession), AppError> {
    let connection = control
        .provider_subscription(name)
        .map_err(|error| credential_error(format!("{}: {error}", error.code())))?;
    let tokens = ChatGptTokens::new(
        data_root.to_path_buf(),
        connection.binding,
        connection.client_id,
        connection.subject,
    );
    Ok((connection.endpoint, PlanSession::new(tokens)))
}

/// List the models of a resolved connection: the subscription list for a
/// plan session, the `/v1/models` list otherwise.
///
/// The list request has a ten-second deadline. A plan session first gets its
/// access token, which can wait up to 40 seconds for the session lock and
/// then run a refresh of up to 30 seconds, so the call can block for about
/// 80 seconds.
///
/// # Errors
///
/// `provider` for a refused list. A plan session whose access token cannot be
/// had is also `provider`, with the stable code a chat turn would report
/// (`signin_required` or `access_token_unavailable`).
pub fn list_connection_models(connection: &LocalConnection) -> Result<Vec<ListedModel>, AppError> {
    if let Some(plan) = &connection.plan {
        let token = plan
            .tokens()
            .access_token(&CancelToken::new())
            .map_err(AppError::provider)?;
        return list_subscription_models(&token).map_err(AppError::provider);
    }
    list_local_models(
        &connection.endpoint,
        connection.token.as_ref().map(LmToken::expose),
    )
    .map_err(AppError::provider)
}

/// Whether `address` is an OpenAI sign-in address: the one origin and path the
/// sign-in uses, with a query. It is the test for what the system browser is
/// asked to open and for what the settings window is shown (ADR-0127), so
/// neither can carry any other address.
#[must_use]
pub fn is_sign_in_address(address: &str) -> bool {
    address.starts_with("https://auth.openai.com/api/accounts/authorize?")
}

/// Open the sign-in address in the system browser without a shell. Only an
/// OpenAI sign-in address is opened. Windows uses the shell's URL association
/// (`ShellExecuteExW`), not `explorer.exe`, which opened a File Explorer
/// window for the long authorize address (ADR-0094).
///
/// The Windows hand-off wait ends early once `cancel` is set. A hand-off
/// still running after [`omgcode_platform::browser::HAND_OFF_WAIT`], or
/// abandoned on cancel, is not a failure here: the browser may yet open, so
/// the sign-in goes on to its callback wait, which reports the cancel at once
/// and otherwise keeps the sign-in deadline. The CLI prints the address before
/// this call either way.
///
/// # Errors
///
/// [`SignInError::Browser`] when the address is not OpenAI's or no browser
/// could be started.
pub fn open_system_browser(address: &str, cancel: &CancelToken) -> Result<(), SignInError> {
    use omgcode_platform::browser::{Handoff, open_https_address};
    if !is_sign_in_address(address) {
        return Err(SignInError::Browser);
    }
    match open_https_address(address, &|| cancel.is_cancelled())
        .map_err(|_| SignInError::Browser)?
    {
        Handoff::Done | Handoff::Pending => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_openai_sign_in_address_is_opened() {
        for address in [
            "http://auth.openai.com/api/accounts/authorize?x=1",
            "https://auth.openai.com.evil.test/api/accounts/authorize?x=1",
            "https://evil.test/?https://auth.openai.com/api/accounts/authorize?",
            "file:///etc/passwd",
        ] {
            assert_eq!(
                open_system_browser(address, &CancelToken::new()),
                Err(SignInError::Browser)
            );
        }
    }

    #[test]
    fn a_plan_session_debug_names_no_token() {
        let tokens = ChatGptTokens::new(
            std::path::PathBuf::from("."),
            serde_json::from_value(serde_json::json!({
                "credential_id": "0123456789ab4def8123456789abcdef",
                "backend": "windows_dpapi",
            }))
            .expect("binding"),
            "client".to_owned(),
            "subject".to_owned(),
        );
        assert_eq!(
            format!("{:?}", PlanSession::new(tokens)),
            "PlanSession(<tokens>)"
        );
    }

    #[test]
    fn errors_map_to_stable_codes() {
        assert_eq!(
            sign_in_error(&SignInError::Cancelled).kind(),
            ErrorKind::Cancelled
        );
        let error = sign_in_error(&SignInError::PlanUsageNotGranted);
        assert_eq!(error.kind(), ErrorKind::Credential);
        assert!(error.to_string().contains("plan_usage_not_granted"));
        let error = sign_in_error(&SignInError::Random);
        assert_eq!(error.kind(), ErrorKind::Credential);
        assert!(error.to_string().contains("random_unavailable"));
    }

    #[test]
    fn a_settings_refusal_after_the_browser_step_is_not_an_orphan() {
        let conflict = settings_refusal(&ControlError::Conflict {
            expected: 4,
            actual: 5,
        });
        assert_eq!(conflict.kind(), ErrorKind::Control);
        assert!(
            conflict
                .message()
                .starts_with("conflict: the settings changed")
        );
        let refused = settings_refusal(&ControlError::ProviderRefused("already signed in"));
        assert_eq!(refused.kind(), ErrorKind::Control);
        for error in [conflict, refused] {
            assert!(!error.to_string().contains("signin_not_recorded"));
        }
    }

    #[test]
    fn a_sign_out_that_cannot_take_the_lock_says_so_in_sign_out_terms() {
        let cancelled = sign_out_lock_error(&SignInError::Cancelled);
        assert_eq!(cancelled.kind(), ErrorKind::Cancelled);
        assert!(
            cancelled
                .message()
                .starts_with("the ChatGPT sign-out was cancelled")
        );
        let busy = sign_out_lock_error(&SignInError::TokenStore);
        assert_eq!(busy.kind(), ErrorKind::Credential);
        assert!(busy.message().starts_with("session_lock_unavailable: "));
        for error in [cancelled, busy] {
            assert!(!error.message().contains("sign-in"));
            assert!(!error.message().contains("token_store_unavailable"));
        }
    }

    #[test]
    fn an_uncertain_sign_out_claims_neither_outcome_and_names_each_remaining_item() {
        let id = CredentialId::parse("0123456789ab4def8123456789abcdef").expect("id");
        let clean = sign_out_uncertain("sync failed", &[], true);
        assert_eq!(clean.kind(), ErrorKind::Credential);
        assert!(
            clean
                .message()
                .starts_with("signout_uncertain: the sign-out may or may not have been recorded (sync failed); its tokens were deleted;")
        );
        assert!(
            clean
                .message()
                .ends_with("(OpenAI revoked the refresh token)")
        );
        let orphaned = sign_out_uncertain("sync failed", &[id], false);
        assert!(orphaned.message().contains(
            "could not be deleted and must be deleted by hand: 0123456789ab4def8123456789abcdef;"
        ));
        assert!(
            orphaned
                .message()
                .contains("disconnect OMGCode in your ChatGPT settings")
        );
        for error in [clean, orphaned] {
            assert!(!error.message().contains("was not recorded"));
            assert!(!error.message().contains("sign-out is recorded"));
        }
    }

    #[test]
    fn a_failure_after_the_revocation_says_what_openai_did() {
        let failure = || credential_error("signout_not_recorded: the store is locked".to_owned());
        let revoked = after_revocation(failure(), true);
        assert_eq!(revoked.kind(), failure().kind());
        assert_eq!(revoked.code(), failure().code());
        assert!(revoked.message().starts_with(
            "signout_not_recorded: the store is locked (OpenAI revoked the refresh token;"
        ));
        for error in [&revoked, &after_revocation(failure(), false)] {
            assert!(error.message().contains(
                "the sign-out was not recorded, but OMGCode no longer uses this session's tokens; sign out again"
            ));
            assert!(!error.message().contains("no longer work"));
        }
        let unconfirmed = after_revocation(failure(), false);
        assert!(
            unconfirmed
                .message()
                .contains("(OpenAI did not confirm the revocation;")
        );
        assert!(
            unconfirmed
                .message()
                .ends_with("and disconnect OMGCode in your ChatGPT settings)")
        );
        let coded = AppError::skill("skill_unavailable", "gone");
        assert_eq!(after_revocation(coded, true).code(), "skill_unavailable");
    }
}
