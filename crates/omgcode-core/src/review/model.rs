//! The data of one fetched review: the changed files with the outcome of each
//! version, and the manifest (`review.json`) that records them.
//!
//! Every text here came from a host and is untrusted. The manifest keeps
//! bounded fields only, so that it always fits the file broker's 1 MiB limit,
//! and nothing in it is trusted by a later check unless its digest matches the
//! one the `review.started` event recorded.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::path::is_display_escaped;
use crate::session::ReviewHostRef;

/// The most changed files a review keeps.
pub const MAX_CHANGED_FILES: usize = 1_000;
/// The most bytes of one stored file version.
pub const MAX_VERSION_BYTES: u64 = 1024 * 1024;
/// The most bytes `pr/` holds in total.
pub const MAX_PR_BYTES: u64 = 128 * 1024 * 1024;
/// The bytes of [`MAX_PR_BYTES`] that the versions and diffs leave free for
/// `pr/files.txt`, which is written after them and holds at most 1 MiB.
pub const PR_METADATA_RESERVE: u64 = 1024 * 1024;
/// The most head tree entries one fetch reads.
pub const MAX_TREE_ENTRIES: usize = 100_000;
/// The most requests one fetch sends.
pub const MAX_FETCH_REQUESTS: u32 = 6_000;
/// The most `review_fetch_file` calls one review allows.
pub const MAX_ON_DEMAND_CALLS: u32 = 500;
/// The most bytes `fetched/` holds.
pub const MAX_ON_DEMAND_BYTES: u64 = 64 * 1024 * 1024;
/// The longest path the manifest records. A longer one is stored nowhere, and
/// its file's outcome is `unportable_path`.
pub const MAX_RECORDED_PATH_BYTES: usize = 256;
/// The longest title the manifest records.
pub const MAX_TITLE_BYTES: usize = 512;
/// The longest author, state, or repository name the manifest records.
pub const MAX_NAME_BYTES: usize = 200;
/// The longest description `pr/description.md` holds.
pub const MAX_DESCRIPTION_BYTES: usize = 64 * 1024;
/// The longest note (a link target or a submodule commit) a version records.
pub const MAX_NOTE_BYTES: usize = 200;
/// The manifest format this build writes and reads.
pub const MANIFEST_FORMAT: u32 = 1;
/// The most bytes `review.json` may have: the file broker's own limit.
pub const MAX_MANIFEST_BYTES: usize = 1024 * 1024;

/// What a pull request did to one changed file.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FileStatus {
    /// The file is new.
    Added,
    /// The file was deleted.
    Removed,
    /// The file's content changed.
    Modified,
    /// The file moved, and may have changed.
    Renamed,
    /// The file is a copy of another.
    Copied,
    /// Only the file's mode changed.
    ModeChanged,
}

impl FileStatus {
    /// The stable text.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Added => "added",
            Self::Removed => "removed",
            Self::Modified => "modified",
            Self::Renamed => "renamed",
            Self::Copied => "copied",
            Self::ModeChanged => "mode_changed",
        }
    }

    /// Whether the file has a base version.
    pub const fn has_base(self) -> bool {
        !matches!(self, Self::Added)
    }

    /// Whether the file has a head version.
    pub const fn has_head(self) -> bool {
        !matches!(self, Self::Removed)
    }
}

/// What became of one version of a file.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// Written under `pr/base/`, `pr/head/`, or `fetched/`.
    Stored,
    /// Over 1 MiB.
    TooLarge,
    /// Not text: a NUL byte in the first 8 KiB, bytes that are not UTF-8, or
    /// a type the host marks binary.
    Binary,
    /// The path cannot be stored safely.
    UnportablePath,
    /// A symbolic link; its target is recorded and nothing is stored.
    Link,
    /// A submodule entry; its commit is recorded.
    Submodule,
    /// A Git LFS object the host would serve from another origin.
    Lfs,
    /// The review's byte or request budget ran out.
    BudgetExhausted,
    /// The host refused or failed; the code is recorded.
    FetchFailed,
}

impl Outcome {
    /// The stable text, which the contract's outcome table names.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Stored => "stored",
            Self::TooLarge => "too_large",
            Self::Binary => "binary",
            Self::UnportablePath => "unportable_path",
            Self::Link => "link",
            Self::Submodule => "submodule",
            Self::Lfs => "lfs",
            Self::BudgetExhausted => "budget_exhausted",
            Self::FetchFailed => "fetch_failed",
        }
    }

    /// Whether this outcome leaves the version stored.
    pub const fn is_stored(self) -> bool {
        matches!(self, Self::Stored)
    }
}

