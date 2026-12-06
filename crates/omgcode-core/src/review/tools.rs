//! The logic of the two tools a review session adds.
//!
//! - `review_draft_comment` plans a change to the review's drafts. It reads the
//!   stored diff of the file the draft names and checks that every line is one
//!   the diff shows. It records nothing itself and posts nothing: the caller
//!   records the plan, and posting is a later increment.
//! - `review_fetch_file` fetches one file whose path the head tree listing
//!   holds, into `fetched/`, within the review's call and byte budgets.
//!
//! A refusal is recoverable: the turn continues and the model sees a short
//! code and a fixed text. A refusal never repeats a host's or a model's text.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::adapter::{Commits, Fetched, HostHttp, Side};
use super::adapters::{adapter_for, pull_request_of};
use super::diff::index_unified_diff;
use super::error::ReviewError;
use super::fetch::classify_bytes;
use super::folder::{ReviewFolder, is_collision};
use super::github::Lookup;
use super::model::{
    MAX_FETCH_REQUESTS, MAX_ON_DEMAND_BYTES, MAX_ON_DEMAND_CALLS, Manifest, Outcome,
};
use super::path::{PathClaims, ReviewPath};
use crate::review_host::ReviewHostClient;
use crate::session::{
    DraftAuthor, DraftDeleted, DraftKind, DraftSet, DraftSide, MAX_DRAFT_BODY_BYTES, MAX_DRAFTS,
    ReviewState, draft_body_ok, normalize_draft_body, sha256_hex,
};
use crate::turn::CancelToken;

/// A recoverable refusal of a review tool call: a stable code and a fixed text.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ToolRefusal {
    /// The stable code the model and the journal see.
    pub code: &'static str,
    /// A fixed text that says what to change.
    pub text: &'static str,
}

const fn refuse(code: &'static str, text: &'static str) -> ToolRefusal {
    ToolRefusal { code, text }
}

/// What a draft call asks for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DraftOperation {
    /// Add a draft.
    Add,
    /// Replace the text and anchor of a draft.
    Replace,
    /// Delete a draft.
    Delete,
}

/// A `review_draft_comment` call, after its shape was checked.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DraftCall {
    /// What the call asks for.
    pub operation: DraftOperation,
    /// The draft to replace or delete.
    pub draft_id: Option<Uuid>,
    /// Summary or inline.
    pub kind: Option<DraftKind>,
    /// The changed file's review path.
    pub path: Option<String>,
    /// The side the lines are numbered in.
    pub side: Option<DraftSide>,
    /// The last line.
    pub line: Option<u32>,
    /// The first line of a range.
    pub start_line: Option<u32>,
    /// The comment text.
    pub body: Option<String>,
}

/// What one draft call changes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DraftPlan {
    /// Record this revision of a draft.
    Set(DraftSet),
    /// Record this deletion.
    Delete(DraftDeleted),
}

/// Read `review.json` and check it is the manifest the review started with.
///
/// # Errors
///
/// A refusal when the file is unreadable, is not a manifest, or does not match
/// the digest the `review.started` event recorded.
pub fn load_manifest(
    folder: &ReviewFolder,
    expected_sha256: &str,
) -> Result<Manifest, ToolRefusal> {
    let bytes = folder
        .read("review.json", super::model::MAX_MANIFEST_BYTES)
        .map_err(|_| refuse("review_unavailable", "the review's manifest cannot be read"))?;
    if sha256_hex(&bytes) != expected_sha256 {
        return Err(refuse(
            "review_unavailable",
            "the review's manifest is not the one the review started with",
        ));
    }
    Manifest::from_bytes(&bytes)
        .map_err(|_| refuse("review_unavailable", "the review's manifest is not valid"))
}

