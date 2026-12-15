//! Credentialed `git` and `gh` runs (ADR-0149).
//!
//! A model command whose program is `git` or `gh` by its bare name gets the
//! source control accounts its workspace selects: a `git` command that
//! reaches a remote gets every selected account, each sent only to its own
//! web roots, and `gh` gets the workspace's `github` account as `GH_TOKEN`.
//! Everything here runs under the runner's settings lock, before anything is
//! recorded, and a failed check refuses the run; there is no fallback to an
//! unchecked program or to a run without the credential.
//!
//! The checks, in order: network access was requested; the workspace still
//! selects each named account under its identifier; the arguments pass the
//! program's rules; the program, its installation, and every folder on the
//! run's `PATH` pass [`crate::source_control::binaries`]; the repository's
//! configuration passes [`crate::source_control::git_config`]; and each
//! token loads, a GCM login's from the token read before the run.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::control::{
    ControlStore, CredentialManagerToken, CredentialStore, LoadedReviewHost, ReviewHostStatus,
    ToolchainProfile, Zeroizing,
};
use crate::policy::WorkspaceId;
use crate::review_host::ReviewHostKind;
use crate::run_journal::RunAccount;
use crate::source_control::git_config::{Purpose, check_repository};
use crate::source_control::git_environment::{GitAccount, credentialed_git, hardened_for_gh};
use crate::source_control::{binaries, git_arguments};
use crate::workspace::DirectoryRecord;

use super::gh_token::{self, CONFIG_FILES};
use super::{RunError, native_form};

const NEEDS_NETWORK: &str = "a credentialed git or gh run needs network access";
const NOT_SELECTED: &str = "the workspace no longer selects a source control account this run uses";
const NOT_GIT_OR_GH: &str = "only git and gh, by their bare names, get source control accounts";
const ONE_GITHUB: &str = "a credentialed gh run gets exactly one GitHub (github.com) account";
const OUTSIDE_ROOTS: &str = "the profile's gh must lie in a read-only profile root, outside the \
     workspace and every writable granted folder";
const HOLDS_CONFIG: &str = "the folder that holds the profile's gh contains a gh configuration \
     file, so a credentialed run cannot use it as an empty configuration";
const TOKEN_UNUSABLE: &str = "a source control account's token cannot be passed to this run";
const SIGN_IN_REQUIRED: &str = "a source control account needs to log in again in the settings \
     window before its token can be used";

/// What a credentialed run adds to the runner's preparation.
pub(super) struct CredentialedRun {
    /// The accounts, recorded with the run.
    pub(super) accounts: Vec<RunAccount>,
    /// The variables the run gets, after the profile's own.
    pub(super) environment: Vec<(OsString, OsString)>,
    /// Every secret text in `environment`, replaced in the run's output.
    pub(super) secrets: Vec<Zeroizing<Vec<u8>>>,
}

/// The inputs of [`prepare`], all read under the runner's settings lock.
pub(super) struct CredentialedRequest<'a> {
    pub(super) control: &'a ControlStore,
    pub(super) data_root: &'a Path,
    pub(super) workspace_id: WorkspaceId,
    pub(super) workspace: &'a DirectoryRecord,
    pub(super) workspace_path: &'a Path,
    pub(super) working_directory: &'a Path,
    pub(super) profile: &'a ToolchainProfile,
    pub(super) path_entries: &'a [PathBuf],
    pub(super) requested_program: &'a Path,
    pub(super) program: &'a Path,
    pub(super) arguments: &'a [OsString],
    pub(super) network: bool,
    pub(super) accounts: &'a [RunAccount],
    pub(super) fetched: &'a [Arc<CredentialManagerToken>],
}

/// Check a credentialed run and read its tokens. Nothing is recorded.
///
/// The control store must stay open across the call, as
/// [`ControlStore::load_review_host`] requires.
pub(super) fn prepare(request: &CredentialedRequest<'_>) -> Result<CredentialedRun, RunError> {
    if !request.network {
        return Err(RunError::Refused(NEEDS_NETWORK));
    }
    let statuses = selected(request)?;
    let roots = repository_roots(request)?;
    if gh_token::is_gh_program(request.requested_program) {
        prepare_gh(request, &statuses, &roots)
    } else if git_arguments::is_git_program(request.requested_program) {
        prepare_git(request, &statuses, &roots)
    } else {
        Err(RunError::Program(NOT_GIT_OR_GH))
    }
}

