//! Source control accounts from the `settings` window (ADR-0149).
//!
//! An account is a recorded review host. It holds either a token typed once
//! into a write-only field ([`settings_add_review_host`]) or a Git Credential
//! Manager login, added here. For a login, GCM opens its own sign-in window
//! (the browser for GitHub, GitLab, Bitbucket, and Azure DevOps) and keeps
//! the credential in the operator's own credential store; OMGCode records
//! only the account's username and reads the token from GCM just before each
//! use. The webview never sees a token or a GCM answer.
//!
//! A workspace uses an account only once the operator selects it for that
//! workspace, after a native confirmation that names the workspace, the
//! account, the hosts its token goes to, and the commands that get it.
//! Ending a selection narrows access, so it needs no dialog (ADR-0115).
//! The `main` window's new-session dialog can ask for a selection too, for the
//! workspace a session will start in, through the same check, confirmation,
//! and core call (ADR-0183). It can end none.
//!
//! As for every settings change, the store is released before a dialog or a
//! GCM call, and the change is applied with the revision the operator
//! confirmed, so a change made meanwhile is refused as `stale_revision`.
//!
//! [`settings_add_review_host`]: DesktopService::settings_add_review_host

use serde::Deserialize;
use uuid::Uuid;

use omgcode_core::control::{
    ControlError, ControlStore, CredentialManagerLogin, CredentialStore, NewReviewHost,
    valid_git_username,
};
use omgcode_core::policy::WorkspaceId;
use omgcode_core::review_host::{
    MAX_BASE_URL_BYTES, MAX_ORGANIZATION_BYTES, ReviewHostEndpoint, ReviewHostKind,
};
use omgcode_core::source_control::credential_manager::{CredentialManager, CredentialManagerError};
use omgcode_core::turn::{CancelToken, display_safe_line};

use super::DesktopService;
use super::error::DesktopError;
use super::settings::source_control_account_names;
use super::settings_changes::{
    ChangeGuard, Confirmation, MAX_NAME_INPUT_BYTES, SettingsPrompt, check_revision, confirm,
};
use super::settings_github::CancelSlot;
use super::state::folder_of_directory;
use super::wire::{SettingsOverview, WorkspaceAccountSelectRequest};

/// Runs a GCM login. Tests replace it so no test starts GCM.
pub(crate) type CredentialManagerLogIn =
    fn(
        &ReviewHostEndpoint,
        Option<&str>,
        bool,
        &CancelToken,
    ) -> Result<CredentialManagerLogin, CredentialManagerError>;

/// The production login: find and check GCM, then let it log in.
pub(crate) fn log_in_with_credential_manager(
    endpoint: &ReviewHostEndpoint,
    username: Option<&str>,
    again: bool,
    cancel: &CancelToken,
) -> Result<CredentialManagerLogin, CredentialManagerError> {
    CredentialManager::locate()?.log_in(endpoint, username, again, cancel)
}

/// Longest typed username examined, in bytes.
const MAX_USERNAME_INPUT_BYTES: usize = 1024;

/// Arguments of `settings_log_in_source_control`: add an account that logs
/// in through Git Credential Manager.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SourceControlLogInRequest {
    /// The settings revision the window last read.
    pub revision: u64,
    /// The new account's name.
    pub name: String,
    /// The kind of code host.
    pub kind: ReviewHostKind,
    /// The base URL of a self-hosted kind.
    #[serde(default)]
    pub base_url: Option<String>,
    /// The organization of an `azure_devops` account.
    #[serde(default)]
    pub organization: Option<String>,
    /// The username to log in as, to add a second account of a host GCM
    /// already holds a login for. `None` lets GCM choose.
    #[serde(default)]
    pub username: Option<String>,
}

/// Arguments of `settings_log_in_source_control_again`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SourceControlLogInAgainRequest {
    /// The settings revision the window last read.
    pub revision: u64,
    /// A recorded account name.
    pub name: String,
}

/// Arguments of `settings_select_source_control_account` and
/// `settings_deselect_source_control_account`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SourceControlSelectRequest {
    /// The settings revision the window last read.
    pub revision: u64,
    /// A registered workspace.
    pub workspace_id: Uuid,
    /// A recorded account name.
    pub account: String,
}

