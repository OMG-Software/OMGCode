//! Compare one file of a registered workspace with its version in `HEAD`, for
//! the operator's diff view (ADR-0159).
//!
//! Like the view of a file (ADR-0155) this is not a model action and not a
//! policy decision: it does not need the workspace's `read` preference, writes
//! no audit record, and grants nothing.
//!
//! The two sides are read separately:
//!
//! - The working file is read through the broker's handle on the registered
//!   workspace, exactly as [`crate::workspace_file::view_file`] reads it: no
//!   link is followed, the `.OMGCode` store is refused, and only an ordinary
//!   single-link regular file of at most [`MAX_VIEW_BYTES`] is read.
//! - The `HEAD` version is read in process by `gix`, from the repository that
//!   [`crate::git_status`] opens for the Git tab (ADR-0085): isolated options,
//!   no repository configuration sections, no program run, and only the plain
//!   `<workspace>/.git` repository. The blob's stored bytes are compared: no
//!   attribute, filter, or diff driver is applied. A blob larger than
//!   [`MAX_VIEW_BYTES`] is not read.
//!
//! The lines are compared with `gix`'s built-in histogram diff, the one the
//! model's `workspace_git_read` diff uses. When the `HEAD` version holds no CR
//! and the working file has CRLF line endings, the working file is compared,
//! and returned, with LF endings, so a checkout that converts line endings does
//! not show every line as changed. The two reads happen at different moments,
//! so the result can mix a file and a commit that never existed together; it
//! is shown, never applied.

use gix::diff::blob::{Algorithm, Diff, InternedInput};
use gix::object::tree::EntryKind;

use crate::git_status::{StatusScope, WorkspaceStatus, open_repository};
use crate::workspace_entries::{EntriesError, EntriesScope};
use crate::workspace_file::{FileContent, MAX_VIEW_BYTES, view_file};

/// How a run of lines differs between `HEAD` and the working file.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LineChange {
    /// In both.
    Same,
    /// Only in `HEAD`.
    Removed,
    /// Only in the working file.
    Added,
}

/// Consecutive lines with the same [`LineChange`]. Never empty.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LineRun {
    /// How the lines differ.
    pub change: LineChange,
    /// How many lines, at least one.
    pub lines: u32,
}

/// Both sides of a text comparison and the runs that align them.
///
/// A line ends after each `\n`; a last line without one is still a line. The
/// `same` and `removed` runs add up to the lines of `old`, and the `same` and
/// `added` runs to the lines of `new`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TextDiff {
    /// Whether `HEAD` holds the file. When it does not, `old` is empty and
    /// every line is added.
    pub in_head: bool,
    /// The `HEAD` version's text.
    pub old: String,
    /// The working file's text, with CRLF made LF when `normalized` is set.
    pub new: String,
    /// The runs, in order.
    pub runs: Vec<LineRun>,
    /// The working file's CRLF endings were compared as LF.
    pub normalized: bool,
}

/// What comparing a file with `HEAD` found.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DiffContent {
    /// Both sides are text.
    Text(TextDiff),
    /// A side is not UTF-8 text or holds a NUL byte. Nothing is returned.
    Binary,
    /// A side is larger than [`MAX_VIEW_BYTES`]. Nothing is returned.
    TooLarge,
    /// The workspace folder is not a Git repository.
    NotRepository,
    /// The repository or its `HEAD` version cannot be read. The text is
    /// fixed, never file content.
    Unavailable(&'static str),
}

