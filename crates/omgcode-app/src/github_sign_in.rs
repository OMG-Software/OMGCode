//! Sign a `github` review host in with GitHub (ADR-0148), for the trusted CLI
//! and the desktop `settings` window alike.
//!
//! One sign-in is four ordered steps, and this is the only place that runs
//! them:
//!
//! 1. the settings are read once to check the revision, the name, and the
//!    client ID, and released;
//! 2. GitHub issues a device code, the caller shows the operator the user
//!    code and opens [`VERIFICATION_ADDRESS`], and GitHub is polled until the
//!    operator approves or refuses;
//! 3. the account the token belongs to is read from `api.github.com`;
//! 4. the first token record is stored and one journal event binds it, to a
//!    new `github` host or in place of the host's pasted token or earlier
//!    sign-in, whose items are then deleted.
//!
//! No settings lock is held during steps 2 and 3. Step 4 checks the revision
//! again, so a settings change made while the operator was on GitHub is
//! refused as stale, and the tokens are then not recorded.
//!
//! GitHub offers no revocation that works without the OAuth app's client
//! secret, which OMGCode does not have. A sign-in that fails after GitHub
//! issued a token leaves that token unused on GitHub, and the operator ends it
//! on [`revoke_page`].

use std::path::Path;

use omgcode_core::control::{
    ControlError, ControlStore, CredentialError, CredentialId, CredentialStore, GitHubSignIn,
    ReviewHostCredentialError, Secret,
};
use omgcode_core::provider::github_device::{
    self, DeviceCode, DeviceEndpoints, GitHubAccount, GitHubSignInError, GitHubTokens,
    REVOKE_PAGE_PREFIX, SCOPE, VERIFICATION_ADDRESS, valid_client_id,
};
use omgcode_core::review_host::{ReviewHostClient, ReviewHostEndpoint, ReviewHostKind};
use omgcode_core::turn::CancelToken;

/// The GitHub side of a sign-in. Production code uses [`GitHubDotCom`]; tests
/// supply a fake, so no test contacts GitHub.
pub trait GitHubDeviceFlow {
    /// Ask GitHub for a device code and return the user code to show.
    ///
    /// # Errors
    ///
    /// The device code request's failure.
    fn start(&mut self, client_id: &str, cancel: &CancelToken)
    -> Result<String, GitHubSignInError>;

    /// Wait until the operator approves the code and GitHub issues a token.
    ///
    /// # Errors
    ///
    /// The wait's failure.
    fn finish(
        &mut self,
        client_id: &str,
        cancel: &CancelToken,
    ) -> Result<GitHubTokens, GitHubSignInError>;

    /// Read the account `tokens` belong to.
    ///
    /// # Errors
    ///
    /// The account read's failure.
    fn account(
        &mut self,
        tokens: &GitHubTokens,
        cancel: &CancelToken,
    ) -> Result<GitHubAccount, GitHubSignInError>;
}

/// The device flow against github.com.
#[derive(Debug, Default)]
pub struct GitHubDotCom {
    code: Option<DeviceCode>,
}

impl GitHubDeviceFlow for GitHubDotCom {
    fn start(
        &mut self,
        client_id: &str,
        cancel: &CancelToken,
    ) -> Result<String, GitHubSignInError> {
        let code =
            github_device::request_device_code(&DeviceEndpoints::github(), client_id, cancel)?;
        let user_code = code.user_code().to_owned();
        self.code = Some(code);
        Ok(user_code)
    }

    fn finish(
        &mut self,
        client_id: &str,
        cancel: &CancelToken,
    ) -> Result<GitHubTokens, GitHubSignInError> {
        let code = self.code.take().ok_or(GitHubSignInError::Expired)?;
        github_device::wait_for_tokens(
            &DeviceEndpoints::github(),
            client_id,
            &code,
            &github_device::pause,
            cancel,
        )
    }

    fn account(
        &mut self,
        tokens: &GitHubTokens,
        cancel: &CancelToken,
    ) -> Result<GitHubAccount, GitHubSignInError> {
        let endpoint = ReviewHostEndpoint::new(ReviewHostKind::GitHub, None, None)
            .map_err(|_| GitHubSignInError::AccountUnreadable)?;
        let secret = Secret::new(tokens.access_token.as_bytes().to_vec())
            .map_err(|_| GitHubSignInError::Malformed)?;
        let client =
            ReviewHostClient::new(&endpoint, &secret).map_err(|_| GitHubSignInError::Malformed)?;
        github_device::read_account(&client, cancel)
    }
}

