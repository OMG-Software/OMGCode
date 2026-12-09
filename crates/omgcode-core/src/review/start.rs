//! Starting a review: read the address, fetch the pull request into a new
//! review folder, record the review workspace, and create its session.
//!
//! The order keeps every step undoable. The settings lock is held only to read
//! the host list, to record the review workspace, and to bind the skill, never
//! across a request. The folder is created first and deleted again on any
//! failure or cancel, so nothing is recorded for a review that did not start.
//! A crash between the folder and its record leaves an unrecorded folder,
//! which the next start sweeps once it is a day old (a fetch is stopped long
//! before that).

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use uuid::Uuid;

use super::adapter::HostHttp;
use super::adapters::{adapter_for, pull_request_number};
use super::context::build_context;
use super::error::ReviewError;
use super::fetch::{FetchProgress, fetch_review};
use super::folder::{ReviewFolder, delete_folder, is_absent};
use super::github::Lookup;
use super::model::{MAX_FETCH_REQUESTS, display_text};
use super::tools::{ledger_stem, remove_ledger_files};
use super::url::{UrlHost, parse_pull_request_url};
use crate::control::{
    ControlError, ControlStore, CredentialManagerToken, CredentialStore, LoadedReviewHost,
    ReviewCloseReason, ReviewFolderState, ReviewHostUseError,
};
use crate::policy::WorkspaceId;
use crate::review_host::{ReviewHostClient, ReviewHostError};
use crate::session::{ReviewStarted, SessionError, SessionJournal};
use crate::skills::SkillName;
use crate::source_control::credential_manager::{CredentialManager, CredentialManagerAccount};
use crate::turn::CancelToken;

/// The refusal when no review host is recorded at all: nothing was sent.
pub(crate) const NO_HOST_TEXT: &str = "no source control account is recorded, so nothing was sent; add an account for the code host in Settings > System > Source control, then start the review again";
/// The refusal when hosts are recorded but none owns the address.
pub(crate) const UNMATCHED_TEXT: &str = "the address is not a pull request address of a recorded source control account, so nothing was sent; check the address, or add an account for its host in Settings > System > Source control";

/// How old an unrecorded review folder must be before a start deletes it.
const ORPHAN_AGE: Duration = Duration::from_secs(24 * 60 * 60);
/// The most entries of the reviews folder one sweep looks at.
const MAX_SWEPT_ENTRIES: usize = 4_096;

/// What the operator asked for.
pub struct StartRequest<'a> {
    /// The application data root.
    pub data_directory: &'a Path,
    /// The pull request address as typed.
    pub address: &'a str,
    /// The registered review skill the session binds.
    pub skill: &'a SkillName,
}

/// A review that started.
#[derive(Debug)]
pub struct StartedReview {
    /// The review's identifier, which is also its workspace and folder name.
    pub review_id: Uuid,
    /// The session that was created for it.
    pub session_id: Uuid,
    /// Whether more than 1,000 files changed.
    pub partial: bool,
    /// Changed files without stored content, by outcome.
    pub incomplete: BTreeMap<String, u32>,
}

/// Start a review.
///
/// `prepare` runs with the new session's identifier before its journal is
/// visible, as for an ordinary desktop session, so a provider choice that
/// fails leaves no session. `progress` and `cancel` belong to the caller, which
/// polls the first and may trip the second.
///
/// # Errors
///
/// A [`ReviewError`] with a stable code, or the error `prepare` returned. On
/// any error the review folder is gone and nothing is recorded.
pub fn start_review<E: From<ReviewError>>(
    request: &StartRequest<'_>,
    progress: &FetchProgress,
    cancel: &CancelToken,
    prepare: impl FnOnce(Uuid) -> Result<(), E>,
) -> Result<StartedReview, E> {
    start_with(
        request,
        progress,
        cancel,
        prepare,
        &LoadedReviewHost::client,
    )
}

/// How a loaded host becomes a client. Tests give a loopback one.
type MakeClient<'a> = &'a dyn Fn(&LoadedReviewHost) -> Result<ReviewHostClient, ReviewHostError>;