/// The outcome of one file version, with what it needs to say more.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct VersionRecord {
    /// What became of the version.
    pub outcome: Outcome,
    /// For `fetch_failed`, the stable code of the failure.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// For `stored`, the bytes written.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub bytes: u64,
    /// For `link`, the target; for `submodule`, the commit. Display-escaped
    /// and bounded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[allow(clippy::trivially_copy_pass_by_ref)]
const fn is_zero(value: &u64) -> bool {
    *value == 0
}

impl VersionRecord {
    /// A stored version of `bytes` bytes.
    pub const fn stored(bytes: u64) -> Self {
        Self {
            outcome: Outcome::Stored,
            code: None,
            bytes,
            note: None,
        }
    }

    /// A version that was not stored, for a reason that needs no more text.
    pub const fn without(outcome: Outcome) -> Self {
        Self {
            outcome,
            code: None,
            bytes: 0,
            note: None,
        }
    }

    /// A version the host failed to give, with the stable code of the failure.
    pub fn failed(code: &str) -> Self {
        Self {
            outcome: Outcome::FetchFailed,
            code: Some(code.to_owned()),
            bytes: 0,
            note: None,
        }
    }

    /// A version that is a link or a submodule, with its target or commit.
    pub fn with_note(outcome: Outcome, note: &str) -> Self {
        Self {
            outcome,
            code: None,
            bytes: 0,
            note: Some(display_text(note, MAX_NOTE_BYTES)),
        }
    }
}

/// The outcome of a file's stored diff.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct DiffRecord {
    /// `stored`, or `too_large` when the text would pass 1 MiB.
    pub outcome: Outcome,
    /// Lines the diff adds.
    #[serde(default)]
    pub added: u32,
    /// Lines the diff removes.
    #[serde(default)]
    pub removed: u32,
}

/// The path fields of one changed file exactly as the host reported them, for
/// a host whose posting call needs the pair even for an added or a deleted file
/// (GitLab, whose `text` position takes both `old_path` and `new_path`). Kept
/// apart from [`ChangedFile::old_path`] and [`ChangedFile::new_path`], which
/// are absent where the file has no such version.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ReportedPaths {
    /// The host's `old_path`, when it sent one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_path: Option<String>,
    /// The host's `new_path`, when it sent one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_path: Option<String>,
}

/// One changed file.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ChangedFile {
    /// The file's number in `pr/files.txt`, from 1.
    pub number: u32,
    /// What the pull request did to it.
    pub status: FileStatus,
    /// The path before the change, exactly as the host reported it. Absent for
    /// an added file, and when it is over [`MAX_RECORDED_PATH_BYTES`]. A path
    /// that cannot be stored is recorded, and shown with its escapes, so a draft
    /// cannot name it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_path: Option<String>,
    /// The path after the change, exactly as the host reported it. Absent for a
    /// deleted file, and when it is over [`MAX_RECORDED_PATH_BYTES`]. A path
    /// that cannot be stored is recorded, and shown with its escapes, so a draft
    /// cannot name it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_path: Option<String>,
    /// The path fields as the host reported them, for the hosts whose posting
    /// call needs them (GitLab); absent for the others, and for a path that was
    /// refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reported: Option<ReportedPaths>,
    /// The base version, for a file that has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<VersionRecord>,
    /// The head version, for a file that has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<VersionRecord>,
    /// The stored diff, when both needed versions were stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff: Option<DiffRecord>,
}

impl ChangedFile {
    /// The path drafts name the file by: `new_path`, or `old_path` for a
    /// deleted file.
    pub fn review_path(&self) -> Option<&str> {
        match self.status {
            FileStatus::Removed => self.old_path.as_deref(),
            _ => self.new_path.as_deref(),
        }
    }

    /// The first needed version or diff that is not stored, which is the
    /// outcome the file counts under when the review is incomplete.
    pub fn incomplete_outcome(&self) -> Option<Outcome> {
        let version = |present: bool, record: &Option<VersionRecord>| {
            if !present {
                return None;
            }
            match record {
                Some(record) if record.outcome.is_stored() => None,
                Some(record) => Some(record.outcome),
                None => Some(Outcome::FetchFailed),
            }
        };
        version(self.status.has_base(), &self.base)
            .or_else(|| version(self.status.has_head(), &self.head))
            .or(match &self.diff {
                Some(diff) if diff.outcome.is_stored() => None,
                Some(diff) => Some(diff.outcome),
                None => Some(Outcome::FetchFailed),
            })
    }

    /// The path of a stored diff, relative to the review folder.
    pub fn diff_file(&self) -> String {
        format!("pr/diff/{:04}.diff", self.number)
    }
}

/// What the head tree listing holds.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct TreeRecord {
    /// Entries the host returned, up to the entry limit.
    pub entries: u32,
    /// Files written to `pr/tree.txt`. A file the listing cannot hold in 1 MiB
    /// is left out, and so can never be fetched on demand.
    pub listed: u32,
    /// Whether the host returned every entry and `pr/tree.txt` lists every
    /// file.
    pub complete: bool,
}