/// Plan one draft call against the review's current drafts.
///
/// `read_diff` returns the stored diff of a changed file by its path in the
/// folder (`pr/diff/0001.diff`).
///
/// # Errors
///
/// A [`ToolRefusal`] naming what to change.
pub fn plan_draft(
    call: &DraftCall,
    state: &ReviewState,
    manifest: &Manifest,
    read_diff: &dyn Fn(&str) -> Option<Vec<u8>>,
) -> Result<DraftPlan, ToolRefusal> {
    match call.operation {
        DraftOperation::Delete => {
            let existing = existing_draft(call, state)?;
            Ok(DraftPlan::Delete(DraftDeleted {
                draft_id: existing.draft_id,
                revision: existing.revision + 1,
                author: DraftAuthor::Model,
            }))
        }
        DraftOperation::Add | DraftOperation::Replace => {
            let kind = call
                .kind
                .ok_or_else(|| refuse("invalid_request", "kind is required"))?;
            let body = call
                .body
                .as_deref()
                .map(normalize_draft_body)
                .ok_or_else(|| refuse("invalid_request", "body is required"))?;
            if !draft_body_ok(&body) {
                return Err(refuse(
                    "invalid_request",
                    "body must be 1 byte to 8 KiB of text with no control character other than tab and line feed (a carriage return before a line feed counts as the line feed) and no bidirectional override or isolate",
                ));
            }
            debug_assert!(body.len() <= MAX_DRAFT_BODY_BYTES);
            let (draft_id, revision) = if call.operation == DraftOperation::Add {
                if state.drafts.len() >= MAX_DRAFTS {
                    return Err(refuse(
                        "too_many_drafts",
                        "the review already has 100 drafts; delete one first",
                    ));
                }
                if kind == DraftKind::Summary
                    && state
                        .drafts
                        .iter()
                        .any(|draft| draft.kind == DraftKind::Summary)
                {
                    return Err(refuse(
                        "summary_exists",
                        "the review already has a summary draft; replace it",
                    ));
                }
                (Uuid::new_v4(), 1)
            } else {
                let existing = existing_draft(call, state)?;
                if existing.kind != kind {
                    return Err(refuse(
                        "invalid_request",
                        "a draft keeps its kind; delete it and add another",
                    ));
                }
                (existing.draft_id, existing.revision + 1)
            };
            let (path, side, line, start_line) = match kind {
                DraftKind::Summary => {
                    if call.path.is_some()
                        || call.side.is_some()
                        || call.line.is_some()
                        || call.start_line.is_some()
                    {
                        return Err(refuse(
                            "invalid_request",
                            "a summary draft takes no path, side, or line",
                        ));
                    }
                    (None, None, None, None)
                }
                DraftKind::Inline => anchor(call, manifest, read_diff)?,
            };
            Ok(DraftPlan::Set(DraftSet {
                draft_id,
                revision,
                author: DraftAuthor::Model,
                kind,
                path,
                side,
                line,
                start_line,
                body,
            }))
        }
    }
}

fn existing_draft<'a>(
    call: &DraftCall,
    state: &'a ReviewState,
) -> Result<&'a DraftSet, ToolRefusal> {
    let id = call
        .draft_id
        .ok_or_else(|| refuse("invalid_request", "draft_id is required"))?;
    let draft = state
        .drafts
        .iter()
        .find(|draft| draft.draft_id == id)
        .ok_or_else(|| refuse("draft_not_found", "no draft has this draft_id"))?;
    if draft.author == DraftAuthor::Operator {
        return Err(refuse(
            "draft_operator_owned",
            "the operator edited this draft; the model cannot change or delete it",
        ));
    }
    Ok(draft)
}

type Anchor = (Option<String>, Option<DraftSide>, Option<u32>, Option<u32>);

/// Check an inline draft's file and lines against the file's stored diff.
fn anchor(
    call: &DraftCall,
    manifest: &Manifest,
    read_diff: &dyn Fn(&str) -> Option<Vec<u8>>,
) -> Result<Anchor, ToolRefusal> {
    let (Some(path), Some(side), Some(line)) = (call.path.as_deref(), call.side, call.line) else {
        return Err(refuse(
            "invalid_request",
            "an inline draft needs path, side, and line",
        ));
    };
    if line == 0
        || call
            .start_line
            .is_some_and(|start| start == 0 || start > line)
    {
        return Err(refuse(
            "invalid_request",
            "lines start at 1, and start_line must not pass line",
        ));
    }
    let not_shown = refuse(
        "line_not_in_diff",
        "the file has no stored diff showing that line; use a changed file's review path and a line its diff shows",
    );
    let file = manifest
        .file_by_review_path(path)
        .filter(|file| {
            file.diff
                .as_ref()
                .is_some_and(|diff| diff.outcome.is_stored())
        })
        .ok_or_else(|| not_shown.clone())?;
    let bytes = read_diff(&file.diff_file()).ok_or_else(|| not_shown.clone())?;
    let text = String::from_utf8(bytes).map_err(|_| not_shown.clone())?;
    let index = index_unified_diff(&text).map_err(|_| not_shown.clone())?;
    let hunk_of = |number: u32| -> Option<usize> {
        match side {
            DraftSide::Head => index.head_line(u64::from(number)).map(|shown| shown.hunk()),
            DraftSide::Base => index.base_line(u64::from(number)),
        }
    };
    let end_hunk = hunk_of(line).ok_or_else(|| not_shown.clone())?;
    if let Some(start) = call.start_line
        && hunk_of(start) != Some(end_hunk)
    {
        return Err(refuse(
            "line_not_in_diff",
            "start_line and line must both be shown by the same hunk of the diff",
        ));
    }
    Ok((
        Some(path.to_owned()),
        Some(side),
        Some(line),
        call.start_line,
    ))
}