/// [`start_review`] with the client built by `make_client`.
pub(crate) fn start_with<E: From<ReviewError>>(
    request: &StartRequest<'_>,
    progress: &FetchProgress,
    cancel: &CancelToken,
    prepare: impl FnOnce(Uuid) -> Result<(), E>,
    make_client: MakeClient<'_>,
) -> Result<StartedReview, E> {
    let data_directory = request.data_directory;
    // The addressed host's GitHub sign-in is refreshed before its token is
    // loaded, outside the settings lock (ADR-0148). No other host is
    // contacted, and a failure shows when the load refuses the token.
    // A Git Credential Manager login's token is read the same way (ADR-0149);
    // a failure shows when the load finds no token for the account.
    let refresh = |host_id: Uuid| {
        let _failures =
            crate::control::refresh_github_sign_in_of_host(data_directory, host_id, cancel);
        credential_manager_token(data_directory, host_id, cancel)
    };
    let refreshed = addressed_host(request);
    let fetched = refreshed.and_then(refresh);
    let first = plan(request, make_client, fetched.clone());
    // The host can be replaced or added between that look and the plan's. Then
    // the host the plan now names is refreshed once and the plan made again,
    // so its token is the refreshed one.
    let now_named = match &first {
        Ok(plan) => Some(plan.host_id),
        Err(_) => addressed_host(request),
    };
    let plan = match now_named {
        Some(host_id) if Some(host_id) != refreshed => {
            drop(first);
            let fetched = refresh(host_id);
            plan(request, make_client, fetched)?
        }
        _ => first?,
    };
    sweep_orphans(data_directory);
    cancelled(cancel)?;

    let (mut folder, folder_path) = ReviewFolder::create(&plan.root, *plan.id.as_uuid())?;
    let outcome = fetch_and_record(request, &plan, &mut folder, progress, cancel, prepare);
    drop(folder);
    match outcome {
        Ok(started) => Ok(started),
        Err((error, recorded)) => {
            if recorded
                && let Ok(Some(mut store)) = ControlStore::open_existing_waiting(data_directory)
            {
                let _ = store.close_review_workspace(plan.id, ReviewCloseReason::Removed);
            }
            delete_folder(&folder_path);
            remove_ledger_files(&plan.root, *plan.id.as_uuid());
            Err(error)
        }
    }
}

/// The recorded host the request's address names, read with the settings
/// released at once. `None` for any refusal, which [`plan`] reports itself.
fn addressed_host(request: &StartRequest<'_>) -> Option<Uuid> {
    let store = ControlStore::open_existing_waiting(request.data_directory)
        .ok()
        .flatten()?;
    let hosts: Vec<UrlHost<'_>> = store
        .review_hosts()
        .iter()
        .map(|status| UrlHost {
            id: status.id(),
            name: status.name(),
            kind: status.kind(),
            endpoint: status.endpoint(),
        })
        .collect();
    parse_pull_request_url(request.address, &hosts)
        .ok()
        .map(|parsed| parsed.host_id)
}

/// The token of `host_id`'s Git Credential Manager login, read with the
/// settings released. `None` when the host is not a GCM login or GCM returns
/// no token for it.
fn credential_manager_token(
    data_directory: &Path,
    host_id: Uuid,
    cancel: &CancelToken,
) -> Option<Arc<CredentialManagerToken>> {
    let login = {
        let store = ControlStore::open_existing_waiting(data_directory)
            .ok()
            .flatten()?;
        store
            .review_hosts()
            .iter()
            .find(|status| status.id() == host_id)
            .and_then(CredentialManagerAccount::of)?
    };
    let manager = CredentialManager::locate().ok()?;
    manager.read(&login, cancel).ok().map(Arc::new)
}

/// What the first look at the settings decided.
struct Plan {
    id: WorkspaceId,
    root: std::path::PathBuf,
    host_id: Uuid,
    host_name: String,
    kind: crate::review_host::ReviewHostKind,
    rest_origin: String,
    pull_request: super::url::PullRequestRef,
    client: crate::review_host::ReviewHostClient,
    /// The GCM login's token the plan loaded, checked again when the review
    /// is recorded.
    fetched: Option<Arc<CredentialManagerToken>>,
}