/// GitLab's `diff_refs`, kept for the posting adapter of increment 5.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct DiffRefs {
    /// `base_sha`.
    pub base_sha: String,
    /// `start_sha`.
    pub start_sha: String,
    /// `head_sha`.
    pub head_sha: String,
}

/// `review.json`: everything later checks need to know about the fetch.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    /// [`MANIFEST_FORMAT`].
    pub format: u32,
    /// The review's identifier, which is also its review workspace's.
    pub review_id: Uuid,
    /// The host record the review is bound to.
    pub host: ReviewHostRef,
    /// The repository the pull request targets, as the host names it.
    pub target_repository: String,
    /// The repository the head commit is in; a fork when it differs.
    pub source_repository: String,
    /// The pull request's number (its `iid` or `id` on the hosts that use
    /// those).
    pub pull_request: u64,
    /// The title, bounded.
    pub title: String,
    /// The author's name, bounded.
    pub author: String,
    /// The pull request's state, bounded.
    pub state: String,
    /// The commit the host's own diff compares the head with.
    pub base_commit: String,
    /// The head commit, to which the review is fixed.
    pub head_commit: String,
    /// The number of changed files the host reports, when it does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_files: Option<u32>,
    /// Whether the host lists more changed files than this review keeps.
    pub partial: bool,
    /// What the head tree listing holds.
    pub tree: TreeRecord,
    /// GitLab's diff refs, for the hosts that have them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff_refs: Option<DiffRefs>,
    /// The changed files, in the host's order.
    pub files: Vec<ChangedFile>,
}

impl Manifest {
    /// Files whose content is left out, counted by the outcome each counts
    /// under.
    pub fn incomplete_counts(&self) -> BTreeMap<String, u32> {
        let mut counts = BTreeMap::new();
        for file in &self.files {
            if let Some(outcome) = file.incomplete_outcome() {
                let count: &mut u32 = counts.entry(outcome.as_str().to_owned()).or_default();
                *count = count.saturating_add(1);
            }
        }
        counts
    }

    /// The file a draft's path names, when it is a changed file's review path.
    pub fn file_by_review_path(&self, path: &str) -> Option<&ChangedFile> {
        self.files
            .iter()
            .find(|file| file.review_path() == Some(path))
    }

    /// The manifest as the bytes written to `review.json`.
    ///
    /// # Errors
    ///
    /// A fixed text when the manifest cannot be serialised or passes the file
    /// broker's 1 MiB limit.
    pub fn to_bytes(&self) -> Result<Vec<u8>, &'static str> {
        // Compact, so the size of each record is the size the fetch's budget counted.
        let mut bytes = serde_json::to_vec(self).map_err(|_| "the manifest is invalid")?;
        bytes.push(b'\n');
        if bytes.len() > MAX_MANIFEST_BYTES {
            return Err("the manifest is too large");
        }
        Ok(bytes)
    }

    /// Read the bytes of `review.json`.
    ///
    /// # Errors
    ///
    /// A fixed text when the bytes are not a manifest this build writes.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, &'static str> {
        if bytes.len() > MAX_MANIFEST_BYTES {
            return Err("the manifest is too large");
        }
        let manifest: Self =
            serde_json::from_slice(bytes).map_err(|_| "the manifest is not valid")?;
        if manifest.format != MANIFEST_FORMAT
            || manifest.files.len() > MAX_CHANGED_FILES
            || manifest
                .files
                .iter()
                .enumerate()
                .any(|(index, file)| u32::try_from(index + 1).ok() != Some(file.number))
        {
            return Err("the manifest is not valid");
        }
        Ok(manifest)
    }
}

/// `text` made safe to show and to put in a line-oriented file: every control,
/// bidirectional, and separator character becomes `\u{XXXX}`, and the result
/// is cut at `max_bytes` on a character boundary, with `…` where it was cut.
pub fn display_text(text: &str, max_bytes: usize) -> String {
    if max_bytes < 3 {
        return String::new();
    }
    let mut out = String::new();
    let mut cut = false;
    for character in text.chars() {
        let escaped = is_display_escaped(character);
        let width = if escaped { 10 } else { character.len_utf8() };
        if out.len() + width > max_bytes {
            cut = true;
            break;
        }
        if escaped {
            let _ = write!(out, "\\u{{{:04X}}}", u32::from(character));
        } else {
            out.push(character);
        }
    }
    if cut {
        while out.len() + 3 > max_bytes {
            out.pop();
        }
        out.push('…');
    }
    out
}