// ---------------------------------------------------------------------------
// On-demand fetches
// ---------------------------------------------------------------------------

/// What the review has fetched on demand, kept beside its folder.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Ledger {
    /// Calls that reached the host, failed ones too.
    pub calls: u32,
    /// Bytes stored under `fetched/`.
    pub bytes: u64,
    /// The paths stored under `fetched/`.
    pub paths: Vec<String>,
}

/// The ledger file of review `id` in `root` (`<data root>/reviews-v1`).
pub fn ledger_path(root: &Path, id: Uuid) -> PathBuf {
    root.join(format!("{id}.ledger"))
}

/// The file a ledger is written to before it replaces the ledger.
fn ledger_temporary_path(ledger: &Path) -> PathBuf {
    ledger.with_extension("ledger.tmp")
}

/// The file whose lock serialises the calls that change one ledger.
fn ledger_lock_path(ledger: &Path) -> PathBuf {
    ledger.with_extension("ledger.lock")
}

/// The review that a file in the review folder root belongs to, when the file is
/// a ledger, its temporary file, or its lock: the name without that ending.
pub fn ledger_stem(name: &str) -> Option<&str> {
    [".ledger", ".ledger.tmp", ".ledger.lock"]
        .iter()
        .find_map(|ending| name.strip_suffix(ending))
}

/// Remove review `id`'s ledger and the two files beside it. `true` when none of
/// them is left, which a missing file is. The ledger names every path the
/// review fetched, so a review is not deleted while one remains. Every file is
/// tried, so a file that stays does not keep the others.
pub fn remove_ledger_files(root: &Path, id: Uuid) -> bool {
    let ledger = ledger_path(root, id);
    let mut none_left = true;
    for path in [
        ledger_temporary_path(&ledger),
        ledger_lock_path(&ledger),
        ledger,
    ] {
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => none_left = false,
        }
    }
    none_left
}

impl Ledger {
    /// Read a ledger. A missing file is an empty ledger; a damaged one is an
    /// error, so a review cannot fetch past its budget by damaging it.
    ///
    /// # Errors
    ///
    /// [`ReviewError::Folder`] for a file that cannot be read.
    pub fn load(path: &Path) -> Result<Self, ReviewError> {
        match std::fs::read(path) {
            Ok(bytes) if bytes.len() <= 256 * 1024 => serde_json::from_slice(&bytes)
                .map_err(|_| ReviewError::Folder("the fetch ledger is damaged")),
            Ok(_) => Err(ReviewError::Folder("the fetch ledger is damaged")),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(_) => Err(ReviewError::Folder("the fetch ledger cannot be read")),
        }
    }

    /// Write the ledger, replacing the old file.
    ///
    /// # Errors
    ///
    /// [`ReviewError::Folder`] for a file that cannot be written.
    pub fn save(&self, path: &Path) -> Result<(), ReviewError> {
        let bytes = serde_json::to_vec(self)
            .map_err(|_| ReviewError::Folder("the fetch ledger cannot be written"))?;
        let temporary = ledger_temporary_path(path);
        std::fs::write(&temporary, bytes)
            .and_then(|()| std::fs::rename(&temporary, path))
            .map_err(|_| {
                // A half-written temporary file is not left behind.
                let _ = std::fs::remove_file(&temporary);
                ReviewError::Folder("the fetch ledger cannot be written")
            })
    }

