//! Status, log, show, and branch listings.

use std::fs;

use gix::bstr::ByteSlice;
use gix::revision::walk::Sorting;
use gix::traverse::commit::simple::CommitTimeOrder;

use crate::git_status::{ChangedPath, CollectFailure, IndexChange, WorktreeChange, collect};

use super::diff::commit_diff;
use super::layout::read_pointer;
use super::output::{Output, clean, clean_line, date, timestamp};
use super::{Context, DEFAULT_LOG_LIMIT, GitReadError, GitReadRequest};

/// The most local branches listed.
pub(super) const MAX_BRANCHES: usize = 200;
/// The most branch references read before the list is cut.
const MAX_BRANCH_REFERENCES: usize = 10_000;
/// The most linked worktrees listed.
pub(super) const MAX_WORKTREES: usize = 200;
/// The hexadecimal length of an abbreviated object id.
const SHORT_ID: usize = 12;

fn short(id: &gix::oid) -> String {
    id.to_hex_with_len(SHORT_ID).to_string()
}

/// `branch <name>`, `detached <12-hex>`, or `unborn <name>`.
fn head_line(context: &Context<'_>) -> Result<String, GitReadError> {
    let head = context
        .repository
        .head()
        .map_err(|_| GitReadError::Unreadable("HEAD cannot be read"))?;
    let name = head.referent_name().map(|name| clean_line(name.shorten()));
    Ok(match (name, head.id()) {
        (Some(name), Some(_)) => format!("branch {name}"),
        (Some(name), None) => format!("unborn {name}"),
        (None, Some(id)) => format!("detached {}", short(&id)),
        (None, None) => return Err(GitReadError::Unreadable("HEAD cannot be read")),
    })
}

pub(super) fn status(context: &Context<'_>, out: &mut Output) -> Result<(), GitReadError> {
    if !out.push(&format!("{}\n", head_line(context)?)) {
        return Ok(());
    }
    let (paths, truncated) =
        collect(context.repository, Some(context.interrupt)).map_err(|failure| match failure {
            CollectFailure::Interrupted => GitReadError::Interrupted,
            CollectFailure::Unavailable(reason) => GitReadError::Unreadable(reason),
        })?;
    for changed in &paths {
        if !out.push(&status_line(changed)) {
            return Ok(());
        }
    }
    if truncated {
        out.mark_truncated();
    }
    Ok(())
}

/// A `git status --short` line.
fn status_line(changed: &ChangedPath) -> String {
    let (x, y) = match (changed.worktree, changed.index) {
        (Some(WorktreeChange::Untracked), _) => ('?', '?'),
        (Some(WorktreeChange::Conflicted), _) => ('U', 'U'),
        (worktree, index) => (
            match index {
                Some(IndexChange::Added) => 'A',
                Some(IndexChange::Modified) => 'M',
                Some(IndexChange::Deleted) => 'D',
                Some(IndexChange::Renamed) => 'R',
                Some(IndexChange::TypeChange) => 'T',
                None => ' ',
            },
            match worktree {
                Some(WorktreeChange::Modified) => 'M',
                Some(WorktreeChange::Deleted) => 'D',
                _ => ' ',
            },
        ),
    };
    format!("{x}{y} {}\n", clean_line(changed.path.as_bytes()))
}

/// The commit a revision names: `HEAD` when unset.
fn resolve_commit<'repo>(
    context: &Context<'repo>,
    revision: Option<&str>,
) -> Result<gix::Commit<'repo>, GitReadError> {
    let id = context
        .repository
        .rev_parse_single(revision.unwrap_or("HEAD"))
        .map_err(|_| GitReadError::UnknownRevision)?;
    id.object()
        .map_err(|_| GitReadError::Unreadable("an object cannot be read"))?
        .peel_to_commit()
        .map_err(|_| GitReadError::InvalidArgument("the revision is not a commit"))
}

fn unreadable_commit() -> GitReadError {
    GitReadError::Unreadable("a commit cannot be read")
}

pub(super) fn log(
    context: &Context<'_>,
    request: &GitReadRequest,
    out: &mut Output,
) -> Result<(), GitReadError> {
    let start = resolve_commit(context, request.revision.as_deref())?;
    let limit = usize::try_from(request.limit.unwrap_or(DEFAULT_LOG_LIMIT)).unwrap_or(0);
    let walk = context
        .repository
        .rev_walk([start.id])
        .sorting(Sorting::ByCommitTime(CommitTimeOrder::NewestFirst))
        .all()
        .map_err(|_| GitReadError::Unreadable("the history cannot be walked"))?;
    for info in walk.take(limit) {
        context.check()?;
        let commit = info
            .map_err(|_| unreadable_commit())?
            .object()
            .map_err(|_| unreadable_commit())?;
        let author = commit.author().map_err(|_| unreadable_commit())?;
        let seconds = author.time().map_err(|_| unreadable_commit())?.seconds;
        let message = commit.message_raw_sloppy();
        let subject = message.lines().next().unwrap_or_default();
        let line = format!(
            "{} {} {} {}\n",
            commit.id,
            date(seconds),
            clean_line(author.name),
            clean_line(subject)
        );
        if !out.push(&line) {
            break;
        }
    }
    Ok(())
}