/// The `HEAD` side of a comparison.
#[derive(Clone, Debug, Eq, PartialEq)]
enum HeadVersion {
    /// `HEAD` has no entry at the path, or the branch has no commit yet.
    Absent,
    /// A regular file's blob.
    Content(FileContent),
    /// The repository or the entry cannot be used. Fixed text.
    Unavailable(&'static str),
}

/// Compare the file of `file` with its version in the `HEAD` commit of the
/// workspace of `status`. Call it after the control store is released. Both
/// scopes must name the same registered workspace.
///
/// # Errors
///
/// As [`view_file`] for the working file: [`EntriesError::Changed`] when a
/// folder no longer matches its record, [`EntriesError::Native`] for a
/// missing file, a folder, a link, a special or multiply linked file, or a
/// failed read. Every repository problem is a [`DiffContent`] value.
pub fn diff_with_head(
    status: &StatusScope,
    file: &EntriesScope,
) -> Result<DiffContent, EntriesError> {
    let new = view_file(file)?;
    let old = match open_repository(status) {
        Ok(repository) => head_version(&repository, file.components()),
        Err(WorkspaceStatus::NotRepository) => return Ok(DiffContent::NotRepository),
        Err(WorkspaceStatus::Unavailable(reason)) => HeadVersion::Unavailable(reason),
        Err(WorkspaceStatus::Changes { .. }) => {
            HeadVersion::Unavailable("the repository cannot be read")
        }
    };
    Ok(compare(old, new))
}

/// The runs that turn `old` into `new`, by line. A line ends after each `\n`;
/// a last line without one is still a line, so a changed final newline
/// changes that line.
#[must_use]
pub fn line_runs(old: &str, new: &str) -> Vec<LineRun> {
    let input = InternedInput::new(old, new);
    let mut diff = Diff::compute(Algorithm::Histogram, &input);
    diff.postprocess_lines(&input);
    let mut runs = Vec::new();
    let mut before = 0_u32;
    for hunk in diff.hunks() {
        push(
            &mut runs,
            LineChange::Same,
            hunk.before.start.saturating_sub(before),
        );
        push(
            &mut runs,
            LineChange::Removed,
            hunk.before.end.saturating_sub(hunk.before.start),
        );
        push(
            &mut runs,
            LineChange::Added,
            hunk.after.end.saturating_sub(hunk.after.start),
        );
        before = hunk.before.end;
    }
    // `imara-diff` counts tokens in `u32`, so a side it accepted fits.
    let total = u32::try_from(input.before.len()).unwrap_or(u32::MAX);
    push(&mut runs, LineChange::Same, total.saturating_sub(before));
    runs
}

/// Append a run, or extend the last one of the same kind. Empty runs are
/// dropped.
fn push(runs: &mut Vec<LineRun>, change: LineChange, lines: u32) {
    if lines == 0 {
        return;
    }
    if let Some(last) = runs.last_mut()
        && last.change == change
    {
        last.lines = last.lines.saturating_add(lines);
        return;
    }
    runs.push(LineRun { change, lines });
}

/// Combine the two sides. A side that is too large wins over one that is
/// binary, since neither is shown.
fn compare(old: HeadVersion, new: FileContent) -> DiffContent {
    let (in_head, old) = match old {
        HeadVersion::Unavailable(reason) => return DiffContent::Unavailable(reason),
        HeadVersion::Absent => (false, FileContent::Text(String::new())),
        HeadVersion::Content(content) => (true, content),
    };
    let (old, new) = match (old, new) {
        (FileContent::TooLarge, _) | (_, FileContent::TooLarge) => return DiffContent::TooLarge,
        (FileContent::Binary, _) | (_, FileContent::Binary) => return DiffContent::Binary,
        (FileContent::Text(old), FileContent::Text(new)) => (old, new),
    };
    let normalized = !old.contains('\r') && new.contains("\r\n");
    let new = if normalized {
        new.replace("\r\n", "\n")
    } else {
        new
    };
    let runs = line_runs(&old, &new);
    DiffContent::Text(TextDiff {
        in_head,
        old,
        new,
        runs,
        normalized,
    })
}

/// The `HEAD` commit's version of the file named by `components`.
fn head_version(repository: &gix::Repository, components: &[String]) -> HeadVersion {
    let commit = match repository.head_commit() {
        Ok(commit) => commit,
        Err(_) => {
            return match repository.head() {
                Ok(head) if head.is_unborn() => HeadVersion::Absent,
                _ => HeadVersion::Unavailable("HEAD cannot be read"),
            };
        }
    };
    let Ok(tree) = commit.tree() else {
        return HeadVersion::Unavailable("the HEAD tree cannot be read");
    };
    let entry = match tree.lookup_entry(components.iter().map(String::as_bytes)) {
        Ok(Some(entry)) => entry,
        Ok(None) => return HeadVersion::Absent,
        Err(_) => return HeadVersion::Unavailable("the HEAD tree cannot be read"),
    };
    if !matches!(
        entry.mode().kind(),
        EntryKind::Blob | EntryKind::BlobExecutable
    ) {
        return HeadVersion::Unavailable("the HEAD version is not a regular file");
    }
    let id = entry.object_id();
    let unreadable = HeadVersion::Unavailable("the HEAD version cannot be read");
    let Ok(header) = repository.find_header(id) else {
        return unreadable;
    };
    let limit = u64::try_from(MAX_VIEW_BYTES).unwrap_or(u64::MAX);
    if header.size() > limit {
        return HeadVersion::Content(FileContent::TooLarge);
    }
    let Ok(object) = repository.find_object(id) else {
        return unreadable;
    };
    let data = object.detach().data;
    if data.contains(&0) {
        return HeadVersion::Content(FileContent::Binary);
    }
    HeadVersion::Content(String::from_utf8(data).map_or(FileContent::Binary, FileContent::Text))
}

#[cfg(test)]
mod tests;