    /// Take the exclusive lock of the ledger at `path` for one call. The lock
    /// ends when the returned file is dropped, or when the process ends.
    ///
    /// # Errors
    ///
    /// A [`ToolRefusal`]: `review_busy` while another call of this review holds
    /// the lock, `review_unavailable` when the lock cannot be taken.
    pub(super) fn lock(path: &Path) -> Result<std::fs::File, ToolRefusal> {
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(ledger_lock_path(path))
            .map_err(|_| refuse("review_unavailable", "the fetch ledger cannot be used"))?;
        match file.try_lock() {
            Ok(()) => Ok(file),
            Err(std::fs::TryLockError::WouldBlock) => Err(refuse(
                "review_busy",
                "another fetch of this review is running",
            )),
            Err(std::fs::TryLockError::Error(_)) => Err(refuse(
                "review_unavailable",
                "the fetch ledger cannot be used",
            )),
        }
    }
}

/// What a `review_fetch_file` call needs.
pub struct OnDemand<'a> {
    /// The review's folder.
    pub folder: &'a mut ReviewFolder,
    /// The verified manifest.
    pub manifest: &'a Manifest,
    /// The client of the host the review is bound to.
    pub client: &'a ReviewHostClient,
    /// The ledger file.
    pub ledger_path: &'a Path,
    /// The turn's cancel token.
    pub cancel: &'a CancelToken,
}

/// Where a fetched file is, relative to the review folder.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Fetch {
    /// `fetched/<path>`.
    pub relative: String,
    /// Whether the file was already there and no request was sent.
    pub already: bool,
}

/// Fetch one file of the head tree.
///
/// # Errors
///
/// A [`ToolRefusal`] with the contract's code: `path_not_in_tree`,
/// `review_fetch_limit`, the file's outcome (`too_large`, `binary`, `link`,
/// `submodule`), or `review_fetch_failed` with the host's code in the text of
/// the journal's refusal.
pub fn fetch_on_demand(context: OnDemand<'_>, path: &str) -> Result<Fetch, ToolRefusal> {
    let not_listed = refuse(
        "path_not_in_tree",
        "the path is not a file line of pr/tree.txt",
    );
    let review_path = ReviewPath::parse(path).map_err(|_| not_listed.clone())?;
    // The fetch at the start refuses such a path, and the ledger keeps every
    // path it fetched in one bounded file: a long path is not stored here
    // either.
    if path.len() > super::model::MAX_RECORDED_PATH_BYTES {
        return Err(refuse(
            "unportable_path",
            "the path is longer than 256 bytes and is not fetched",
        ));
    }
    let tree = context
        .folder
        .read("pr/tree.txt", 1024 * 1024)
        .map_err(|_| refuse("review_unavailable", "pr/tree.txt cannot be read"))?;
    let listed = tree
        .split(|byte| *byte == b'\n')
        .any(|line| line == path.as_bytes());
    if !listed {
        return Err(not_listed);
    }
    let unavailable = |_| refuse("review_unavailable", "the fetch ledger cannot be used");
    // One call at a time changes a review's ledger, so the two budgets cannot be
    // overrun by calls that each read the ledger before the other saved it.
    let _lock = Ledger::lock(context.ledger_path)?;
    let mut ledger = Ledger::load(context.ledger_path).map_err(unavailable)?;
    let relative = format!("fetched/{}", review_path.as_str());
    if ledger.paths.iter().any(|stored| stored == path) {
        return Ok(Fetch {
            relative,
            already: true,
        });
    }
    if ledger.calls >= MAX_ON_DEMAND_CALLS || ledger.bytes >= MAX_ON_DEMAND_BYTES {
        return Err(refuse(
            "review_fetch_limit",
            "this review has used its on-demand fetches",
        ));
    }
    let mut claims = PathClaims::new();
    for stored in &ledger.paths {
        if let Ok(stored) = ReviewPath::parse(stored) {
            let _ = claims.claim(&stored);
        }
    }
    if !claims.claim(&review_path) {
        return Err(refuse(
            "unportable_path",
            "the path collides, ignoring case, with a file already fetched",
        ));
    }
    // The call counts before the request, so a host that fails every call
    // still ends at the limit.
    ledger.calls += 1;
    ledger.save(context.ledger_path).map_err(unavailable)?;

    let kind = context.manifest.host.kind;
    let pull_request = pull_request_of(
        kind,
        &context.manifest.target_repository,
        context.manifest.pull_request,
    )
    .map_err(refuse_for)?;
    let http = HostHttp::new(context.client, context.cancel, MAX_FETCH_REQUESTS.min(12));
    let mut adapter =
        adapter_for(kind, http, &pull_request, Lookup::Contents).map_err(refuse_for)?;
    let commits = Commits {
        target_repository: context.manifest.target_repository.clone(),
        source_repository: context.manifest.source_repository.clone(),
        base_commit: context.manifest.base_commit.clone(),
        head_commit: context.manifest.head_commit.clone(),
    };
    let fetched = adapter
        .fetch_version(&commits, Side::Head, path)
        .map_err(refuse_for)?;
    let bytes = match fetched {
        Fetched::Bytes(bytes) => bytes,
        Fetched::TooLarge => return Err(outcome_refusal(Outcome::TooLarge)),
        Fetched::Link(_) => return Err(outcome_refusal(Outcome::Link)),
        Fetched::Submodule(_) => return Err(outcome_refusal(Outcome::Submodule)),
    };
    classify_bytes(&bytes).map_err(outcome_refusal)?;
    if context.cancel.is_cancelled() {
        return Err(refuse("review_cancelled", "the turn was cancelled"));
    }
    if ledger.bytes.saturating_add(bytes.len() as u64) > MAX_ON_DEMAND_BYTES {
        return Err(refuse(
            "review_fetch_limit",
            "this review has used its on-demand fetches",
        ));
    }
    match context.folder.write(&relative, &bytes) {
        Ok(()) => {}
        // An earlier call stored this file and failed to save the ledger. The
        // same bytes are the same fetch: count it now instead of refusing for
        // good. Different bytes are not.
        Err(error)
            if is_collision(&error)
                && context
                    .folder
                    .read(&relative, bytes.len().saturating_add(1))
                    .is_ok_and(|stored| stored == bytes) => {}
        Err(_) => return Err(refuse("review_unavailable", "the file cannot be stored")),
    }
    ledger.bytes += bytes.len() as u64;
    ledger.paths.push(path.to_owned());
    ledger.save(context.ledger_path).map_err(unavailable)?;
    Ok(Fetch {
        relative,
        already: false,
    })
}