/// Where an account's token goes, for a confirmation.
fn audience(endpoint: &ReviewHostEndpoint) -> String {
    let mut origins: Vec<String> = endpoint
        .web_roots()
        .iter()
        .map(|root| display_safe_line(root))
        .collect();
    let rest = display_safe_line(&endpoint.rest_origin());
    if !origins.contains(&rest) {
        origins.push(rest);
    }
    origins.join(", ")
}

/// What a login with no username does when GCM already holds one for the
/// host: GCM answers with it and opens no window.
const HELD_LOGIN: &str = "If Git Credential Manager already holds a login for this host, it uses that login without opening a window. To replace it, choose Log in again on the account afterwards.";

/// The note on a refusal that came after GCM finished a login.
const LOGIN_KEPT: &str = "Git Credential Manager kept the new login in this computer's credential store, where your own Git also finds it.";
/// The same note when the login was for a new account.
const ADDED_LOGIN_KEPT: &str = "Git Credential Manager kept the new login in this computer's credential store, where your own Git also finds it. Adding the account again uses that login without a new sign-in.";

fn log_in_confirmation(
    name: &str,
    endpoint: &ReviewHostEndpoint,
    username: Option<&str>,
) -> Confirmation {
    let who = username.map_or_else(String::new, |username| {
        format!(" as {}", display_safe_line(username))
    });
    let held = if username.is_none() {
        format!(" {HELD_LOGIN}")
    } else {
        String::new()
    };
    Confirmation {
        title: "Log in through Git Credential Manager",
        message: format!(
            "Add the source control account {}, {}, and log in{who} through Git Credential Manager?\n\nGit Credential Manager opens its own sign-in window, usually your browser.{held} It keeps the credential in this computer's credential store, where your own Git also finds it. OMGCode records only the username, reads the token from Git Credential Manager just before each use, and sends it only to {}.\n\nNo workspace uses the account until you select it for that workspace.",
            display_safe_line(name),
            display_safe_line(&endpoint.describe()),
            audience(endpoint),
        ),
    }
}

fn log_in_again_confirmation(
    name: &str,
    endpoint: &ReviewHostEndpoint,
    username: Option<&str>,
    replaces_token: bool,
) -> Confirmation {
    let forget = username.map_or_else(
        || format!("\n\n{HELD_LOGIN}"),
        |username| {
            format!(
                "\n\nGit Credential Manager first forgets its saved credential for {} on this host. Your own Git uses the new login too.",
                display_safe_line(username)
            )
        },
    );
    let replaced = if replaces_token {
        "\n\nThe account's stored token is deleted once the login is recorded."
    } else {
        ""
    };
    Confirmation {
        title: "Log in again through Git Credential Manager",
        message: format!(
            "Log the source control account {}, {}, in again through Git Credential Manager?{forget}{replaced}\n\nThe token is sent only to {}.",
            display_safe_line(name),
            display_safe_line(&endpoint.describe()),
            audience(endpoint),
        ),
    }
}

fn select_confirmation(
    workspace_folder: &str,
    account: &str,
    endpoint: &ReviewHostEndpoint,
    replaced: Option<&str>,
) -> Confirmation {
    let gh = if endpoint.kind() == ReviewHostKind::GitHub {
        ", and gh"
    } else {
        ""
    };
    let replaced = replaced.map_or_else(String::new, |old| {
        format!(
            "\n\nThis replaces the account {} for the same host in this workspace.",
            display_safe_line(old)
        )
    });
    Confirmation {
        title: "Give a workspace a source control account",
        message: format!(
            "Let the model's commands in {workspace_folder} use the source control account {}?\n\nThe model's git push, fetch, pull, clone, and ls-remote{gh} then run with this account's token and network access, after OMGCode checks the git and gh programs, their arguments, and the repository's configuration. Git sends the token only to {}. Each command still needs the workspace's command and task networking preferences, and its approval when they ask for one.{replaced}",
            display_safe_line(account),
            audience(endpoint),
        ),
    }
}