/// Why a sign-in failed. Each keeps its category, so the CLI and the desktop
/// report it with their own existing texts.
#[derive(Debug)]
pub enum GitHubSignInFailure {
    /// A refusal before anything reached GitHub: an invalid client ID, a host
    /// of another kind, a name a new host cannot take, a stale revision, or
    /// settings that cannot be read.
    Settings(ControlError),
    /// No protected credential store can hold the tokens. Nothing was sent.
    Store(CredentialError),
    /// GitHub, the operator, or the browser ended the sign-in before GitHub
    /// issued a token.
    SignIn(GitHubSignInError),
    /// GitHub issued a token, or may have, and the sign-in ended before
    /// recording it: a token poll whose answer was lost or unusable
    /// ([`GitHubSignInError::TokenUncertain`]), a cancel, a token without the
    /// `repo` scope, or an account or record that could not be used. A token
    /// stays valid on GitHub until the operator ends it on [`revoke_page`].
    Unrecorded(GitHubSignInError),
    /// GitHub issued a token, and recording it failed or may have failed.
    /// The unrecorded token stays valid on GitHub until the operator ends it
    /// on [`revoke_page`].
    Record(ReviewHostCredentialError),
}

impl std::fmt::Display for GitHubSignInFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Settings(error) => write!(formatter, "settings: {error}"),
            Self::Store(error) => write!(formatter, "credential store: {error}"),
            Self::SignIn(error) => write!(formatter, "{}: {error}", error.code()),
            Self::Unrecorded(error) => write!(
                formatter,
                "{}: {error}; {}",
                error.code(),
                unrecorded_token_text(*error)
            ),
            Self::Record(error) => write!(formatter, "{error}"),
        }
    }
}

impl std::error::Error for GitHubSignInFailure {}

/// A recorded sign-in.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GitHubSignedIn {
    /// The host's name.
    pub host: String,
    /// Whether the sign-in added the host, rather than replacing its token.
    pub added: bool,
    /// The account's login.
    pub login: String,
    /// The scopes GitHub granted.
    pub scopes: Vec<String>,
    /// Whether the token expires and is refreshed.
    pub expiring: bool,
    /// The new binding's identifier.
    pub credential_id: CredentialId,
    /// Items of the replaced binding that could not be deleted.
    pub orphans: Vec<CredentialId>,
    /// The settings revision after the sign-in.
    pub revision: u64,
}

/// Open the existing settings store, waiting for a writer, and never create
/// one. `on_busy` runs after each attempt that found the store held.
fn open_settings(
    data_root: &Path,
    on_busy: &mut dyn FnMut(),
) -> Result<ControlStore, GitHubSignInFailure> {
    match ControlStore::open_existing_waiting_observed(data_root, on_busy) {
        Ok(Some(store)) => Ok(store),
        Ok(None) => Err(GitHubSignInFailure::Settings(
            ControlError::ReviewHostRefused(
                "no settings store exists, so no review host can sign in",
            ),
        )),
        Err(error) => Err(GitHubSignInFailure::Settings(error)),
    }
}

#[cfg(test)]
thread_local! {
    /// Run once on the signing-in thread when its settings wait before
    /// recording first finds the store held, so a test can cancel during
    /// that wait.
    static ON_RECORDING_WAIT_BUSY: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

/// Called after each attempt of the settings wait before recording that
/// found the store held. It does nothing outside tests.
fn recording_wait_busy() {
    #[cfg(test)]
    if let Some(hook) = ON_RECORDING_WAIT_BUSY.with_borrow_mut(Option::take) {
        hook();
    }
}

/// What a [`GitHubSignInFailure::Unrecorded`] failure left on GitHub: a token
/// it issued, or for a poll whose answer was lost, one it may have issued.
#[must_use]
pub const fn unrecorded_token_text(error: GitHubSignInError) -> &'static str {
    if matches!(error, GitHubSignInError::TokenUncertain) {
        "GitHub may have issued a token that was not recorded"
    } else {
        "GitHub issued a token that was not recorded"
    }
}

/// The page where the operator ends the OAuth app's access on GitHub.
#[must_use]
pub fn revoke_page(client_id: &str) -> String {
    format!("{REVOKE_PAGE_PREFIX}{client_id}")
}

/// Check what a sign-in would do before anything reaches GitHub: whether
/// `name` is an existing `github` host (`true`) or a name a new one can take
/// (`false`).
///
/// # Errors
///
/// [`GitHubSignInFailure::Settings`] for an invalid client ID, a stale
/// revision, a host of another kind, or a name a new host cannot take.
pub fn plan_github_sign_in(
    data_root: &Path,
    name: &str,
    client_id: &str,
    expected_revision: u64,
) -> Result<bool, GitHubSignInFailure> {
    if !valid_client_id(client_id) {
        return Err(GitHubSignInFailure::Settings(
            ControlError::ReviewHostRefused(
                "a GitHub client ID is 1 to 64 letters, digits, dots, hyphens, and underscores",
            ),
        ));
    }
    let store = open_settings(data_root, &mut || {})?;
    if store.revision() != expected_revision {
        return Err(GitHubSignInFailure::Settings(ControlError::Conflict {
            expected: expected_revision,
            actual: store.revision(),
        }));
    }
    store
        .plan_github_sign_in(name)
        .map_err(GitHubSignInFailure::Settings)
}

