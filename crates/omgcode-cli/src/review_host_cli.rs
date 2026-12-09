//! Trusted operator commands that record, list, re-key, and remove review
//! hosts (ADR-0143).
//!
//! A review host is a code host a pull request review reads from. Its token is
//! read only from standard input, never from an argument or the environment,
//! and is never echoed, logged, or written to a journal or to output. Output
//! names the host, its endpoint, the opaque credential identifier, and the
//! backend, never a token. The commands only record configuration: no command
//! contacts a host, and no host is claimed to work, except `sign-in-github`,
//! which runs GitHub's device flow against github.com and api.github.com
//! (ADR-0148) and prints the user code, never a token, and `log-in`, which
//! lets Git Credential Manager log the account in (ADR-0149) and records
//! only its username.
//!
//! A review host is also a source control account: a workspace that selects
//! it (`workspace account-select`) gives its model's remote `git` commands,
//! and `gh` for a `github` account, the account's token.
#![forbid(unsafe_code)]

use clap::Subcommand;
use omgcode_core::control::{
    ControlError, CredentialStore, NewReviewHost, ReviewHostCredentialError,
};
use omgcode_core::review_host::ReviewHostKind;
use serde_json::json;
use std::path::Path;

use crate::control_cli::{control_error, open, open_existing};
use crate::credential_cli::{add_orphan_warning, credential_error, read_secret};
use crate::{CliError, print_json};

#[derive(Subcommand)]
pub(crate) enum ReviewHostCommand {
    /// Record a review host and its token. The token is read from standard
    /// input. A name is 1 to 32 characters of a-z, 0-9 and hyphens. `--kind`
    /// is one of `github`, `github_enterprise`, `gitlab`,
    /// `gitlab_self_managed`, `azure_devops`, `azure_devops_server`,
    /// `bitbucket_cloud`, or `bitbucket_data_center`.
    Add {
        name: String,
        #[arg(long)]
        kind: String,
        /// The base URL of a self-hosted kind: `https`, a DNS name, an
        /// optional port and path prefix, and no trailing slash.
        #[arg(long)]
        base_url: Option<String>,
        /// The organization of an `azure_devops` host.
        #[arg(long)]
        organization: Option<String>,
        /// The username Git sends with the token over HTTPS (ADR-0149).
        /// Omitted, the kind's usual one is used.
        #[arg(long)]
        username: Option<String>,
        /// The settings revision the change expects.
        #[arg(long)]
        revision: u64,
    },
    /// Replace the token of a recorded host. The new token is read from
    /// standard input and the old one is deleted after the new binding is
    /// recorded. The endpoint is never edited.
    SetToken {
        name: String,
        /// The username Git sends with the token over HTTPS (ADR-0149).
        #[arg(long)]
        username: Option<String>,
        /// The settings revision the change expects.
        #[arg(long)]
        revision: u64,
    },
    /// Log an account in through Git Credential Manager (ADR-0149), which
    /// opens its own sign-in window, usually the browser, and keeps the
    /// credential in this computer's credential store, shared with your own
    /// Git. OMGCode records only the username and reads the token from GCM
    /// just before each use. A name no account has adds one of `--kind`; a
    /// recorded account logs in again, and GCM first forgets its saved
    /// credential for the account's username. Ctrl-C cancels.
    LogIn {
        name: String,
        /// The kind of a new account; omitted for a recorded one.
        #[arg(long)]
        kind: Option<String>,
        /// The base URL of a self-hosted kind.
        #[arg(long)]
        base_url: Option<String>,
        /// The organization of an `azure_devops` account.
        #[arg(long)]
        organization: Option<String>,
        /// The username to log in as, to add a second account of a host GCM
        /// already holds a login for.
        #[arg(long)]
        username: Option<String>,
        /// The settings revision the change expects.
        #[arg(long)]
        revision: u64,
    },
    /// Sign a review host in with GitHub through your own OAuth app, with
    /// Device Flow enabled (ADR-0148). It asks for the `repo` scope: read and
    /// write access to every repository the account can reach. A name no
    /// host has adds a `github` host; a `github` host's pasted token or
    /// earlier sign-in is replaced and deleted. The command prints GitHub's
    /// code, opens https://github.com/login/device, and waits until you
    /// approve; Ctrl-C cancels.
    SignInGithub {
        name: String,
        /// The OAuth app's client ID, which is public.
        #[arg(long)]
        client_id: String,
        /// The settings revision the change expects.
        #[arg(long)]
        revision: u64,
    },
    /// List the recorded hosts without their tokens.
    List,
    /// Remove a host and its token. The removal is recorded first and the
    /// token's native item is deleted after it.
    Remove {
        name: String,
        /// The settings revision the change expects.
        #[arg(long)]
        revision: u64,
    },
}

