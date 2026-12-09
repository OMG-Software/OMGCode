//! GitHub sign-in from the `settings` window (ADR-0148).
//!
//! Rust checks the request, asks a native confirmation that names GitHub, the
//! `repo` scope, and what may then act with the token, asks GitHub for a
//! device code, opens GitHub's fixed device page in the system browser, and
//! waits for the operator to enter the code there. The webview receives the
//! user code, which is not a secret on its own (it is useless without the
//! device code Rust keeps), and the settings overview: never the device code
//! or a token. The wait can be cancelled from the window, which only sets a
//! cancel token.

use omgcode_core::provider::github_device::{
    GitHubSignInError, SCOPE, VERIFICATION_ADDRESS, valid_user_code,
};
use omgcode_core::turn::{CancelToken, display_safe_line};

use super::DesktopService;
use super::error::DesktopError;
use super::settings::overview_of;
use super::settings_changes::{
    ChangeGuard, Confirmation, MAX_NAME_INPUT_BYTES, SettingsPrompt, confirm,
};
use super::wire::{GitHubSignInCode, GitHubSignInRequest, SettingsOverview};
use crate::github_sign_in::{GitHubDeviceFlow, GitHubSignInFailure, revoke_page};

/// Makes the GitHub side of a sign-in. Tests replace it so no test can reach
/// GitHub.
pub(crate) type GitHubFlowFactory = fn() -> Box<dyn GitHubDeviceFlow>;

/// Opens GitHub's device page. Tests replace it so no browser starts.
pub(crate) type GitHubPageOpener = fn(&CancelToken) -> Result<(), GitHubSignInError>;

/// The production device flow against github.com.
pub(crate) fn github_dot_com() -> Box<dyn GitHubDeviceFlow> {
    Box::new(crate::GitHubDotCom::default())
}

/// Longest typed client ID examined, in bytes. Core refuses a longer one with
/// its own reason; this bound only stops a larger text being copied.
const MAX_CLIENT_ID_INPUT_BYTES: usize = 65;

/// Removes the registered cancel token when the sign-in ends.
pub(super) struct CancelSlot<'a>(pub(super) &'a std::sync::Mutex<Option<CancelToken>>);

impl Drop for CancelSlot<'_> {
    fn drop(&mut self) {
        if let Ok(mut slot) = self.0.lock() {
            *slot = None;
        }
    }
}

/// Holds the running sign-in's user code for the window and removes it when
/// the sign-in ends, however it ends.
struct CodeSlot<'a>(&'a std::sync::Mutex<Option<String>>);

impl CodeSlot<'_> {
    /// Keep `code` for the window to ask for, when it has GitHub's user code
    /// shape. Any other text is dropped, so nothing else reaches the window
    /// through this slot. A poisoned lock keeps nothing.
    fn publish(&self, code: &str) {
        if valid_user_code(code)
            && let Ok(mut slot) = self.0.lock()
        {
            *slot = Some(code.to_owned());
        }
    }
}

impl Drop for CodeSlot<'_> {
    fn drop(&mut self) {
        if let Ok(mut slot) = self.0.lock() {
            *slot = None;
        }
    }
}

/// What a sign-in asks the operator to confirm.
fn sign_in_confirmation(name: &str, exists: bool, client_id: &str) -> Confirmation {
    let target = if exists {
        format!(
            "replace the stored token of the review host {}",
            display_safe_line(name)
        )
    } else {
        format!("add the GitHub review host {}", display_safe_line(name))
    };
    Confirmation {
        title: "Sign in with GitHub",
        message: format!(
            "Sign in with GitHub through the OAuth app {client}, and {target}?\n\nOMGCode asks github.com for a sign-in code and opens https://github.com/login/device in your browser, where you enter the code and approve the app. It asks for the `{SCOPE}` scope: read and write access to every repository your account can reach, private ones included, and to repositories of organizations that allow the app.\n\nReviews of this host and a `gh` bound to it (Workspace settings) then act with that access. The tokens are kept only in this computer's protected credential store and sent only to github.com and api.github.com. To end the app's access on GitHub, use {revoke}.",
            client = display_safe_line(client_id),
            revoke = display_safe_line(&revoke_page(client_id)),
        ),
    }
}

/// Map a failed sign-in to the window's error. A failure after GitHub issued
/// the token names the page where the operator ends it.
fn sign_in_error(failure: &GitHubSignInFailure, client_id: &str) -> DesktopError {
    match failure {
        GitHubSignInFailure::Settings(error) => DesktopError::from_control(error),
        GitHubSignInFailure::Store(error) => DesktopError::from_credential(error),
        GitHubSignInFailure::SignIn(error) => DesktopError::from_github_sign_in(*error),
        GitHubSignInFailure::Unrecorded(error) => {
            DesktopError::github_token_unrecorded(*error, &revoke_page(client_id))
        }
        GitHubSignInFailure::Record(error) => {
            let mapped = DesktopError::from_review_host_credential(error);
            if let omgcode_core::control::ReviewHostCredentialError::BindingUncertain {
                credential_id,
                ..
            } = error
            {
                mapped.with_uncertain_github_token(credential_id, &revoke_page(client_id))
            } else {
                mapped.with_unrecorded_github_token(&revoke_page(client_id))
            }
        }
    }
}

