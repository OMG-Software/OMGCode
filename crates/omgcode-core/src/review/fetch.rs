//! The fetch: everything core reads from a host before a review's first turn.
//!
//! The order is the contract's: the pull request, the changed files, the head
//! tree, each changed file's versions and diff, and the manifest last. The
//! fetch is sequential, so a host's rate limit is honoured by one waiting
//! sender and a large pull request takes minutes; the dialog shows progress
//! and can cancel.
//!
//! A host's text is untrusted at every step. A path is stored only after
//! [`ReviewPath::parse`] accepts it and no earlier path of the same version
//! collides with it, and bytes are stored only when they are text.

use std::sync::atomic::{AtomicU8, AtomicU32, Ordering};

use uuid::Uuid;

use super::adapter::{Commits, Fetched, PullRequestInfo, RawFile, ReviewAdapter, Side};
use super::bitbucket_cloud::LFS_CODE;
use super::budget::RecordBudget;
use super::diff::{DiffRefusal, render_unified_diff};
use super::error::ReviewError;
use super::folder::{ReviewFolder, is_collision};
use super::model::{
    ChangedFile, DiffRecord, MANIFEST_FORMAT, MAX_CHANGED_FILES, MAX_DESCRIPTION_BYTES,
    MAX_FETCH_REQUESTS, MAX_NAME_BYTES, MAX_TITLE_BYTES, MAX_TREE_ENTRIES, MAX_VERSION_BYTES,
    Manifest, Outcome, ReportedPaths, TreeRecord, VersionRecord, display_text, recordable_path,
};
use super::path::{PathClaims, ReviewPath};
use crate::session::ReviewHostRef;
use crate::turn::CancelToken;

/// The bytes of a file that are checked for a NUL.
const BINARY_PREFIX: usize = 8 * 1024;
/// The largest file the broker creates.
const MAX_FILE_BYTES: usize = 1024 * 1024;
/// After this many versions in a row fail, the host is treated as gone.
const MAX_CONSECUTIVE_FAILURES: u32 = 10;
/// The code of a request that the client refused before it sent anything. It
/// says nothing about the host, so it neither counts toward the abort nor
/// ends a run of failures.
const LOCAL_REFUSAL_CODE: &str = "review_host_request_refused";

/// Where a fetch is, for the dialog.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Phase {
    /// Not started.
    Starting,
    /// Reading the pull request.
    PullRequest,
    /// Reading the changed file list.
    Files,
    /// Reading the head tree.
    Tree,
    /// Reading versions and writing diffs.
    Versions,
    /// Writing the manifest.
    Manifest,
    /// Finished.
    Done,
}

impl Phase {
    const fn from_u8(value: u8) -> Self {
        match value {
            1 => Self::PullRequest,
            2 => Self::Files,
            3 => Self::Tree,
            4 => Self::Versions,
            5 => Self::Manifest,
            6 => Self::Done,
            _ => Self::Starting,
        }
    }

    /// The stable text the interface shows.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::PullRequest => "pull_request",
            Self::Files => "changed_files",
            Self::Tree => "head_tree",
            Self::Versions => "file_versions",
            Self::Manifest => "manifest",
            Self::Done => "done",
        }
    }
}

/// Progress of one fetch, written by the fetch and read by whoever polls it.
#[derive(Debug, Default)]
pub struct FetchProgress {
    phase: AtomicU8,
    done: AtomicU32,
    total: AtomicU32,
}

impl FetchProgress {
    fn set_phase(&self, phase: Phase) {
        self.phase.store(phase as u8, Ordering::SeqCst);
        self.done.store(0, Ordering::SeqCst);
    }

    /// The phase, files done, and files in total.
    pub fn snapshot(&self) -> (Phase, u32, u32) {
        (
            Phase::from_u8(self.phase.load(Ordering::SeqCst)),
            self.done.load(Ordering::SeqCst),
            self.total.load(Ordering::SeqCst),
        )
    }
}