pub(crate) fn run(command: ReviewHostCommand, data_root: &Path) -> Result<(), CliError> {
    match command {
        ReviewHostCommand::Add {
            name,
            kind,
            base_url,
            organization,
            username,
            revision,
        } => add(
            data_root,
            &NewReviewHost {
                name: &name,
                kind: parse_kind(&kind)?,
                base_url: base_url.as_deref(),
                organization: organization.as_deref(),
            },
            username.as_deref(),
            revision,
        ),
        ReviewHostCommand::SetToken {
            name,
            username,
            revision,
        } => set_token(data_root, &name, username.as_deref(), revision),
        ReviewHostCommand::LogIn {
            name,
            kind,
            base_url,
            organization,
            username,
            revision,
        } => {
            let kind = kind.as_deref().map(parse_kind).transpose()?;
            log_in(
                data_root,
                &name,
                kind.map(|kind| NewReviewHost {
                    name: &name,
                    kind,
                    base_url: base_url.as_deref(),
                    organization: organization.as_deref(),
                }),
                username.as_deref(),
                revision,
            )
        }
        ReviewHostCommand::SignInGithub {
            name,
            client_id,
            revision,
        } => sign_in_github(data_root, &name, &client_id, revision),
        ReviewHostCommand::List => list(data_root),
        ReviewHostCommand::Remove { name, revision } => remove(data_root, &name, revision),
    }
}

fn parse_kind(kind: &str) -> Result<ReviewHostKind, CliError> {
    ReviewHostKind::parse(kind).ok_or_else(|| {
        CliError::new(
            "configuration",
            format!(
                "Kind must be one of {}",
                ReviewHostKind::ALL.map(ReviewHostKind::as_str).join(", ")
            ),
        )
    })
}

fn add(
    data_root: &Path,
    host: &NewReviewHost<'_>,
    username: Option<&str>,
    revision: u64,
) -> Result<(), CliError> {
    // Read the token before the control store is opened, so its lock is never
    // held while standard input is awaited. A host that cannot be recorded is
    // refused before the token is stored.
    let token = read_secret()?;
    let mut store = open(data_root)?;
    store.plan_review_host(host).map_err(control_error)?;
    let credentials = CredentialStore::open(data_root).map_err(credential_error)?;
    let added = store
        .add_token_account(&credentials, host, &token, username, revision)
        .map_err(review_host_error)?;
    drop(token);
    print_json(&json!({
        "review_host": store.review_host(host.name),
        "revision": store.revision(),
        "host_id": added.host_id,
    }))
}