impl DesktopService {
    /// `settings` only. After a native confirmation that names GitHub, the
    /// `repo` scope, and what acts with the token, sign the named review host
    /// in with GitHub through the operator's OAuth app (ADR-0148). A name that
    /// no host has adds a `github` host; a `github` host's pasted token or
    /// earlier sign-in is replaced and deleted. The call blocks while the
    /// operator is on GitHub, for at most the code's lifetime (GitHub gives
    /// 15 minutes); see
    /// [`settings_cancel_github_sign_in`](Self::settings_cancel_github_sign_in).
    ///
    /// # Errors
    ///
    /// `invalid_request` for an overlong value; `control` for a client ID,
    /// name, or host core refuses; `cancelled`; `stale_revision`;
    /// `settings_change_running`; the credential store codes;
    /// `credential` naming the sign-in's stable code (`access_denied`,
    /// `github_code_expired`, `device_flow_disabled`, and the others);
    /// `credential_orphaned` when the sign-in is recorded but the replaced
    /// token could not be deleted; and `credential_binding_uncertain`.
    pub fn settings_sign_in_github(
        &self,
        request: GitHubSignInRequest,
        prompt: &dyn SettingsPrompt,
    ) -> Result<SettingsOverview, DesktopError> {
        let GitHubSignInRequest {
            revision,
            name,
            client_id,
        } = request;
        if name.len() > MAX_NAME_INPUT_BYTES || client_id.len() > MAX_CLIENT_ID_INPUT_BYTES {
            return Err(DesktopError::invalid_request("A value is too long."));
        }
        let _guard = ChangeGuard::take(&self.inner.settings_change)?;
        // Registered before the confirmation, so a cancel sent while it is
        // open is kept and honoured before anything reaches GitHub.
        let cancel = CancelToken::new();
        let slot = CancelSlot(&self.inner.github_sign_in);
        *slot.0.lock().map_err(|_| DesktopError::poisoned())? = Some(cancel.clone());
        // Every check runs before the confirmation, so the operator is never
        // asked to consent for a name or client ID that would be refused.
        drop(self.inner.open_or_create_control()?);
        let exists = crate::plan_github_sign_in(&self.inner.data_root, &name, &client_id, revision)
            .map_err(|failure| sign_in_error(&failure, &client_id))?;
        omgcode_core::control::CredentialStore::open(&self.inner.data_root)
            .map(|_store| ())
            .map_err(|error| DesktopError::from_credential(&error))?;
        confirm(prompt, &sign_in_confirmation(&name, exists, &client_id))?;
        if cancel.is_cancelled() {
            return Err(DesktopError::cancelled());
        }
        let opener = self.inner.open_github;
        let code = CodeSlot(&self.inner.github_sign_in_code);
        let mut show = |user_code: &str| {
            code.publish(user_code);
            // The window shows the code and the fixed page with **Copy code**,
            // so a browser that does not open leaves the operator to open the
            // page by hand and the sign-in keeps waiting. Only a cancel ends it.
            match opener(&cancel) {
                Ok(()) | Err(GitHubSignInError::Browser) => Ok(()),
                Err(other) => Err(other),
            }
        };
        let mut flow = (self.inner.github_flow)();
        let signed_in = crate::sign_in_with_github(
            &self.inner.data_root,
            &name,
            &client_id,
            revision,
            flow.as_mut(),
            &mut show,
            &cancel,
        );
        drop(code);
        drop(slot);
        let recorded = match &signed_in {
            Ok(_) => true,
            Err(GitHubSignInFailure::Record(error)) => matches!(
                error,
                omgcode_core::control::ReviewHostCredentialError::BindingUncertain { .. }
            ),
            Err(_) => false,
        };
        // A review start in flight holds the token being replaced.
        if recorded && exists {
            self.inner.cancel_review_starts();
        }
        let signed_in = signed_in.map_err(|failure| sign_in_error(&failure, &client_id))?;
        if !signed_in.orphans.is_empty() {
            let orphans: Vec<&omgcode_core::control::CredentialId> =
                signed_in.orphans.iter().collect();
            return Err(DesktopError::replaced_token_orphaned(&orphans));
        }
        // The sign-in is recorded; a failed read must not report it as failed.
        let store = self
            .inner
            .open_or_create_control()
            .map_err(|_| DesktopError::github_signed_in_unread())?;
        Ok(overview_of(&self.inner, store))
    }

    /// `settings` only. Cancel the running GitHub sign-in, if any. It only
    /// sets that sign-in's cancel token. Before GitHub issues the token the
    /// sign-in returns `cancelled` and records nothing; after that and before
    /// recording starts it returns `cancelled` naming the revoke page; once
    /// recording has started the cancel is too late and the sign-in is
    /// recorded (ADR-0148). With none running it does nothing.
    pub fn settings_cancel_github_sign_in(&self) {
        if let Ok(slot) = self.inner.github_sign_in.lock()
            && let Some(cancel) = slot.as_ref()
        {
            cancel.cancel();
        }
    }

    /// `settings` only. The user code of the running GitHub sign-in and the
    /// fixed page to enter it on, for the window to show. `None` before GitHub
    /// issued the code, after the sign-in ends, and when none runs. It takes
    /// nothing and grants nothing: the code is useless without the device
    /// code, which stays in Rust.
    pub fn settings_github_sign_in_code(&self) -> GitHubSignInCode {
        let code = self
            .inner
            .github_sign_in_code
            .lock()
            .ok()
            .and_then(|slot| slot.clone());
        GitHubSignInCode {
            address: code.as_ref().map(|_| VERIFICATION_ADDRESS.to_owned()),
            code,
        }
    }
}

#[cfg(test)]
mod tests;