/// The accounts the request names, each still selected by the workspace
/// under the same name and identifier. Every account is named once.
fn selected<'a>(request: &CredentialedRequest<'a>) -> Result<Vec<&'a ReviewHostStatus>, RunError> {
    let live = request.control.selected_accounts(request.workspace_id);
    let mut statuses: Vec<&ReviewHostStatus> = Vec::new();
    for account in request.accounts {
        let status = live
            .iter()
            .copied()
            .find(|status| status.id() == account.host_id && status.name() == account.name)
            .ok_or(RunError::Refused(NOT_SELECTED))?;
        if statuses.iter().any(|seen| seen.id() == status.id()) {
            return Err(RunError::Refused(NOT_SELECTED));
        }
        statuses.push(status);
    }
    Ok(statuses)
}

/// The folders a repository's Git folder may lie in: the workspace, every
/// folder granted to it, and a session worktree's recorded common folder,
/// the parent's `.git`, whose configuration is then checked too (ADR-0164).
fn repository_roots(request: &CredentialedRequest<'_>) -> Result<Vec<PathBuf>, RunError> {
    let mut roots = vec![request.workspace_path.to_path_buf()];
    if let Some(record) = request.control.worktree(request.workspace_id) {
        let common = record.common_git();
        if !common.is_current()? {
            return Err(RunError::Refused(
                "the parent repository's .git folder was moved, replaced, or removed",
            ));
        }
        roots.push(native_form(common.live_path()?)?);
    }
    for folder in request.control.granted_folders(request.workspace_id) {
        roots.push(native_form(folder.directory().live_path()?)?);
    }
    Ok(roots)
}

fn prepare_git(
    request: &CredentialedRequest<'_>,
    statuses: &[&ReviewHostStatus],
    roots: &[PathBuf],
) -> Result<CredentialedRun, RunError> {
    if let Some(reason) = git_arguments::argument_refusal(request.arguments) {
        return Err(RunError::Refused(reason));
    }
    binaries::check_git(request.program, request.path_entries)
        .map_err(|error| RunError::SourceControl(error.text().to_owned()))?;
    check_repository(
        request.working_directory,
        request.workspace_path,
        roots,
        Purpose::Git,
    )
    .map_err(|error| RunError::SourceControl(error.text().to_owned()))?;
    let loaded = load_all(request, statuses)?;
    let accounts: Vec<GitAccount<'_>> = loaded
        .iter()
        .map(|host| GitAccount {
            web_roots: host.endpoint().web_roots(),
            username: host.git_username(),
            token: host.token_bytes(),
        })
        .collect();
    let environment = credentialed_git(request.program, request.workspace_path, &accounts);
    Ok(CredentialedRun {
        accounts: records(statuses),
        environment: environment.variables,
        secrets: environment.secrets,
    })
}