fn outcome_refusal(outcome: Outcome) -> ToolRefusal {
    match outcome {
        Outcome::TooLarge => refuse("too_large", "the file is over 1 MiB and is not fetched"),
        Outcome::Binary => refuse("binary", "the file is not text and is not fetched"),
        Outcome::Link => refuse("link", "the entry is a symbolic link and is not fetched"),
        Outcome::Submodule => refuse("submodule", "the entry is a submodule and is not fetched"),
        Outcome::Lfs => refuse("lfs", "the file is a Git LFS object and is not fetched"),
        Outcome::UnportablePath => refuse("unportable_path", "the path cannot be stored safely"),
        Outcome::BudgetExhausted => refuse("budget_exhausted", "the request budget ran out"),
        Outcome::Stored | Outcome::FetchFailed => {
            refuse("review_fetch_failed", "the host did not return the file")
        }
    }
}

/// A fixed refusal for a failed fetch. It carries the failure's stable code
/// and never the host's text.
fn refuse_for(error: ReviewError) -> ToolRefusal {
    match error {
        ReviewError::Cancelled => refuse("review_cancelled", "the turn was cancelled"),
        ReviewError::RateLimited => refuse(
            "review_host_rate_limited",
            "the host's rate limit was reached; try again later",
        ),
        ReviewError::Refused(code, text) => refuse(code, text),
        // The model is told what an access status means, so it can tell the
        // operator that the token, not the file, is the problem.
        ReviewError::Status(401) => refuse(
            "review_host_unauthorized",
            "the host refused the review host's token (status 401); the operator must set a new token for the host",
        ),
        ReviewError::Status(403) => refuse(
            "review_host_forbidden",
            "the host refused access to the file (status 403); the token may lack a scope the review needs",
        ),
        ReviewError::Status(404) => refuse(
            "review_host_not_found",
            "the host answered 404: the file is not at that commit, or the token cannot see the repository",
        ),
        other => refuse(other.code(), "the host did not return the file"),
    }
}