/// Log an account in through Git Credential Manager (ADR-0149). The
/// settings store is not held while GCM's window is open.
fn log_in(
    data_root: &Path,
    name: &str,
    new: Option<NewReviewHost<'_>>,
    username: Option<&str>,
    revision: u64,
) -> Result<(), CliError> {
    use omgcode_core::source_control::credential_manager::CredentialManager;

    let (endpoint, recorded) = {
        let store = open(data_root)?;
        // A stale revision is refused before anyone signs in.
        if store.revision() != revision {
            return Err(control_error(ControlError::Conflict {
                expected: revision,
                actual: store.revision(),
            }));
        }
        match &new {
            Some(host) => (store.plan_review_host(host).map_err(control_error)?, None),
            None => {
                let status = store.review_host(name).ok_or_else(|| {
                    CliError::new(
                        "control",
                        "No account has this name; give --kind to add one",
                    )
                })?;
                let login = status
                    .credential_manager()
                    .map(|login| login.username().to_owned());
                (status.endpoint().clone(), Some(login))
            }
        }
    };
    let (username, again) = match &recorded {
        Some(Some(recorded)) => (Some(recorded.as_str()), true),
        _ => (username, false),
    };
    let cancel = omgcode_core::turn::CancelToken::new();
    let interrupts = crate::cancel_on_interrupt(&cancel)?;
    eprintln!("Git Credential Manager opens its sign-in window. Ctrl-C cancels.");
    let result = CredentialManager::locate()
        .and_then(|manager| manager.log_in(&endpoint, username, again, &cancel));
    crate::stop_interrupts(interrupts);
    let login = result.map_err(|error| CliError::new(error.code(), error.to_string()))?;
    let found = login.username().to_owned();
    let mut store = open(data_root)?;
    let mut output = match new {
        Some(host) => {
            let host_id = store
                .add_credential_manager_account(&host, login, revision)
                .map_err(|error| login_kept(control_error(error), ADDED_LOGIN_KEPT))?;
            json!({ "host_id": host_id })
        }
        None => {
            let credentials = CredentialStore::open(data_root).map_err(credential_error)?;
            let logged_in = store
                .log_in_account(&credentials, name, login, revision)
                .map_err(|error| login_kept(review_host_error(error), LOGIN_KEPT))?;
            let mut output = json!({
                "host_id": logged_in.host_id,
                "replaced_credential_id": logged_in.replaced.as_ref().map(|id| id.as_str()),
            });
            add_orphan_warning(&mut output, logged_in.orphan.as_ref());
            add_slot_orphan_warning(&mut output, logged_in.slot_orphan.as_ref());
            output
        }
    };
    output["review_host"] = json!(store.review_host(name));
    output["username"] = json!(found);
    output["revision"] = json!(store.revision());
    print_json(&output)
}

/// The note on a refusal that came after GCM finished a login.
const LOGIN_KEPT: &str = "Git Credential Manager kept the new login in this computer's credential store, where your own Git also finds it.";
/// The same note when the login was for a new account.
const ADDED_LOGIN_KEPT: &str = "Git Credential Manager kept the new login in this computer's credential store, where your own Git also finds it. Adding the account again uses that login without a new sign-in.";

/// A refusal that came after GCM finished a login says that GCM kept it.
fn login_kept(mut error: CliError, note: &str) -> CliError {
    error.message.push(' ');
    error.message.push_str(note);
    error
}

fn set_token(
    data_root: &Path,
    name: &str,
    username: Option<&str>,
    revision: u64,
) -> Result<(), CliError> {
    let token = read_secret()?;
    let mut store = open_existing(data_root)?
        .ok_or_else(|| CliError::new("control", "Workspace control is not initialized"))?;
    let credentials = CredentialStore::open(data_root).map_err(credential_error)?;
    let set = store
        .set_account_token(&credentials, name, &token, username, revision)
        .map_err(review_host_error)?;
    drop(token);
    let mut output = json!({
        "review_host": store.review_host(name),
        "revision": store.revision(),
        "replaced_credential_id": set.replaced.as_ref().map(|id| id.as_str()),
    });
    add_orphan_warning(&mut output, set.orphan.as_ref());
    add_slot_orphan_warning(&mut output, set.slot_orphan.as_ref());
    print_json(&output)
}