/// Sign the review host `name` in with GitHub through the OAuth app
/// `client_id`, adding a `github` host when no host has the name.
///
/// `show_code` receives the user code once GitHub issued it. It shows the
/// code and opens [`VERIFICATION_ADDRESS`]; a failure there ends the sign-in
/// before GitHub is polled. The call blocks until the operator approves or
/// refuses on GitHub, the code expires (at most 30 minutes), or `cancel` is
/// set.
///
/// # Errors
///
/// See [`GitHubSignInFailure`]. A cancel after GitHub issued the token and
/// before recording starts leaves it unrecorded, as
/// [`GitHubSignInFailure::Unrecorded`]. Recording is the commit point: a
/// cancel that arrives once it has started is too late, and the sign-in is
/// recorded and returned as a success.
pub fn sign_in_with_github(
    data_root: &Path,
    name: &str,
    client_id: &str,
    expected_revision: u64,
    flow: &mut dyn GitHubDeviceFlow,
    show_code: &mut dyn FnMut(&str) -> Result<(), GitHubSignInError>,
    cancel: &CancelToken,
) -> Result<GitHubSignedIn, GitHubSignInFailure> {
    let exists = plan_github_sign_in(data_root, name, client_id, expected_revision)?;
    // Fail before GitHub is asked when no protected store can hold tokens.
    CredentialStore::open(data_root)
        .map(|_store| ())
        .map_err(GitHubSignInFailure::Store)?;
    let user_code = flow
        .start(client_id, cancel)
        .map_err(GitHubSignInFailure::SignIn)?;
    show_code(&user_code).map_err(GitHubSignInFailure::SignIn)?;
    // A poll whose answer was lost or unusable may have issued a token, so it
    // says how to end one; an OAuth refusal or an expiry between polls did not.
    let tokens = flow.finish(client_id, cancel).map_err(|error| {
        if error == GitHubSignInError::TokenUncertain {
            GitHubSignInFailure::Unrecorded(error)
        } else {
            GitHubSignInFailure::SignIn(error)
        }
    })?;
    // From here GitHub has issued a token, so every failure says how to end it.
    let account = flow
        .account(&tokens, cancel)
        .map_err(GitHubSignInFailure::Unrecorded)?;
    // The confirmation promised the `repo` scope; a token without it is not
    // recorded as if it had it.
    if !tokens.scopes.iter().any(|scope| scope == SCOPE) {
        return Err(GitHubSignInFailure::Unrecorded(
            GitHubSignInError::ScopeMissing,
        ));
    }
    let unrecorded = || GitHubSignInFailure::Unrecorded(GitHubSignInError::TokenStore);
    let sign_in = GitHubSignIn::new(client_id, account.id, &account.login, &tokens.scopes)
        .map_err(|_| GitHubSignInFailure::Unrecorded(GitHubSignInError::Malformed))?;
    let first_record = github_device::record::initial_record(client_id, account.id, &tokens)
        .map_err(|_| unrecorded())?;
    let credentials = CredentialStore::open(data_root).map_err(|_| unrecorded())?;
    let mut store = open_settings(data_root, &mut recording_wait_busy).map_err(|_| unrecorded())?;
    // The one cancel check after the account was read, and the last before
    // recording: it comes after opening the settings, which may have waited
    // for another writer, so a cancel that arrived at any point since the
    // token was issued, that wait included, leaves the token unrecorded.
    if cancel.is_cancelled() {
        return Err(GitHubSignInFailure::Unrecorded(
            GitHubSignInError::Cancelled,
        ));
    }
    // Recording starts here and is not cancelled.
    let (credential_id, orphans) = if exists {
        let set = store
            .sign_in_review_host(
                &credentials,
                name,
                &first_record,
                sign_in,
                expected_revision,
            )
            .map_err(GitHubSignInFailure::Record)?;
        let orphans = [set.orphan, set.slot_orphan]
            .into_iter()
            .flatten()
            .map(|orphan| orphan.id)
            .collect();
        (set.binding.id().clone(), orphans)
    } else {
        let added = store
            .add_signed_in_review_host(
                &credentials,
                name,
                &first_record,
                sign_in,
                expected_revision,
            )
            .map_err(GitHubSignInFailure::Record)?;
        (added.binding.id().clone(), Vec::new())
    };
    Ok(GitHubSignedIn {
        host: name.to_owned(),
        added: !exists,
        login: account.login,
        scopes: tokens.scopes.clone(),
        expiring: tokens.expires_at.is_some(),
        credential_id,
        orphans,
        revision: store.revision(),
    })
}

/// Open [`VERIFICATION_ADDRESS`] in the system browser, and only that
/// address, as the ChatGPT sign-in opens its own (ADR-0094).
///
/// # Errors
///
/// [`GitHubSignInError::Browser`] when no browser could be started.
pub fn open_verification_page(cancel: &CancelToken) -> Result<(), GitHubSignInError> {
    use omgcode_platform::browser::{Handoff, open_https_address};
    match open_https_address(VERIFICATION_ADDRESS, &|| cancel.is_cancelled())
        .map_err(|_| GitHubSignInError::Browser)?
    {
        Handoff::Done | Handoff::Pending => Ok(()),
    }
}

#[cfg(test)]
mod tests;