pub(super) fn show(
    context: &Context<'_>,
    request: &GitReadRequest,
    out: &mut Output,
) -> Result<(), GitReadError> {
    let commit = resolve_commit(context, request.revision.as_deref())?;
    let author = commit.author().map_err(|_| unreadable_commit())?;
    let seconds = author.time().map_err(|_| unreadable_commit())?.seconds;
    let mut text = format!(
        "commit {}\nAuthor: {} <{}>\nDate: {}\n\n",
        commit.id,
        clean_line(author.name),
        clean_line(author.email),
        timestamp(seconds)
    );
    let message = clean(commit.message_raw_sloppy());
    for line in message.trim_end().lines() {
        if !line.is_empty() {
            text.push_str("    ");
            text.push_str(line);
        }
        text.push('\n');
    }
    text.push('\n');
    if !out.push(&text) {
        return Ok(());
    }
    commit_diff(context, &commit, request.path.as_deref(), out)
}

pub(super) fn branches(context: &Context<'_>, out: &mut Output) -> Result<(), GitReadError> {
    let unreadable = GitReadError::Unreadable("the branches cannot be read");
    let current = context
        .repository
        .head_name()
        .map_err(|_| GitReadError::Unreadable("HEAD cannot be read"))?;
    let references = context.repository.references().map_err(|_| unreadable)?;
    let iterator = references.local_branches().map_err(|_| unreadable)?;
    let mut listed: Vec<(Vec<u8>, String, bool)> = Vec::new();
    let mut cut = false;
    for (count, reference) in iterator.enumerate() {
        context.check()?;
        if count >= MAX_BRANCH_REFERENCES {
            cut = true;
            break;
        }
        let reference = reference.map_err(|_| unreadable)?;
        let gix::refs::TargetRef::Object(tip) = reference.target() else {
            continue;
        };
        let name = reference.name().shorten().to_vec();
        let is_current = current
            .as_ref()
            .is_some_and(|head| head.as_bstr() == reference.name().as_bstr());
        listed.push((name, short(tip), is_current));
    }
    listed.sort();
    if listed.len() > MAX_BRANCHES {
        listed.truncate(MAX_BRANCHES);
        cut = true;
    }
    for (name, tip, is_current) in &listed {
        let marker = if *is_current { "* " } else { "  " };
        if !out.push(&format!("{marker}{} {tip}\n", clean_line(name))) {
            return Ok(());
        }
    }
    if cut {
        out.mark_truncated();
    }
    linked_worktrees(context, out)
}

/// The `worktrees:` section: each linked worktree's id and HEAD branch.
fn linked_worktrees(context: &Context<'_>, out: &mut Output) -> Result<(), GitReadError> {
    if !out.push("worktrees:\n") {
        return Ok(());
    }
    let folder = context.common_dir.join("worktrees");
    let entries = match fs::read_dir(&folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err(GitReadError::Unreadable("the worktrees cannot be listed")),
    };
    // At most this many entries of any kind are read, so the listing is cut
    // when the limit is reached whether or not the entries were folders.
    let mut ids: Vec<std::ffi::OsString> = Vec::new();
    let mut scanned = 0usize;
    for entry in entries.take(MAX_WORKTREES.saturating_add(1)) {
        scanned = scanned.saturating_add(1);
        let entry =
            entry.map_err(|_| GitReadError::Unreadable("the worktrees cannot be listed"))?;
        // A link is never followed, and only a folder is a worktree.
        let is_folder = entry.file_type().is_ok_and(|kind| kind.is_dir());
        if is_folder {
            ids.push(entry.file_name());
        }
    }
    let cut = scanned > MAX_WORKTREES;
    ids.sort();
    ids.truncate(MAX_WORKTREES);
    for id in ids {
        context.check()?;
        let state = worktree_state(read_pointer(&folder.join(&id).join("HEAD")));
        let line = format!(
            "  {} {state}\n",
            clean_line(id.to_string_lossy().as_bytes())
        );
        if !out.push(&line) {
            return Ok(());
        }
    }
    if cut {
        out.mark_truncated();
    }
    Ok(())
}

/// A linked worktree's state from its `HEAD` file: the branch it is on,
/// `detached` for an object id, and an explicit state when the file cannot
/// be read or holds neither.
fn worktree_state(head: Result<String, GitReadError>) -> String {
    let Ok(head) = head else {
        return "(HEAD unreadable)".to_owned();
    };
    let line = head.lines().next().unwrap_or_default().trim();
    if let Some(name) = line.strip_prefix("ref: ") {
        let name = name.trim();
        if name.is_empty() {
            return "(HEAD invalid)".to_owned();
        }
        return clean_line(name.strip_prefix("refs/heads/").unwrap_or(name).as_bytes());
    }
    let is_object_id =
        matches!(line.len(), 40 | 64) && line.bytes().all(|byte| byte.is_ascii_hexdigit());
    if is_object_id {
        "detached".to_owned()
    } else {
        "(HEAD invalid)".to_owned()
    }
}