/// What the new-session dialog's confirmation adds: the choice is the
/// workspace's, not the session's.
const EVERY_SESSION: &str = "This changes the workspace, so it applies to every session in it, not only the new one. Commands still running with a replaced account are stopped. The new session's git fetch origin runs next, with the workspace's accounts.";

/// The workspace a selection request names and the confirmation it needs.
/// Nothing is recorded.
fn plan_selection(
    store: &ControlStore,
    workspace_id: Uuid,
    account: &str,
) -> Result<(WorkspaceId, Confirmation), DesktopError> {
    let workspace = store
        .registered_workspace(workspace_id)
        .ok_or_else(DesktopError::unknown_workspace)?;
    let (account, replaced) = store
        .plan_account_selection(workspace.id(), account)
        .map_err(|error| DesktopError::from_control(&error))?;
    let confirmation = select_confirmation(
        &folder_of_directory(workspace.directory_path()),
        account.name(),
        account.endpoint(),
        replaced.map(|old| old.name()),
    );
    Ok((workspace.id(), confirmation))
}

/// The window's error for a GCM login that did not finish.
fn log_in_error(error: &CredentialManagerError) -> DesktopError {
    match error {
        CredentialManagerError::Cancelled => DesktopError::cancelled(),
        other => DesktopError::credential_manager(other.code(), &other.to_string()),
    }
}

fn check_username(username: Option<&str>) -> Result<(), DesktopError> {
    match username {
        Some(username) if username.len() > MAX_USERNAME_INPUT_BYTES => {
            Err(DesktopError::invalid_request("A value is too long."))
        }
        Some(username) if !valid_git_username(username) => Err(DesktopError::invalid_request(
            "The username must be 1 to 256 characters, with no colon or control character.",
        )),
        _ => Ok(()),
    }
}

impl DesktopService {
    /// `settings` only. After a native confirmation that names the account,
    /// its host, and where its token goes, add an account that logs in
    /// through Git Credential Manager (ADR-0149). The call blocks while GCM's
    /// own sign-in window is open, for at most 10 minutes; see
    /// [`settings_cancel_source_control_log_in`](Self::settings_cancel_source_control_log_in).
    ///
    /// # Errors
    ///
    /// `invalid_request` for an overlong value or an invalid username;
    /// `control` for a name, kind, or endpoint core refuses, or a login the
    /// host already has; `cancelled`; `credential` with
    /// `credential_manager_unavailable` or `signin_required`;
    /// `stale_revision`; `settings_change_running`; `busy`.
    pub fn settings_log_in_source_control(
        &self,
        request: SourceControlLogInRequest,
        prompt: &dyn SettingsPrompt,
    ) -> Result<SettingsOverview, DesktopError> {
        let SourceControlLogInRequest {
            revision,
            name,
            kind,
            base_url,
            organization,
            username,
        } = request;
        if name.len() > MAX_NAME_INPUT_BYTES
            || base_url
                .as_ref()
                .is_some_and(|text| text.len() > MAX_BASE_URL_BYTES + 1)
            || organization
                .as_ref()
                .is_some_and(|text| text.len() > MAX_ORGANIZATION_BYTES + 1)
        {
            return Err(DesktopError::invalid_request("A value is too long."));
        }
        let username = username.filter(|text| !text.trim().is_empty());
        check_username(username.as_deref())?;
        let _guard = ChangeGuard::take(&self.inner.settings_change)?;
        let cancel = CancelToken::new();
        let slot = CancelSlot(&self.inner.source_control_log_in);
        *slot.0.lock().map_err(|_| DesktopError::poisoned())? = Some(cancel.clone());
        let new_host = NewReviewHost {
            name: &name,
            kind,
            base_url: base_url.as_deref(),
            organization: organization.as_deref(),
        };
        let endpoint = {
            let store = self.inner.open_or_create_control()?;
            check_revision(&store, revision)?;
            store
                .plan_review_host(&new_host)
                .map_err(|error| DesktopError::from_control(&error))?
        };
        confirm(
            prompt,
            &log_in_confirmation(&name, &endpoint, username.as_deref()),
        )?;
        let login =
            (self.inner.log_in_source_control)(&endpoint, username.as_deref(), false, &cancel)
                .map_err(|error| log_in_error(&error))?;
        drop(slot);
        self.apply_checked(|store| {
            store
                .add_credential_manager_account(&new_host, login, revision)
                .map(drop)
                .map_err(|error| DesktopError::from_control(&error).with_note(ADDED_LOGIN_KEPT))
        })
    }