/// Sign a host in with GitHub (ADR-0148). The settings store is not held while
/// the operator is on GitHub. The code goes to standard error with the page
/// to enter it on; standard output gets the JSON result alone.
fn sign_in_github(
    data_root: &Path,
    name: &str,
    client_id: &str,
    revision: u64,
) -> Result<(), CliError> {
    let cancel = omgcode_core::turn::CancelToken::new();
    let interrupts = crate::cancel_on_interrupt(&cancel)?;
    let mut show = |code: &str| {
        eprintln!(
            "Enter the code {code} at {} and approve the app. Ctrl-C cancels.",
            omgcode_core::provider::github_device::VERIFICATION_ADDRESS
        );
        if omgcode_app::open_verification_page(&cancel).is_err() {
            eprintln!("The system browser could not be opened; open the address yourself.");
        }
        Ok(())
    };
    let mut flow = omgcode_app::GitHubDotCom::default();
    let result = omgcode_app::sign_in_with_github(
        data_root, name, client_id, revision, &mut flow, &mut show, &cancel,
    );
    crate::stop_interrupts(interrupts);
    let signed_in = result.map_err(|failure| sign_in_error(failure, client_id))?;
    let mut output = json!({
        "review_host_sign_in": {
            "host": signed_in.host,
            "added": signed_in.added,
            "login": signed_in.login,
            "scopes": signed_in.scopes,
            "expiring": signed_in.expiring,
            "credential_id": signed_in.credential_id.as_str(),
            "revision": signed_in.revision,
            "revoke_page": omgcode_app::revoke_page(client_id),
        },
    });
    if !signed_in.orphans.is_empty() {
        output["orphaned_credential_ids"] = json!(
            signed_in
                .orphans
                .iter()
                .map(omgcode_core::control::CredentialId::as_str)
                .collect::<Vec<_>>()
        );
    }
    print_json(&output)
}

/// Stable codes for a failed GitHub sign-in: the sign-in's own code (such as
/// `access_denied` or `github_code_expired`), `cancelled`, or a settings,
/// store, or recording code. A failure after GitHub issued a token names the
/// page where the operator ends it.
fn sign_in_error(failure: omgcode_app::GitHubSignInFailure, client_id: &str) -> CliError {
    use omgcode_app::GitHubSignInFailure as Failure;
    match failure {
        Failure::Settings(error) => control_error(error),
        Failure::Store(error) => credential_error(error),
        Failure::SignIn(error) => CliError::new(error.code(), error.to_string()),
        Failure::Unrecorded(error) => CliError::new(
            error.code(),
            format!(
                "{error}. {}; end it at {}.",
                omgcode_app::unrecorded_token_text(error),
                omgcode_app::revoke_page(client_id)
            ),
        ),
        Failure::Record(error) => {
            // An uncertain binding may be the host's usable token once
            // replayed, so it is not called unrecorded. A host signed in
            // before shows its earlier sign-in either way, so the check
            // names the new item.
            let uncertain = match &error {
                omgcode_core::control::ReviewHostCredentialError::BindingUncertain {
                    credential_id,
                    ..
                } => Some(credential_id.clone()),
                _ => None,
            };
            let mut error = review_host_error(error);
            error.message = if let Some(credential_id) = uncertain {
                format!(
                    "{} If `review-host list` does not show item {credential_id} for the host, GitHub issued a token that was not recorded; end it at {}.",
                    error.message,
                    omgcode_app::revoke_page(client_id)
                )
            } else {
                format!(
                    "{} GitHub issued a token that was not recorded; end it at {}.",
                    error.message,
                    omgcode_app::revoke_page(client_id)
                )
            };
            error
        }
    }
}

/// Name the companion slot of an ended GitHub sign-in that could not be
/// deleted (ADR-0148). No record names it, so nothing sends it.
fn add_slot_orphan_warning(
    output: &mut serde_json::Value,
    orphan: Option<&omgcode_core::control::OrphanedCredential>,
) {
    if let (Some(orphan), Some(object)) = (orphan, output.as_object_mut()) {
        object.insert(
            "slot_warning".to_owned(),
            json!({
                "code": "credential_orphaned",
                "credential_id": orphan.id.as_str(),
                "message": format!(
                    "The ended GitHub sign-in's second token slot could not be deleted: {}. Remove it manually.",
                    orphan.error
                ),
            }),
        );
    }
}