fn prepare_gh(
    request: &CredentialedRequest<'_>,
    statuses: &[&ReviewHostStatus],
    roots: &[PathBuf],
) -> Result<CredentialedRun, RunError> {
    let [status] = statuses else {
        return Err(RunError::Refused(ONE_GITHUB));
    };
    if status.kind() != ReviewHostKind::GitHub {
        return Err(RunError::Refused(ONE_GITHUB));
    }
    if let Some(reason) = gh_token::argument_refusal(request.arguments) {
        return Err(RunError::Refused(reason));
    }
    let git = super::search(Path::new("git"), request.path_entries);
    binaries::check_gh(request.program, request.path_entries, git.as_deref())
        .map_err(|error| RunError::SourceControl(error.text().to_owned()))?;
    check_repository(
        request.working_directory,
        request.workspace_path,
        roots,
        Purpose::Gh,
    )
    .map_err(|error| RunError::SourceControl(error.text().to_owned()))?;
    let config = config_folder(request)?;
    let loaded = load_all(request, statuses)?;
    let host = loaded.first().ok_or(RunError::Refused(TOKEN_UNUSABLE))?;
    // `gh_token` checks again that the loaded account is a `github` one.
    let token = host.gh_token().ok_or(RunError::Refused(TOKEN_UNUSABLE))?;
    let mut environment: Vec<(OsString, OsString)> = vec![
        ("GH_TOKEN".into(), token.as_str().into()),
        ("GH_HOST".into(), "github.com".into()),
        ("GH_CONFIG_DIR".into(), config.into_os_string()),
    ];
    for (name, value) in [
        ("GH_PROMPT_DISABLED", "1"),
        ("GH_NO_UPDATE_NOTIFIER", "1"),
        ("GH_NO_EXTENSION_UPDATE_NOTIFIER", "1"),
        ("GH_SPINNER_DISABLED", "1"),
        ("GH_TELEMETRY", "false"),
        ("DO_NOT_TRACK", "1"),
        ("GH_PAGER", "cat"),
        ("NO_COLOR", "1"),
    ] {
        environment.push((name.into(), value.into()));
    }
    // Every git that gh starts runs no hook, helper, or other transport.
    environment.extend(hardened_for_gh(request.program, request.workspace_path));
    Ok(CredentialedRun {
        accounts: records(statuses),
        environment,
        secrets: vec![Zeroizing::new(token.as_bytes().to_vec())],
    })
}

/// Load each account's token. A GCM login takes the token read for it
/// before the run.
fn load_all(
    request: &CredentialedRequest<'_>,
    statuses: &[&ReviewHostStatus],
) -> Result<Vec<LoadedReviewHost>, RunError> {
    let credentials =
        CredentialStore::open(request.data_root).map_err(|_| RunError::Refused(TOKEN_UNUSABLE))?;
    statuses
        .iter()
        .map(|status| {
            let fetched = request
                .fetched
                .iter()
                .find(|token| token.host_id() == status.id())
                .map(Arc::as_ref);
            request
                .control
                .load_review_host(&credentials, status.id(), status.rest_origin(), fetched)
                .map_err(|error| {
                    RunError::Refused(if error.code() == "signin_required" {
                        SIGN_IN_REQUIRED
                    } else {
                        TOKEN_UNUSABLE
                    })
                })
        })
        .collect()
}

fn records(statuses: &[&ReviewHostStatus]) -> Vec<RunAccount> {
    statuses
        .iter()
        .map(|status| RunAccount {
            name: status.name().to_owned(),
            host_id: status.id(),
        })
        .collect()
}

/// The folder that holds the resolved `gh`, used as its configuration
/// folder. It must lie in a read-only profile root and outside the workspace
/// and every granted folder the run may write, and hold no `gh`
/// configuration file now. The binary check already required that only
/// administrators can change it.
fn config_folder(request: &CredentialedRequest<'_>) -> Result<PathBuf, RunError> {
    let resolved =
        fs::canonicalize(request.program).map_err(|_| RunError::Program(OUTSIDE_ROOTS))?;
    let parent = resolved.parent().ok_or(RunError::Program(OUTSIDE_ROOTS))?;
    let directory = DirectoryRecord::capture(parent)?;
    let mut in_root = false;
    for root in request.profile.read_only_roots() {
        in_root = in_root || root.contains(&directory)?;
    }
    let mut writable = request.workspace.contains(&directory)?;
    for folder in request.control.granted_folders(request.workspace_id) {
        if folder.access().write {
            writable = writable || folder.directory().contains(&directory)?;
        }
    }
    if !in_root || writable {
        return Err(RunError::Program(OUTSIDE_ROOTS));
    }
    let folder = native_form(directory.live_path()?)?;
    if CONFIG_FILES
        .iter()
        .any(|name| fs::symlink_metadata(folder.join(name)).is_ok())
    {
        return Err(RunError::Refused(HOLDS_CONFIG));
    }
    Ok(folder)
}

/// Whether the runner must leave a profile variable out of a credentialed
/// run: any that could redirect `gh`, Git, their transport, or the loader.
pub(super) fn replaced_variable(name: &str) -> bool {
    gh_token::replaced_variable(name)
        || crate::source_control::git_environment::replaced_variable(name)
}