    /// `settings` only. After a native confirmation, log a recorded account
    /// in again through Git Credential Manager (ADR-0149). A login account
    /// first has GCM forget its saved credential for the account's username;
    /// a token account becomes a login and its stored token is deleted.
    ///
    /// # Errors
    ///
    /// As [`settings_log_in_source_control`](Self::settings_log_in_source_control),
    /// plus `control` for an unknown account, the credential store codes, and
    /// `credential_orphaned` when the replaced token could not be deleted.
    pub fn settings_log_in_source_control_again(
        &self,
        request: SourceControlLogInAgainRequest,
        prompt: &dyn SettingsPrompt,
    ) -> Result<SettingsOverview, DesktopError> {
        let SourceControlLogInAgainRequest { revision, name } = request;
        if name.len() > MAX_NAME_INPUT_BYTES {
            return Err(DesktopError::invalid_request("A value is too long."));
        }
        let _guard = ChangeGuard::take(&self.inner.settings_change)?;
        let cancel = CancelToken::new();
        let slot = CancelSlot(&self.inner.source_control_log_in);
        *slot.0.lock().map_err(|_| DesktopError::poisoned())? = Some(cancel.clone());
        let (endpoint, username, replaces_token) = {
            let store = self.inner.open_or_create_control()?;
            check_revision(&store, revision)?;
            let status = store
                .review_host(&name)
                .ok_or_else(|| DesktopError::from_control(&ControlError::UnknownReviewHost))?;
            (
                status.endpoint().clone(),
                status
                    .credential_manager()
                    .map(|login| login.username().to_owned()),
                status.binding().is_some(),
            )
        };
        // The native store retires a replaced token after the login.
        let credentials = CredentialStore::open(&self.inner.data_root)
            .map_err(|error| DesktopError::from_credential(&error))?;
        confirm(
            prompt,
            &log_in_again_confirmation(&name, &endpoint, username.as_deref(), replaces_token),
        )?;
        let login = (self.inner.log_in_source_control)(
            &endpoint,
            username.as_deref(),
            username.is_some(),
            &cancel,
        )
        .map_err(|error| log_in_error(&error))?;
        drop(slot);
        let recorded = std::cell::Cell::new(false);
        let outcome = self.apply_checked(|store| {
            let logged_in = store
                .log_in_account(&credentials, &name, login, revision)
                .map_err(|error| {
                    DesktopError::from_review_host_credential(&error).with_note(LOGIN_KEPT)
                })?;
            recorded.set(true);
            let orphans: Vec<&omgcode_core::control::CredentialId> =
                [&logged_in.orphan, &logged_in.slot_orphan]
                    .into_iter()
                    .flatten()
                    .map(|orphan| &orphan.id)
                    .collect();
            if orphans.is_empty() {
                Ok(())
            } else {
                Err(DesktopError::replaced_token_orphaned(&orphans))
            }
        });
        // A review start in flight holds the replaced token.
        if recorded.get() && replaces_token {
            self.inner.cancel_review_starts();
        }
        outcome
    }

    /// `settings` only. Cancel the running Git Credential Manager login, if
    /// any. It stops GCM and records nothing; with none running it does
    /// nothing.
    pub fn settings_cancel_source_control_log_in(&self) {
        if let Ok(slot) = self.inner.source_control_log_in.lock()
            && let Some(cancel) = slot.as_ref()
        {
            cancel.cancel();
        }
    }