fn list(data_root: &Path) -> Result<(), CliError> {
    let (hosts, revision) = match open_existing(data_root)? {
        Some(store) => (store.review_hosts().to_vec(), store.revision()),
        None => (Vec::new(), 0),
    };
    print_json(&json!({ "review_hosts": hosts, "revision": revision }))
}

fn remove(data_root: &Path, name: &str, revision: u64) -> Result<(), CliError> {
    let removal =
        omgcode_app::remove_review_host(data_root, name, revision).map_err(review_host_error)?;
    let mut output = json!({
        "removed_review_host": {
            "name": removal.name,
            "host_id": removal.host_id,
            "credential_id": removal.removed.as_ref().map(|id| id.as_str()),
            "closed_reviews": removal.closed_reviews,
        },
    });
    add_orphan_warning(&mut output, removal.orphan.as_ref());
    add_slot_orphan_warning(&mut output, removal.slot_orphan.as_ref());
    add_review_removal_warning(&mut output, &removal.incomplete());
    print_json(&output)
}

/// Name the closed reviews whose folders were not deleted. The host and its
/// token are removed either way; a review's folder is retried by removing the
/// review from the desktop application, which no command here does.
fn add_review_removal_warning(output: &mut serde_json::Value, incomplete: &[uuid::Uuid]) {
    if let (false, Some(object)) = (incomplete.is_empty(), output.as_object_mut()) {
        object.insert(
            omgcode_app::REMOVAL_INCOMPLETE.to_owned(),
            json!({
                "code": omgcode_app::REMOVAL_INCOMPLETE,
                "reviews": incomplete,
                "message": "The host is removed and these reviews are closed, but their folders were not deleted. Remove each review in the desktop application to retry.",
            }),
        );
    }
}