fn plan(
    request: &StartRequest<'_>,
    make_client: MakeClient<'_>,
    fetched: Option<Arc<CredentialManagerToken>>,
) -> Result<Plan, ReviewError> {
    let store = ControlStore::open_existing_waiting(request.data_directory)
        .map_err(control_refusal)?
        .ok_or(ReviewError::Refused(
            "settings_unavailable",
            "the settings store cannot be used",
        ))?;
    let hosts: Vec<UrlHost<'_>> = store
        .review_hosts()
        .iter()
        .map(|status| UrlHost {
            id: status.id(),
            name: status.name(),
            kind: status.kind(),
            endpoint: status.endpoint(),
        })
        .collect();
    let parsed =
        parse_pull_request_url(request.address, &hosts).map_err(|refusal| match refusal {
            // Nothing has been sent, so the text says what to record, not what a
            // host answered.
            super::url::UrlRefusal::Unrecognised if hosts.is_empty() => {
                ReviewError::Refused("review_address_unrecognised", NO_HOST_TEXT)
            }
            super::url::UrlRefusal::Unrecognised => {
                ReviewError::Refused("review_address_unrecognised", UNMATCHED_TEXT)
            }
            super::url::UrlRefusal::Ambiguous => {
                ReviewError::Refused("review_address_ambiguous", refusal.reason())
            }
        })?;
    let status = store
        .review_hosts()
        .iter()
        .find(|status| status.id() == parsed.host_id)
        .ok_or(ReviewError::Refused(
            "review_host_unknown",
            "the review host is not recorded",
        ))?;
    let (kind, host_name, rest_origin) = (
        status.kind(),
        status.name().to_owned(),
        status.rest_origin().to_owned(),
    );
    // A kind without an adapter is refused before anything is created.
    check_adapter(kind, &parsed.pull_request)?;
    store
        .check_review_may_start(parsed.host_id)
        .map_err(control_refusal)?;
    // Failing early here saves a long fetch for a skill that cannot bind.
    store
        .review_skill_binding(request.skill)
        .map_err(|error| ReviewError::Refused(error.code(), "the review skill cannot be bound"))?;
    let credentials = CredentialStore::open(request.data_directory).map_err(|_| {
        ReviewError::Refused(
            "review_host_unavailable",
            "the host's token cannot be read; nothing was sent",
        )
    })?;
    let loaded = store
        .load_review_host(
            &credentials,
            parsed.host_id,
            &rest_origin,
            fetched.as_deref(),
        )
        .map_err(host_use_refusal)?;
    let client = make_client(&loaded)?;
    let root = store.review_folder_root().map_err(control_refusal)?;
    // The lock is released before any request.
    drop(store);
    Ok(Plan {
        id: WorkspaceId::fresh(),
        root,
        host_id: parsed.host_id,
        host_name,
        kind,
        rest_origin,
        pull_request: parsed.pull_request,
        client,
        fetched,
    })
}

fn check_adapter(
    kind: crate::review_host::ReviewHostKind,
    pull_request: &super::url::PullRequestRef,
) -> Result<(), ReviewError> {
    super::adapters::supports(kind, pull_request)
}

type Failure<E> = (E, bool);