/// The path a stored file uses on a host kind that reports it: at most
/// [`MAX_RECORDED_PATH_BYTES`], so the manifest stays bounded.
pub fn recordable_path(path: &str) -> Option<String> {
    (path.len() <= MAX_RECORDED_PATH_BYTES).then(|| path.to_owned())
}

/// The manifest's host reference as the session journal records it.
pub fn host_ref(
    id: Uuid,
    name: &str,
    kind: crate::review_host::ReviewHostKind,
    rest_origin: &str,
) -> ReviewHostRef {
    ReviewHostRef {
        id,
        name: name.to_owned(),
        kind,
        rest_origin: rest_origin.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_text_escapes_controls_and_cuts_on_a_boundary() {
        assert_eq!(display_text("plain", 64), "plain");
        assert_eq!(display_text("a\nb\u{202E}c", 64), "a\\u{000A}b\\u{202E}c");
        let cut = display_text(&"é".repeat(100), 21);
        assert!(cut.len() <= 21, "{}", cut.len());
        assert!(cut.ends_with('…'));
        assert!(display_text("x", 0).is_empty());
    }

    #[test]
    fn an_added_and_a_removed_file_need_only_the_version_they_have() {
        let mut file = ChangedFile {
            number: 1,
            status: FileStatus::Added,
            old_path: None,
            new_path: Some("a.rs".to_owned()),
            reported: None,
            base: None,
            head: Some(VersionRecord::stored(3)),
            diff: Some(DiffRecord {
                outcome: Outcome::Stored,
                added: 1,
                removed: 0,
            }),
        };
        assert_eq!(file.incomplete_outcome(), None);
        assert_eq!(file.review_path(), Some("a.rs"));
        file.head = Some(VersionRecord::without(Outcome::Binary));
        assert_eq!(file.incomplete_outcome(), Some(Outcome::Binary));
        file.status = FileStatus::Removed;
        file.old_path = Some("b.rs".to_owned());
        file.new_path = None;
        file.base = Some(VersionRecord::stored(3));
        assert_eq!(file.incomplete_outcome(), None);
        assert_eq!(file.review_path(), Some("b.rs"));
        assert_eq!(file.diff_file(), "pr/diff/0001.diff");
    }

    #[test]
    fn the_paths_a_host_reported_round_trip_and_are_left_out_when_absent() {
        let file = ChangedFile {
            number: 1,
            status: FileStatus::Added,
            old_path: None,
            new_path: Some("a.rs".to_owned()),
            reported: Some(ReportedPaths {
                old_path: Some("a.rs".to_owned()),
                new_path: Some("a.rs".to_owned()),
            }),
            base: None,
            head: Some(VersionRecord::stored(3)),
            diff: None,
        };
        let text = serde_json::to_string(&file).expect("serialise");
        assert!(text.contains("\"reported\""));
        let back: ChangedFile = serde_json::from_str(&text).expect("read");
        assert_eq!(back, file);
        let plain = ChangedFile {
            reported: None,
            ..file
        };
        let text = serde_json::to_string(&plain).expect("serialise");
        assert!(!text.contains("reported"));
        // A manifest written before the field existed still reads.
        let back: ChangedFile = serde_json::from_str(&text).expect("read");
        assert_eq!(back.reported, None);
    }

    #[test]
    fn a_manifest_round_trips_and_refuses_a_renumbered_file_list() {
        let id = Uuid::new_v4();
        let mut manifest = Manifest {
            format: MANIFEST_FORMAT,
            review_id: id,
            host: host_ref(
                Uuid::new_v4(),
                "work",
                crate::review_host::ReviewHostKind::GitHub,
                "https://api.github.com",
            ),
            target_repository: "o/r".to_owned(),
            source_repository: "o/r".to_owned(),
            pull_request: 7,
            title: "t".to_owned(),
            author: "a".to_owned(),
            state: "open".to_owned(),
            base_commit: "0".repeat(40),
            head_commit: "1".repeat(40),
            total_files: Some(1),
            partial: false,
            tree: TreeRecord::default(),
            diff_refs: None,
            files: vec![ChangedFile {
                number: 1,
                status: FileStatus::Modified,
                old_path: Some("a".to_owned()),
                new_path: Some("a".to_owned()),
                reported: None,
                base: Some(VersionRecord::stored(1)),
                head: Some(VersionRecord::failed("review_host_timeout")),
                diff: None,
            }],
        };
        let bytes = manifest.to_bytes().expect("bytes");
        assert_eq!(Manifest::from_bytes(&bytes).expect("read"), manifest);
        assert_eq!(manifest.incomplete_counts().get("fetch_failed"), Some(&1));
        manifest.files[0].number = 2;
        let renumbered = manifest.to_bytes().expect("bytes");
        assert!(Manifest::from_bytes(&renumbered).is_err());
    }
}