/// What a finished fetch gives the caller to record.
#[derive(Debug)]
pub struct FetchOutput {
    /// The manifest, as written.
    pub manifest: Manifest,
    /// The manifest's SHA-256, as the journal records it.
    pub manifest_sha256: String,
    /// The pull request's description, as stored (bounded).
    pub description: String,
}

/// Fetch one review into `folder`.
///
/// # Errors
///
/// A [`ReviewError`] when the pull request cannot be read, the fetch is
/// cancelled, the host stops answering, or the folder cannot be written.
/// A version that fails alone is recorded in the manifest instead.
pub fn fetch_review(
    adapter: &mut dyn ReviewAdapter,
    folder: &mut ReviewFolder,
    host: ReviewHostRef,
    review_id: Uuid,
    pull_request: u64,
    progress: &FetchProgress,
    cancel: &CancelToken,
) -> Result<FetchOutput, ReviewError> {
    progress.set_phase(Phase::PullRequest);
    let info = adapter.pull_request()?;
    check(cancel)?;
    check_info(&info)?;
    let description = bounded_description(&info);
    folder.write("pr/description.md", description.as_bytes())?;

    progress.set_phase(Phase::Files);
    let listed = adapter.changed_files(&info, MAX_CHANGED_FILES)?;
    check(cancel)?;
    let total_files = info.total_files;
    let partial = listed.more
        || total_files
            .is_some_and(|total| usize::try_from(total).is_ok_and(|n| n > listed.files.len()));
    progress.total.store(
        u32::try_from(listed.files.len()).unwrap_or(u32::MAX),
        Ordering::SeqCst,
    );

    progress.set_phase(Phase::Tree);
    let commits = Commits::from(&info);
    let tree = write_tree(adapter, folder, &commits)?;
    check(cancel)?;

    progress.set_phase(Phase::Versions);
    let mut base_claims = PathClaims::new();
    let mut head_claims = PathClaims::new();
    let mut files = Vec::with_capacity(listed.files.len());
    let mut failures = 0_u32;
    let mut budget = RecordBudget::default();
    // Whether the list ended early because the records could not take another file.
    let mut cut_short = false;
    for (index, raw) in listed.files.into_iter().enumerate() {
        check(cancel)?;
        let number = u32::try_from(index + 1).map_err(|_| ReviewError::Malformed)?;
        // `review.json` and `pr/files.txt` have 1 MiB each. A file whose record
        // would not fit is not downloaded, and the review is partial.
        if !budget.admits(number, &raw) {
            cut_short = true;
            break;
        }
        let mut file = fetch_file(
            adapter,
            folder,
            &commits,
            number,
            raw,
            (&mut base_claims, &mut head_claims),
            cancel,
        )?;
        for record in [&file.base, &file.head].into_iter().flatten() {
            if record.outcome == Outcome::FetchFailed {
                if record.code.as_deref() == Some(LOCAL_REFUSAL_CODE) {
                    continue;
                }
                failures += 1;
                // The code stays `review_host_failing`; the text keeps the cause,
                // so a refused token is not reported as a failing host.
                let stop = match record.code.as_deref() {
                    Some("review_host_unauthorized") => Some(
                        "the review host refused the token while the files were fetched (status 401); set a new token for the account, or log it in again, in Settings > System > Source control",
                    ),
                    Some("review_host_rate_limited") => Some(
                        "the review host's rate limit stopped the file fetch; start the review again later",
                    ),
                    _ if failures >= MAX_CONSECUTIVE_FAILURES => Some(
                        "ten file requests in a row failed; the host keeps refusing or failing requests",
                    ),
                    _ => None,
                };
                if let Some(text) = stop {
                    return Err(ReviewError::Refused("review_host_failing", text));
                }
            } else {
                failures = 0;
            }
        }
        budget.take(&mut file);
        files.push(file);
        progress.done.store(number, Ordering::SeqCst);
    }
    let partial = partial || cut_short;

    progress.set_phase(Phase::Manifest);
    folder.write("pr/files.txt", files_text(&files).as_bytes())?;
    let manifest = Manifest {
        format: MANIFEST_FORMAT,
        review_id,
        host,
        target_repository: info.target_repository.clone(),
        source_repository: info.source_repository.clone(),
        pull_request,
        title: display_text(&info.title, MAX_TITLE_BYTES),
        author: display_text(&info.author, MAX_NAME_BYTES),
        state: display_text(&info.state, MAX_NAME_BYTES),
        base_commit: info.base_commit.clone(),
        head_commit: info.head_commit.clone(),
        total_files,
        partial,
        tree,
        diff_refs: info.diff_refs.clone(),
        files,
    };
    let bytes = manifest.to_bytes().map_err(ReviewError::Folder)?;
    check(cancel)?;
    folder.write("review.json", &bytes)?;
    progress.set_phase(Phase::Done);
    progress
        .done
        .store(progress.total.load(Ordering::SeqCst), Ordering::SeqCst);
    Ok(FetchOutput {
        manifest_sha256: crate::session::sha256_hex(&bytes),
        manifest,
        description,
    })
}