    /// `settings` only. After a native confirmation that names the
    /// workspace, the account, where its token goes, and the commands that
    /// get it, let the workspace use the account (ADR-0149). An account of
    /// the same host that the workspace used is replaced.
    ///
    /// # Errors
    ///
    /// `unknown_workspace`; `control` for an unknown account; `cancelled`;
    /// `stale_revision`; `settings_change_running`; `busy`.
    pub fn settings_select_source_control_account(
        &self,
        request: SourceControlSelectRequest,
        prompt: &dyn SettingsPrompt,
    ) -> Result<SettingsOverview, DesktopError> {
        if request.account.len() > MAX_NAME_INPUT_BYTES {
            return Err(DesktopError::invalid_request("A value is too long."));
        }
        let _guard = ChangeGuard::take(&self.inner.settings_change)?;
        let (workspace_id, confirmation) = {
            let store = self.inner.open_or_create_control()?;
            check_revision(&store, request.revision)?;
            plan_selection(&store, request.workspace_id, &request.account)?
        };
        confirm(prompt, &confirmation)?;
        self.apply(|store| {
            store
                .select_source_control_account(workspace_id, &request.account, request.revision)
                .map(drop)
        })
    }

    /// `main` only. Let the workspace a new session will start in use the
    /// account the new-session dialog chose, after the native confirmation of
    /// [`settings_select_source_control_account`](Self::settings_select_source_control_account)
    /// with a note that the change is the whole workspace's (ADR-0183). It
    /// answers with the names of the accounts the workspace then uses. An
    /// account the workspace already uses opens no dialog and changes nothing.
    ///
    /// The window sends no revision, because it shows no settings: the
    /// confirmation is worded from the settings read here, and the change is
    /// applied only to that revision.
    ///
    /// # Errors
    ///
    /// `unknown_workspace`; `control` for an unknown account;
    /// `worktree_follows_parent` for a session worktree; `cancelled`;
    /// `stale_revision` for a change made while the dialog was open;
    /// `settings_change_running`; `busy`; `runs_not_stopped`;
    /// `runs_unchecked`.
    pub fn workspace_account_select(
        &self,
        request: WorkspaceAccountSelectRequest,
        prompt: &dyn SettingsPrompt,
    ) -> Result<Vec<String>, DesktopError> {
        if request.account.len() > MAX_NAME_INPUT_BYTES {
            return Err(DesktopError::invalid_request("A value is too long."));
        }
        let _guard = ChangeGuard::take(&self.inner.settings_change)?;
        let (workspace_id, mut confirmation, revision) = {
            let store = self
                .inner
                .open_control()?
                .ok_or_else(DesktopError::unknown_workspace)?;
            let (workspace_id, confirmation) =
                plan_selection(&store, request.workspace_id, &request.account)?;
            if store
                .selected_accounts(workspace_id)
                .iter()
                .any(|status| status.name() == request.account)
            {
                return Ok(source_control_account_names(&store, workspace_id));
            }
            (workspace_id, confirmation, store.revision())
        };
        confirmation.message.push_str("\n\n");
        confirmation.message.push_str(EVERY_SESSION);
        confirm(prompt, &confirmation)?;
        let mut names = Vec::new();
        self.apply(|store| {
            store
                .select_source_control_account(workspace_id, &request.account, revision)
                .map(drop)?;
            names = source_control_account_names(store, workspace_id);
            Ok(())
        })?;
        Ok(names)
    }

    /// `settings` only. Stop a workspace using an account (ADR-0149). This
    /// narrows access, so no dialog opens; the runs that use the account are
    /// stopped, and the call waits for them as other settings changes do.
    ///
    /// # Errors
    ///
    /// `unknown_workspace`; `control` for an unknown account or one the
    /// workspace does not use; `stale_revision`; `settings_change_running`;
    /// `busy`; `runs_not_stopped`; `runs_unchecked`.
    pub fn settings_deselect_source_control_account(
        &self,
        request: SourceControlSelectRequest,
    ) -> Result<SettingsOverview, DesktopError> {
        if request.account.len() > MAX_NAME_INPUT_BYTES {
            return Err(DesktopError::invalid_request("A value is too long."));
        }
        let _guard = ChangeGuard::take(&self.inner.settings_change)?;
        self.apply(|store| {
            let workspace_id = store
                .registered_workspace(request.workspace_id)
                .map(|workspace| workspace.id())
                .ok_or(ControlError::UnknownWorkspace)?;
            store.deselect_source_control_account(workspace_id, &request.account, request.revision)
        })
    }
}

#[cfg(test)]
mod tests;
