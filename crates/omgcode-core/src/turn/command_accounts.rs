//! The source control accounts a model command gets (ADR-0149).
//!
//! Dispatch and approval review both call [`command_accounts`] under the
//! settings lock, so the accounts are part of the command's digest and an
//! approval never carries over to another set of accounts. The tokens of
//! Git Credential Manager logins are read by [`fetch_logins`] after that
//! lock is released and before the runner opens the settings again; the
//! runner checks that each account is still selected under the same
//! identifier.

use std::path::Path;
use std::sync::Arc;

use crate::control::{ControlStore, CredentialManagerToken, ReviewHostStatus};
use crate::policy::WorkspaceId;
use crate::review_host::ReviewHostKind;
use crate::run::RunAccount;
use crate::source_control::credential_manager::{
    CredentialManager, CredentialManagerAccount, CredentialManagerError,
};
use crate::source_control::git_arguments::{
    self, CREDENTIALED_SUBCOMMANDS, credentialed_subcommand, starts_with_option,
};

use super::CancelToken;

/// The accounts one command gets.
#[derive(Debug, Default)]
pub(crate) struct CommandAccounts {
    /// Recorded with the run and bound into the command's digest.
    pub(crate) accounts: Vec<RunAccount>,
    /// The Git Credential Manager logins among them, whose tokens are read
    /// before the run.
    pub(crate) logins: Vec<CredentialManagerAccount>,
}

/// Why a command that would get accounts is refused before any approval.
#[derive(Debug)]
pub(crate) struct AccountRefusal {
    pub(crate) code: &'static str,
    pub(crate) message: String,
}

const SUBCOMMAND_FIRST: &str = "This workspace has source control accounts, and git sends them \
     only when push, fetch, pull, clone, or ls-remote is the first argument, with no option \
     before it. Run the command again with the subcommand first (use cwd instead of -C).";

/// The accounts `program` with `arguments` gets in `workspace_id`:
///
/// - `gh` by its bare name: the workspace's `github` account, if it selects
///   one, after the `gh` argument rules;
/// - `git` by its bare name whose first argument reaches a remote: every
///   account the workspace selects, after the Git argument rules;
/// - `git` with an option before such a subcommand, while the workspace
///   selects an account: refused, so the model can correct it;
/// - anything else: none, and the command runs as before.
///
/// # Errors
///
/// An [`AccountRefusal`] the model can act on.
pub(crate) fn command_accounts(
    control: &ControlStore,
    workspace_id: WorkspaceId,
    program: &str,
    arguments: &[String],
) -> Result<CommandAccounts, AccountRefusal> {
    let program = Path::new(program);
    let selected = control.selected_accounts(workspace_id);
    if selected.is_empty() {
        return Ok(CommandAccounts::default());
    }
    let chosen: Vec<&ReviewHostStatus> = if crate::run::is_gh_program(program) {
        let github: Vec<&ReviewHostStatus> = selected
            .into_iter()
            .filter(|status| status.kind() == ReviewHostKind::GitHub)
            .collect();
        if github.is_empty() {
            return Ok(CommandAccounts::default());
        }
        if let Some(reason) = crate::run::gh_argument_refusal(arguments) {
            return Err(refused("gh_arguments_refused", reason));
        }
        github
    } else if git_arguments::is_git_program(program) {
        if credentialed_subcommand(arguments).is_none() {
            if starts_with_option(arguments)
                && arguments
                    .iter()
                    .any(|argument| CREDENTIALED_SUBCOMMANDS.contains(&argument.as_str()))
            {
                return Err(AccountRefusal {
                    code: "git_arguments_refused",
                    message: format!(
                        "{SUBCOMMAND_FIRST} Nothing ran and no approval was requested."
                    ),
                });
            }
            return Ok(CommandAccounts::default());
        }
        if let Some(reason) = git_arguments::argument_refusal(arguments) {
            return Err(refused("git_arguments_refused", reason));
        }
        selected
    } else {
        return Ok(CommandAccounts::default());
    };
    Ok(CommandAccounts {
        accounts: chosen
            .iter()
            .map(|status| RunAccount {
                name: status.name().to_owned(),
                host_id: status.id(),
            })
            .collect(),
        logins: chosen
            .iter()
            .filter_map(|status| CredentialManagerAccount::of(status))
            .collect(),
    })
}

fn refused(code: &'static str, reason: &str) -> AccountRefusal {
    AccountRefusal {
        code,
        message: format!("{reason}. Nothing ran and no approval was requested."),
    }
}

/// Read the token of each Git Credential Manager login, without any lock.
/// GCM runs without prompting; a login it cannot answer refuses the run and
/// asks the operator to log in again.
///
/// # Errors
///
/// An [`AccountRefusal`] naming the account, never a path or token.
pub(crate) fn fetch_logins(
    logins: &[CredentialManagerAccount],
    cancel: &CancelToken,
) -> Result<Vec<Arc<CredentialManagerToken>>, AccountRefusal> {
    if logins.is_empty() {
        return Ok(Vec::new());
    }
    let manager = CredentialManager::locate().map_err(|error| login_refusal(&error, None))?;
    logins
        .iter()
        .map(|login| {
            manager
                .read(login, cancel)
                .map(Arc::new)
                .map_err(|error| login_refusal(&error, Some(login.name())))
        })
        .collect()
}

fn login_refusal(error: &CredentialManagerError, account: Option<&str>) -> AccountRefusal {
    let message = match (error, account) {
        (CredentialManagerError::Cancelled, _) => {
            "The turn was cancelled before the source control token was read. Nothing ran."
                .to_owned()
        }
        (CredentialManagerError::NotFound | CredentialManagerError::Untrusted(_), _) => {
            "Git Credential Manager is not installed where OMGCode can trust it, so a logged-in \
             source control account cannot be used. Nothing ran. Do not retry; tell the user."
                .to_owned()
        }
        (_, Some(name)) => format!(
            "The source control account {} has no usable login in Git Credential Manager. \
             Nothing ran. Do not retry; tell the user to choose Log in again for that account \
             in the settings window.",
            super::review::display_safe_line(name)
        ),
        (_, None) => "Git Credential Manager could not be used. Nothing ran. Do not retry; tell \
             the user."
            .to_owned(),
    };
    AccountRefusal {
        code: error.code(),
        message,
    }
}

#[cfg(test)]
mod tests;