fn fetch_and_record<E: From<ReviewError>>(
    request: &StartRequest<'_>,
    plan: &Plan,
    folder: &mut ReviewFolder,
    progress: &FetchProgress,
    cancel: &CancelToken,
    prepare: impl FnOnce(Uuid) -> Result<(), E>,
) -> Result<StartedReview, Failure<E>> {
    let fail = |error: ReviewError| (E::from(error), false);
    let http = HostHttp::new(&plan.client, cancel, MAX_FETCH_REQUESTS);
    let mut adapter =
        adapter_for(plan.kind, http, &plan.pull_request, Lookup::Tree).map_err(fail)?;
    let output = fetch_review(
        adapter.as_mut(),
        folder,
        super::model::host_ref(plan.host_id, &plan.host_name, plan.kind, &plan.rest_origin),
        *plan.id.as_uuid(),
        pull_request_number(&plan.pull_request),
        progress,
        cancel,
    )
    .map_err(fail)?;
    drop(adapter);
    cancelled(cancel).map_err(fail)?;

    let manifest = &output.manifest;
    let built = build_context(manifest, &output.description);
    let incomplete = manifest.incomplete_counts();
    let started = ReviewStarted {
        review_id: *plan.id.as_uuid(),
        host: manifest.host.clone(),
        target_repository: manifest.target_repository.clone(),
        source_repository: manifest.source_repository.clone(),
        pull_request: manifest.pull_request,
        base_commit: manifest.base_commit.clone(),
        head_commit: manifest.head_commit.clone(),
        changed_files: u32::try_from(manifest.files.len()).unwrap_or(u32::MAX),
        total_files: manifest.total_files,
        partial: manifest.partial,
        incomplete: incomplete.clone(),
        manifest_sha256: output.manifest_sha256.clone(),
    };
    // The session title is the repository and number. The pull request's own
    // title is shown as inert text and never used here.
    let title = format!(
        "{}#{}",
        display_text(&manifest.target_repository, 200),
        manifest.pull_request
    );

    // Record the review workspace and bind the skill under one lock, so the
    // host and the skill are checked at the moment the review exists.
    let mut store = ControlStore::open_existing_waiting(request.data_directory)
        .map_err(control_refusal)
        .and_then(|store| {
            store.ok_or(ReviewError::Refused(
                "settings_unavailable",
                "the settings store cannot be used",
            ))
        })
        .map_err(fail)?;
    let credentials = CredentialStore::open(request.data_directory).map_err(|_| {
        fail(ReviewError::Refused(
            "review_host_unavailable",
            "the host's token cannot be read; nothing was sent",
        ))
    })?;
    store
        .load_review_host(
            &credentials,
            plan.host_id,
            &plan.rest_origin,
            plan.fetched.as_deref(),
        )
        .map(drop)
        .map_err(host_use_refusal)
        .map_err(fail)?;
    let binding = store
        .review_skill_binding(request.skill)
        .map_err(|error| ReviewError::Refused(error.code(), "the review skill cannot be bound"))
        .map_err(fail)?;
    // The store may have been waited for: a cancel that came meanwhile stops
    // the start before anything is recorded.
    cancelled(cancel).map_err(fail)?;
    store
        .create_review_workspace(plan.id, plan.host_id)
        .map_err(control_refusal)
        .map_err(fail)?;
    // From here the review is recorded: a failure closes it.
    let recorded = |error: ReviewError| (E::from(error), true);
    let folder_path = store
        .review_folder_path(plan.id)
        .map_err(control_refusal)
        .map_err(recorded)?;
    drop(store);

    let session_failure = |_: SessionError| {
        ReviewError::Refused(
            "review_session_failed",
            "the review's session could not be created",
        )
    };
    let mut journal = match SessionJournal::create_with_review_skill_and_prepare::<CreateFailure<E>>(
        request.data_directory,
        &folder_path,
        &title,
        plan.id,
        binding,
        |session_id| prepare(session_id).map_err(CreateFailure::Prepare),
    ) {
        Ok(journal) => journal,
        Err(CreateFailure::Prepare(error)) => return Err((error, true)),
        Err(CreateFailure::Session(error)) => return Err(recorded(session_failure(error))),
    };
    let session_id = journal.snapshot().session_id;
    let recorded_started = journal
        .record_review_started(started)
        .and_then(|()| journal.record_review_context(&built.text, built.complete));
    if let Err(error) = recorded_started {
        // The journal exists but is not a usable review: it stays as a
        // closed session the operator can remove, and the review closes.
        let _ = journal.record_review_closed(ReviewCloseReason::Removed, true);
        return Err(recorded(session_failure(error)));
    }
    drop(journal);
    Ok(StartedReview {
        review_id: *plan.id.as_uuid(),
        session_id,
        partial: manifest.partial,
        incomplete,
    })
}

/// The ways session creation can fail: its own, or the caller's `prepare`.
enum CreateFailure<E> {
    Session(SessionError),
    Prepare(E),
}