/// Stable error codes for a review host command, with the native-store codes
/// of the provider credential commands.
fn review_host_error(error: ReviewHostCredentialError) -> CliError {
    match error {
        ReviewHostCredentialError::Control(error) => control_error(error),
        ReviewHostCredentialError::Credential(error) => credential_error(error),
        error @ (ReviewHostCredentialError::Unrecorded { .. }
        | ReviewHostCredentialError::Unstored { .. }) => {
            CliError::new("credential_orphaned", error.to_string())
        }
        error @ ReviewHostCredentialError::RemovalUncertain { .. } => {
            CliError::new("credential_removal_uncertain", error.to_string())
        }
        error @ ReviewHostCredentialError::BindingUncertain { .. } => {
            let replaced = match &error {
                ReviewHostCredentialError::BindingUncertain {
                    replaced: Some(old),
                    ..
                } => format!(
                    " If the new binding is recorded, the replaced credential {old} is no longer bound and was not deleted; delete it by hand."
                ),
                _ => String::new(),
            };
            CliError::new(
                "credential_binding_uncertain",
                format!("{error}.{replaced}"),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use omgcode_core::control::{ControlError, CredentialError, CredentialId};
    use std::io;

    const NEW: &str = "0123456789ab4def8123456789abcdef";
    const OLD: &str = "fedcba9876544321a123456789abcdef";

    fn id(text: &str) -> CredentialId {
        CredentialId::parse(text).expect("credential id")
    }

    /// A sign-in GitHub ended keeps the sign-in's own code; a token GitHub
    /// issued but that was not recorded names the page that ends it.
    #[test]
    fn a_failed_github_sign_in_keeps_its_code_and_names_the_revoke_page() {
        use omgcode_app::GitHubSignInFailure as Failure;
        use omgcode_core::provider::github_device::GitHubSignInError;
        let error = sign_in_error(
            Failure::SignIn(GitHubSignInError::AccessDenied),
            "Ov23liClient",
        );
        assert_eq!(error.code, "access_denied");
        let error = sign_in_error(
            Failure::SignIn(GitHubSignInError::Cancelled),
            "Ov23liClient",
        );
        assert_eq!(error.code, "cancelled");
        let error = sign_in_error(
            Failure::Record(ReviewHostCredentialError::Control(ControlError::Conflict {
                expected: 3,
                actual: 4,
            })),
            "Ov23liClient",
        );
        assert_eq!(error.code, "control");
        assert!(
            error
                .message
                .contains("https://github.com/settings/connections/applications/Ov23liClient"),
            "{}",
            error.message
        );
        let error = sign_in_error(
            Failure::Unrecorded(GitHubSignInError::ScopeMissing),
            "Ov23liClient",
        );
        assert_eq!(error.code, "github_scope_missing");
        assert!(
            error
                .message
                .contains("https://github.com/settings/connections/applications/Ov23liClient"),
            "{}",
            error.message
        );
        // A poll whose answer was lost may have issued a token.
        let error = sign_in_error(
            Failure::Unrecorded(GitHubSignInError::TokenUncertain),
            "Ov23liClient",
        );
        assert_eq!(error.code, "github_token_uncertain");
        assert!(
            error.message.contains("GitHub may have issued a token"),
            "{}",
            error.message
        );
        assert!(
            error
                .message
                .contains("https://github.com/settings/connections/applications/Ov23liClient"),
            "{}",
            error.message
        );
    }

    /// A closed review whose folder stayed is named under its stable code; a
    /// removal that left nothing adds no field.
    #[test]
    fn an_incomplete_review_removal_is_named_and_a_complete_one_adds_nothing() {
        let mut output = json!({ "removed_review_host": {} });
        add_review_removal_warning(&mut output, &[]);
        assert!(output.get("review_removal_incomplete").is_none());

        let review = uuid::Uuid::new_v4();
        add_review_removal_warning(&mut output, &[review]);
        let warning = &output["review_removal_incomplete"];
        assert_eq!(warning["code"], "review_removal_incomplete");
        assert_eq!(warning["reviews"], json!([review]));
        assert!(
            warning["message"]
                .as_str()
                .is_some_and(|text| text.contains("desktop application"))
        );
    }

    /// Failures that leave an item behind name its identifier under a stable
    /// code, and the recovery text names the commands that exist.
    #[test]
    fn credential_failures_have_stable_codes_and_name_the_identifier() {
        let error = review_host_error(ReviewHostCredentialError::Unstored {
            error: CredentialError::Io(io::Error::other("directory sync failed")),
            credential_id: id(NEW),
            cleanup: CredentialError::Locked,
        });
        assert_eq!(error.code, "credential_orphaned");
        assert!(error.message.contains(NEW), "{}", error.message);

        let error = review_host_error(ReviewHostCredentialError::BindingUncertain {
            error: ControlError::Io(io::Error::other("sync failed")),
            credential_id: id(NEW),
            replaced: Some(id(OLD)),
        });
        assert_eq!(error.code, "credential_binding_uncertain");
        for expected in [NEW, OLD, "review-host list", "review-host set-token"] {
            assert!(error.message.contains(expected), "{}", error.message);
        }

        let error = review_host_error(ReviewHostCredentialError::BindingUncertain {
            error: ControlError::Io(io::Error::other("sync failed")),
            credential_id: id(NEW),
            replaced: None,
        });
        assert!(
            !error.message.contains("replaced credential"),
            "{}",
            error.message
        );

        // A removal whose record may exist leaves an item that `review-host
        // list` will not show once replay removes the host.
        let error = review_host_error(ReviewHostCredentialError::RemovalUncertain {
            error: ControlError::Io(io::Error::other("sync failed")),
            credential_id: id(NEW),
        });
        assert_eq!(error.code, "credential_removal_uncertain");
        for expected in [NEW, "review-host list", "remove it again"] {
            assert!(error.message.contains(expected), "{}", error.message);
        }

        let error = review_host_error(ReviewHostCredentialError::Credential(
            CredentialError::Locked,
        ));
        assert_eq!(error.code, "credential_locked");
        let error = review_host_error(ReviewHostCredentialError::Control(
            ControlError::UnknownReviewHost,
        ));
        assert_eq!(error.code, "control");
    }
}