fn check(cancel: &CancelToken) -> Result<(), ReviewError> {
    if cancel.is_cancelled() {
        Err(ReviewError::Cancelled)
    } else {
        Ok(())
    }
}

/// The longest repository name a review records: the journal's text limit.
const MAX_REPOSITORY_BYTES: usize = 1_024;

/// Whether `text` could name a repository on some host: a path with at least
/// one `/`, no control character, no outer space. Each adapter checks the
/// stricter form of its own host, so this is the bound every host shares; an
/// Azure DevOps project or a GitLab group may hold spaces or more than two
/// parts.
pub(crate) fn plausible_repository(text: &str) -> bool {
    (1..=MAX_REPOSITORY_BYTES).contains(&text.len())
        && text.contains('/')
        && text.trim() == text
        && !text.chars().any(char::is_control)
}

fn check_info(info: &PullRequestInfo) -> Result<(), ReviewError> {
    use super::adapter::valid_commit;
    if valid_commit(&info.base_commit)
        && valid_commit(&info.head_commit)
        && plausible_repository(&info.target_repository)
        && plausible_repository(&info.source_repository)
    {
        Ok(())
    } else {
        Err(ReviewError::Malformed)
    }
}

/// `pr/description.md`: the title, then the description, cut to the limit on
/// a character boundary.
fn bounded_description(info: &PullRequestInfo) -> String {
    let mut text = format!(
        "# {}\n\n{}\n",
        info.title.replace(['\r', '\n'], " "),
        info.description
    );
    if text.len() > MAX_DESCRIPTION_BYTES {
        let mut end = MAX_DESCRIPTION_BYTES;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
    text
}

/// Write `pr/tree.txt`: the head tree's portable file paths, one per line, up
/// to the broker's 1 MiB file limit.
fn write_tree(
    adapter: &mut dyn ReviewAdapter,
    folder: &mut ReviewFolder,
    commits: &Commits,
) -> Result<TreeRecord, ReviewError> {
    let listing = adapter.head_tree(commits, MAX_TREE_ENTRIES)?;
    let mut text = String::new();
    let mut listed = 0_u32;
    for path in &listing.paths {
        // A path the broker or the line format cannot hold is never listed, so
        // it can neither forge a line nor be fetched on demand.
        if ReviewPath::parse(path).is_err() {
            continue;
        }
        if text.len() + path.len() + 1 > MAX_FILE_BYTES {
            break;
        }
        text.push_str(path);
        text.push('\n');
        listed += 1;
    }
    folder.write("pr/tree.txt", text.as_bytes())?;
    let entries = u32::try_from(listing.paths.len()).unwrap_or(u32::MAX);
    Ok(TreeRecord {
        entries,
        listed,
        complete: listing.complete && listed == entries,
    })
}

/// The text of `pr/files.txt`: one tab-separated line per changed file.
pub(super) fn files_text(files: &[ChangedFile]) -> String {
    files.iter().map(files_line).collect()
}

/// The line of `pr/files.txt` for one changed file, ended by a line feed.
pub(super) fn files_line(file: &ChangedFile) -> String {
    let path = |value: &Option<String>| {
        value
            .as_deref()
            .map_or_else(|| "-".to_owned(), |value| display_text(value, 300))
    };
    let version = |record: &Option<VersionRecord>| match record {
        None => "-".to_owned(),
        Some(record) => match (&record.code, &record.note) {
            (Some(code), _) => format!("{}:{code}", record.outcome.as_str()),
            (None, Some(note)) => format!("{}:{note}", record.outcome.as_str()),
            (None, None) => record.outcome.as_str().to_owned(),
        },
    };
    let diff = file
        .diff
        .as_ref()
        .map_or_else(|| "-".to_owned(), |diff| diff.outcome.as_str().to_owned());
    format!(
        "{:04}\t{}\t{}\t{}\tbase={}\thead={}\tdiff={}\n",
        file.number,
        file.status.as_str(),
        path(&file.old_path),
        path(&file.new_path),
        version(&file.base),
        version(&file.head),
        diff,
    )
}

/// Read both versions of one file, store them, and store its diff.
fn fetch_file(
    adapter: &mut dyn ReviewAdapter,
    folder: &mut ReviewFolder,
    commits: &Commits,
    number: u32,
    raw: RawFile,
    claims: (&mut PathClaims, &mut PathClaims),
    cancel: &CancelToken,
) -> Result<ChangedFile, ReviewError> {
    let RawFile {
        status,
        old_path,
        new_path,
        reported,
    } = raw;
    let (base_claims, head_claims) = claims;
    let mut base_bytes = None;
    let mut head_bytes = None;
    let base = old_path
        .as_deref()
        .filter(|_| status.has_base())
        .map(|path| {
            fetch_version(
                adapter,
                folder,
                commits,
                Side::Base,
                path,
                base_claims,
                &mut base_bytes,
                cancel,
            )
        })
        .transpose()?;
    let head = new_path
        .as_deref()
        .filter(|_| status.has_head())
        .map(|path| {
            fetch_version(
                adapter,
                folder,
                commits,
                Side::Head,
                path,
                head_claims,
                &mut head_bytes,
                cancel,
            )
        })
        .transpose()?;
    let needed_stored = |present: bool, record: &Option<VersionRecord>| {
        !present
            || record
                .as_ref()
                .is_some_and(|record| record.outcome.is_stored())
    };
    let diff = (needed_stored(status.has_base(), &base) && needed_stored(status.has_head(), &head))
        .then(|| {
            store_diff(
                folder,
                number,
                (
                    old_path.as_deref().filter(|_| status.has_base()),
                    new_path.as_deref().filter(|_| status.has_head()),
                ),
                (base_bytes.as_deref(), head_bytes.as_deref()),
            )
        })
        .transpose()?;
    Ok(ChangedFile {
        number,
        status,
        old_path: old_path.and_then(|path| recordable_path(&path)),
        new_path: new_path.and_then(|path| recordable_path(&path)),
        reported: reported.and_then(|paths| {
            // A refused path is left out, as for `old_path` and `new_path`.
            let reported = ReportedPaths {
                old_path: paths.old_path.and_then(|path| recordable_path(&path)),
                new_path: paths.new_path.and_then(|path| recordable_path(&path)),
            };
            (reported != ReportedPaths::default()).then_some(reported)
        }),
        base,
        head,
        diff,
    })
}

/// Read and store one version. A failure of this version alone is its outcome.
#[allow(clippy::too_many_arguments)]
fn fetch_version(
    adapter: &mut dyn ReviewAdapter,
    folder: &mut ReviewFolder,
    commits: &Commits,
    side: Side,
    path: &str,
    claims: &mut PathClaims,
    kept: &mut Option<Vec<u8>>,
    cancel: &CancelToken,
) -> Result<VersionRecord, ReviewError> {
    let Ok(review_path) = ReviewPath::parse(path) else {
        return Ok(VersionRecord::without(Outcome::UnportablePath));
    };
    if path.len() > super::model::MAX_RECORDED_PATH_BYTES || !claims.claim(&review_path) {
        return Ok(VersionRecord::without(Outcome::UnportablePath));
    }
    if adapter.requests_sent() >= MAX_FETCH_REQUESTS {
        return Ok(VersionRecord::without(Outcome::BudgetExhausted));
    }
    let fetched = match adapter.fetch_version(commits, side, path) {
        Ok(fetched) => fetched,
        Err(ReviewError::Cancelled) => return Err(ReviewError::Cancelled),
        Err(ReviewError::RequestBudget) => {
            return Ok(VersionRecord::without(Outcome::BudgetExhausted));
        }
        // A Git LFS file is one the host answered correctly and the review does
        // not read: it is the outcome the contract names, not a failure.
        Err(ReviewError::Refused(code, _)) if code == LFS_CODE => {
            return Ok(VersionRecord::without(Outcome::Lfs));
        }
        Err(error) => return Ok(VersionRecord::failed(error.code())),
    };
    check(cancel)?;
    match fetched {
        Fetched::TooLarge => Ok(VersionRecord::without(Outcome::TooLarge)),
        Fetched::Link(target) => Ok(VersionRecord::with_note(Outcome::Link, &target)),
        Fetched::Submodule(commit) => Ok(VersionRecord::with_note(Outcome::Submodule, &commit)),
        Fetched::Bytes(bytes) => match classify_bytes(&bytes) {
            Err(outcome) => Ok(VersionRecord::without(outcome)),
            Ok(()) => {
                let length = bytes.len() as u64;
                if !folder.pr_has_room(length) {
                    return Ok(VersionRecord::without(Outcome::BudgetExhausted));
                }
                let tree = match side {
                    Side::Base => "base",
                    Side::Head => "head",
                };
                match folder.write(&format!("pr/{tree}/{}", review_path.as_str()), &bytes) {
                    Ok(()) => {}
                    // The volume treats this path as one already stored although
                    // the case fold did not: the version is unportable, and the
                    // review goes on.
                    Err(error) if is_collision(&error) => {
                        return Ok(VersionRecord::without(Outcome::UnportablePath));
                    }
                    Err(error) => return Err(error),
                }
                *kept = Some(bytes);
                Ok(VersionRecord::stored(length))
            }
        },
    }
}

/// Whether `bytes` may be stored: at most 1 MiB, no NUL in the first 8 KiB,
/// and valid UTF-8 (the diff and the model's read tool need text).
///
/// # Errors
///
/// The outcome that leaves the version unstored.
pub fn classify_bytes(bytes: &[u8]) -> Result<(), Outcome> {
    if bytes.len() as u64 > MAX_VERSION_BYTES {
        return Err(Outcome::TooLarge);
    }
    if bytes[..bytes.len().min(BINARY_PREFIX)].contains(&0) || std::str::from_utf8(bytes).is_err() {
        return Err(Outcome::Binary);
    }
    Ok(())
}

/// Render and store the diff of one file whose needed versions are stored.
fn store_diff(
    folder: &mut ReviewFolder,
    number: u32,
    paths: (Option<&str>, Option<&str>),
    bytes: (Option<&[u8]>, Option<&[u8]>),
) -> Result<DiffRecord, ReviewError> {
    let failed = |outcome| DiffRecord {
        outcome,
        added: 0,
        removed: 0,
    };
    let rendered = match render_unified_diff(paths.0, paths.1, bytes.0, bytes.1) {
        Ok(rendered) => rendered,
        Err(DiffRefusal::TooLarge) => return Ok(failed(Outcome::TooLarge)),
        Err(DiffRefusal::NotUtf8) => return Ok(failed(Outcome::Binary)),
        Err(DiffRefusal::Malformed) => return Ok(failed(Outcome::FetchFailed)),
    };
    if rendered.text.len() > MAX_FILE_BYTES {
        return Ok(failed(Outcome::TooLarge));
    }
    if !folder.pr_has_room(rendered.text.len() as u64) {
        return Ok(failed(Outcome::BudgetExhausted));
    }
    folder.write(
        &format!("pr/diff/{number:04}.diff"),
        rendered.text.as_bytes(),
    )?;
    Ok(DiffRecord {
        outcome: Outcome::Stored,
        added: rendered.added,
        removed: rendered.removed,
    })
}