impl<E> From<SessionError> for CreateFailure<E> {
    fn from(error: SessionError) -> Self {
        Self::Session(error)
    }
}

fn cancelled(cancel: &CancelToken) -> Result<(), ReviewError> {
    if cancel.is_cancelled() {
        Err(ReviewError::Cancelled)
    } else {
        Ok(())
    }
}

/// Map a settings failure to a fixed refusal.
pub(crate) fn control_refusal(error: ControlError) -> ReviewError {
    match error {
        ControlError::UnknownReviewHost => {
            ReviewError::Refused("review_host_unknown", "the review host is not recorded")
        }
        ControlError::ReviewRefused(text) => ReviewError::Refused("review_refused", text),
        ControlError::LimitReached => ReviewError::Refused(
            "review_limit_reached",
            "the settings journal has no room for another review",
        ),
        ControlError::ReviewClosed => ReviewError::Refused("review_closed", "the review is closed"),
        _ => ReviewError::Refused("settings_unavailable", "the settings store cannot be used"),
    }
}

/// Map a failed host load to a fixed refusal.
pub(crate) fn host_use_refusal(error: ReviewHostUseError) -> ReviewError {
    match error {
        ReviewHostUseError::Changed => ReviewError::Refused(
            "review_host_changed",
            "the review host was removed or changed; nothing was sent",
        ),
        // ADR-0148: the token is refreshed before a review starts, so this is
        // an ended sign-in or a refresh that failed.
        ReviewHostUseError::SignIn(error) => ReviewError::Refused(
            error.code(),
            "the account's GitHub sign-in has ended or its token has expired; log the account in again under Settings > System > Source control; nothing was sent",
        ),
        ReviewHostUseError::CredentialManager => ReviewError::Refused(
            "signin_required",
            "Git Credential Manager returned no token for the account; choose Log in again for it under Settings > System > Source control; nothing was sent",
        ),
        other => ReviewError::Refused(
            other.code(),
            "the host's token cannot be read; nothing was sent",
        ),
    }
}

/// Delete review folders no record names once they are a day old, the ledger
/// files of reviews no record names, the ledger files of a closed review whose
/// folder is gone, and the folder of a closed review once it is a day old and
/// is still the recorded one. The last is what a start that failed before it
/// had a session leaves when its deletion failed: no session offers a retry.
/// Best effort: a failure leaves the file for the next start.
fn sweep_orphans(data_directory: &Path) {
    let Ok(Some(store)) = ControlStore::open_existing_waiting(data_directory) else {
        return;
    };
    let Ok(root) = store.review_folder_root() else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(&root) else {
        return;
    };
    let now = SystemTime::now();
    for entry in entries.flatten().take(MAX_SWEPT_ENTRIES) {
        let name = entry.file_name();
        let Some(text) = name.to_str() else {
            continue;
        };
        let ledger = ledger_stem(text);
        let stem = ledger.unwrap_or(text);
        let Ok(id) = Uuid::parse_str(stem) else {
            continue;
        };
        // An open review uses its folder and ledger. A closed one is deleted
        // with its ledger files, and a failed removal can leave either.
        let review = store.review_workspace_for(id);
        let leftover = match review {
            None => true,
            Some(review) => {
                !review.is_active() && (ledger.is_none() || is_absent(&root.join(stem)))
            }
        };
        if !leftover {
            continue;
        }
        let Ok(metadata) = std::fs::symlink_metadata(entry.path()) else {
            continue;
        };
        let old = metadata
            .modified()
            .ok()
            .and_then(|modified| now.duration_since(modified).ok())
            .is_some_and(|age| age >= ORPHAN_AGE);
        if !old {
            continue;
        }
        if metadata.is_dir() && ledger.is_none() {
            if review.is_none() {
                delete_folder(&entry.path());
            } else if let Ok(workspace) = WorkspaceId::from_uuid(id)
                && let Ok(ReviewFolderState::Present(folder)) =
                    store.closed_review_folder(workspace)
            {
                // Only the folder the record names, as for a removal.
                delete_folder(&folder);
            }
        } else if metadata.is_file() && ledger.is_some() {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}
