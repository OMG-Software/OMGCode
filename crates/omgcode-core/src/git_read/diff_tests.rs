//! Tests of the diff reader's handling of unusual index and worktree states.

use std::fs;
use std::path::Path;
use std::sync::atomic::AtomicBool;

use gix::object::tree::EntryKind;

use super::diff::{MAX_DEPTH, MAX_TREES, READ_LIMIT, count_tree};
use super::*;

const SIGNATURE: &str = "Test <test@example.invalid> 1700000000 +0000";
const BIG: usize = 1 << 20;

fn init(directory: &Path) -> gix::Repository {
    gix::ThreadSafeRepository::init_opts(
        directory,
        gix::create::Kind::WithWorktree,
        gix::create::Options::default(),
        gix::open::Options::isolated(),
    )
    .expect("init")
    .to_thread_local()
}

fn tree_of(repo: &gix::Repository, files: &[(&str, &[u8])]) -> gix::ObjectId {
    let mut editor = repo.empty_tree().edit().expect("editor");
    for (name, bytes) in files {
        let id = repo.write_blob(bytes).expect("blob").detach();
        editor.upsert(*name, EntryKind::Blob, id).expect("upsert");
    }
    editor.write().expect("tree").detach()
}

/// A tree made of `files` and of `others`, entries of another kind.
fn tree_with(
    repo: &gix::Repository,
    files: &[(&str, &[u8])],
    others: &[(&str, EntryKind, gix::ObjectId)],
) -> gix::ObjectId {
    let mut editor = repo.empty_tree().edit().expect("editor");
    for (name, bytes) in files {
        let id = repo.write_blob(bytes).expect("blob").detach();
        editor.upsert(*name, EntryKind::Blob, id).expect("upsert");
    }
    for (name, kind, id) in others {
        editor.upsert(*name, *kind, *id).expect("upsert");
    }
    editor.write().expect("tree").detach()
}

/// The index of `tree`, after `change` has edited it.
fn write_index_with(
    repo: &gix::Repository,
    tree: gix::ObjectId,
    change: impl FnOnce(&mut gix::index::File),
) {
    let mut index = repo.index_from_tree(&tree).expect("index");
    change(&mut index);
    let mut file = fs::File::create(repo.index_path()).expect("index file");
    index
        .write_to(&mut file, gix::index::write::Options::default())
        .expect("write index");
}

fn commit_tree(
    repo: &gix::Repository,
    tree: gix::ObjectId,
    message: &str,
    parents: &[gix::ObjectId],
) -> gix::ObjectId {
    let signature = gix::actor::SignatureRef::from_bytes(SIGNATURE.as_bytes()).expect("sig");
    repo.commit_as(
        signature,
        signature,
        "HEAD",
        message,
        tree,
        parents.iter().copied(),
    )
    .expect("commit")
    .detach()
}

/// Commit `files`, and make the worktree and the index match them.
fn commit_files(repo: &gix::Repository, files: &[(&str, &[u8])]) -> gix::ObjectId {
    let directory = repo.workdir().expect("workdir").to_path_buf();
    for (name, bytes) in files {
        fs::write(directory.join(name), bytes).expect("file");
    }
    let tree = tree_of(repo, files);
    let id = commit_tree(repo, tree, "first", &[]);
    write_index_with(repo, tree, |_| {});
    id
}

fn request(operation: GitReadOperation) -> GitReadRequest {
    GitReadRequest::new(operation)
}

fn run(directory: &Path, request: &GitReadRequest) -> Result<GitReadOutput, GitReadError> {
    read_repository(directory, directory, request, BIG, &AtomicBool::new(false))
}

fn unified(directory: &Path, staged: bool, path: Option<&str>) -> String {
    let mut diff = request(GitReadOperation::Diff);
    diff.staged = staged;
    diff.path = path.map(str::to_owned);
    let output = run(directory, &diff).expect("read");
    assert!(!output.truncated, "unexpected truncation");
    output.text
}

fn stage_bits(stage: u32) -> gix::index::entry::Flags {
    gix::index::entry::Flags::from_bits_retain(stage << 12)
}

#[test]
fn an_unmerged_path_is_listed_and_not_reported_as_deleted() {
    let temp = tempfile::tempdir().expect("temp");
    let repo = init(temp.path());
    commit_files(&repo, &[("a.txt", b"a\n"), ("b.txt", b"b\n")]);
    let tree = repo.head_tree_id().expect("tree").detach();
    write_index_with(&repo, tree, |index| {
        // Only a stage 2 entry is left for a.txt, as in a conflict.
        let first = index.entries_mut().first_mut().expect("entry");
        first.flags.insert(stage_bits(2));
    });
    fs::write(temp.path().join("b.txt"), "B\n").expect("change");
    assert_eq!(unified(temp.path(), true, None), "* Unmerged path a.txt\n");
    assert_eq!(
        unified(temp.path(), false, None),
        "* Unmerged path a.txt\n\
         diff --git a/b.txt b/b.txt\n--- a/b.txt\n+++ b/b.txt\n@@ -1 +1 @@\n-b\n+B\n"
    );
}

#[test]
fn a_sparse_checkout_entry_equal_to_head_is_not_a_staged_deletion() {
    let temp = tempfile::tempdir().expect("temp");
    let repo = init(temp.path());
    commit_files(&repo, &[("a.txt", b"a\n"), ("b.txt", b"b\n")]);
    let tree = repo.head_tree_id().expect("tree").detach();
    write_index_with(&repo, tree, |index| {
        for entry in index.entries_mut() {
            entry.flags.insert(
                gix::index::entry::Flags::SKIP_WORKTREE | gix::index::entry::Flags::EXTENDED,
            );
        }
    });
    fs::remove_file(temp.path().join("a.txt")).expect("remove");
    assert_eq!(unified(temp.path(), true, None), "");
    // Without a worktree file to compare, the unstaged diff skips the entry.
    assert_eq!(unified(temp.path(), false, None), "");
}

fn fake_id(digit: char) -> gix::ObjectId {
    let text: String = std::iter::repeat_n(digit, 40).collect();
    gix::ObjectId::from_hex(text.as_bytes()).expect("id")
}

/// Two commits that differ only in the gitlink `sub`.
fn submodule_pointer_repo(directory: &Path) -> (gix::Repository, gix::ObjectId) {
    let repo = init(directory);
    fs::write(directory.join("a.txt"), "a\n").expect("file");
    let old = tree_with(
        &repo,
        &[("a.txt", b"a\n")],
        &[("sub", EntryKind::Commit, fake_id('1'))],
    );
    let first = commit_tree(&repo, old, "first", &[]);
    let new = tree_with(
        &repo,
        &[("a.txt", b"a\n")],
        &[("sub", EntryKind::Commit, fake_id('2'))],
    );
    write_index_with(&repo, new, |_| {});
    (repo, first)
}

const POINTER_DIFF: &str = "diff --git a/sub b/sub\n--- a/sub\n+++ b/sub\n@@ -1 +1 @@\n\
     -Subproject commit 1111111111111111111111111111111111111111\n\
     +Subproject commit 2222222222222222222222222222222222222222\n";

#[test]
fn a_staged_submodule_pointer_change_is_shown_without_opening_the_submodule() {
    let temp = tempfile::tempdir().expect("temp");
    let (_repo, _first) = submodule_pointer_repo(temp.path());
    assert_eq!(unified(temp.path(), true, None), POINTER_DIFF);
    // The unstaged diff skips a gitlink.
    assert_eq!(unified(temp.path(), false, None), "");
}

#[test]
fn show_lists_a_submodule_pointer_change() {
    let temp = tempfile::tempdir().expect("temp");
    let (repo, first) = submodule_pointer_repo(temp.path());
    let new = tree_with(
        &repo,
        &[("a.txt", b"a\n")],
        &[("sub", EntryKind::Commit, fake_id('2'))],
    );
    commit_tree(&repo, new, "second", &[first]);
    let mut show = request(GitReadOperation::Show);
    show.revision = Some("HEAD".to_owned());
    let output = run(temp.path(), &show).expect("show");
    assert!(output.text.ends_with(POINTER_DIFF), "{}", output.text);
}

#[cfg(unix)]
#[test]
fn a_non_utf8_tracked_name_is_diffed_not_refused() {
    use std::os::unix::ffi::OsStrExt;
    let temp = tempfile::tempdir().expect("temp");
    let repo = init(temp.path());
    let name: &[u8] = b"caf\xe9.txt";
    let id = repo.write_blob(b"one\n").expect("blob").detach();
    let mut editor = repo.empty_tree().edit().expect("editor");
    editor
        .upsert(gix::bstr::BString::from(name), EntryKind::Blob, id)
        .expect("upsert");
    let tree = editor.write().expect("tree").detach();
    commit_tree(&repo, tree, "first", &[]);
    write_index_with(&repo, tree, |_| {});
    fs::write(temp.path().join(std::ffi::OsStr::from_bytes(name)), "two\n").expect("file");
    assert_eq!(
        unified(temp.path(), false, None),
        "diff --git a/caf\u{FFFD}.txt b/caf\u{FFFD}.txt\n--- a/caf\u{FFFD}.txt\n\
         +++ b/caf\u{FFFD}.txt\n@@ -1 +1 @@\n-one\n+two\n"
    );
}

/// A commit whose tree nests `depth` folders named `d` above `f.txt`.
fn nested_commit(repo: &gix::Repository, depth: usize) {
    let mut id = tree_of(repo, &[("f.txt", b"x\n")]);
    for _ in 0..depth {
        let mut editor = repo.empty_tree().edit().expect("editor");
        editor.upsert("d", EntryKind::Tree, id).expect("upsert");
        id = editor.write().expect("tree").detach();
    }
    commit_tree(repo, id, "deep", &[]);
}

#[test]
fn a_tree_nested_past_the_depth_limit_is_an_error_not_a_skip() {
    let temp = tempfile::tempdir().expect("temp");
    let repo = init(temp.path());
    nested_commit(&repo, MAX_DEPTH + 1);
    let mut staged = request(GitReadOperation::Diff);
    staged.staged = true;
    assert_eq!(
        run(temp.path(), &staged),
        Err(GitReadError::Unreadable("the tree is too deep"))
    );
    // A path filter that excludes the deep folders prunes them silently.
    staged.path = Some("zzz".to_owned());
    assert_eq!(run(temp.path(), &staged).expect("read").text, "");
}

#[test]
fn a_tree_may_hold_exactly_the_depth_limit_of_folders() {
    let temp = tempfile::tempdir().expect("temp");
    let repo = init(temp.path());
    nested_commit(&repo, MAX_DEPTH);
    let mut staged = request(GitReadOperation::Diff);
    staged.staged = true;
    // The index is empty, so every file of HEAD is a deletion.
    let text = run(temp.path(), &staged).expect("read").text;
    assert!(text.starts_with("diff --git a/d/d/"), "{text}");
}

#[test]
fn trees_are_counted_when_they_are_scheduled() {
    let mut trees = MAX_TREES - 1;
    assert_eq!(count_tree(&mut trees), Ok(()));
    assert_eq!(trees, MAX_TREES);
    assert_eq!(
        count_tree(&mut trees),
        Err(GitReadError::Unreadable("the tree is too large"))
    );
    assert_eq!(trees, MAX_TREES);
}

#[test]
fn a_wide_tree_is_refused_before_its_children_are_read() {
    let temp = tempfile::tempdir().expect("temp");
    let repo = init(temp.path());
    let empty = repo
        .empty_tree()
        .edit()
        .expect("editor")
        .write()
        .expect("empty");
    let mut editor = repo.empty_tree().edit().expect("editor");
    for number in 0..MAX_TREES {
        editor
            .upsert(format!("t{number:06}"), EntryKind::Tree, empty.detach())
            .expect("upsert");
    }
    let tree = editor.write().expect("tree").detach();
    commit_tree(&repo, tree, "wide", &[]);
    let mut staged = request(GitReadOperation::Diff);
    staged.staged = true;
    assert_eq!(
        run(temp.path(), &staged),
        Err(GitReadError::Unreadable("the tree is too large"))
    );
}

/// The execute bit is not read, as a checkout with `core.fileMode` off
/// behaves: a change of only that bit is not reported, and a content change
/// shows no mode lines.
#[cfg(unix)]
#[test]
fn the_execute_bit_alone_is_not_a_change() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().expect("temp");
    let repo = init(temp.path());
    commit_files(&repo, &[("a.txt", b"one\n")]);
    let file = temp.path().join("a.txt");
    fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).expect("chmod");
    assert_eq!(unified(temp.path(), false, None), "");
    fs::write(&file, b"two\n").expect("edit");
    let diff = unified(temp.path(), false, None);
    assert!(diff.contains("-one\n+two\n"), "{diff}");
    assert!(!diff.contains("mode"), "{diff}");
}

/// A link checked out as a plain file that holds its target text, as a
/// checkout with `core.symlinks` off writes it, is unchanged; other content
/// is a change from the link.
#[test]
fn a_link_checked_out_as_a_plain_file_is_unchanged() {
    let temp = tempfile::tempdir().expect("temp");
    let repo = init(temp.path());
    let target = repo.write_blob(b"a.txt").expect("blob").detach();
    let tree = tree_with(
        &repo,
        &[("a.txt", b"one\n")],
        &[("link", EntryKind::Link, target)],
    );
    commit_tree(&repo, tree, "first", &[]);
    write_index_with(&repo, tree, |_| {});
    fs::write(temp.path().join("a.txt"), b"one\n").expect("file");
    fs::write(temp.path().join("link"), b"a.txt").expect("link as file");
    assert_eq!(unified(temp.path(), false, None), "");
    fs::write(temp.path().join("link"), b"other").expect("edit");
    let diff = unified(temp.path(), false, None);
    assert!(
        diff.contains("old mode 120000\nnew mode 100644\n"),
        "{diff}"
    );
}

/// `READ_LIMIT` plus a few bytes of content that is not one repeated byte.
fn large_content() -> Vec<u8> {
    let length = usize::try_from(READ_LIMIT).expect("limit") + 8;
    (0..length)
        .map(|index| u8::try_from(index % 251).expect("byte"))
        .collect()
}

#[test]
fn a_large_file_of_the_blobs_size_is_hashed_not_assumed_unchanged() {
    let temp = tempfile::tempdir().expect("temp");
    let repo = init(temp.path());
    let mut content = large_content();
    commit_files(&repo, &[("big.bin", content.as_slice())]);
    assert_eq!(unified(temp.path(), false, None), "");

    // One byte changes and the size stays the same.
    let middle = content.len() / 2;
    content[middle] ^= 0xff;
    fs::write(temp.path().join("big.bin"), &content).expect("change");
    assert_eq!(
        unified(temp.path(), false, None),
        "diff --git a/big.bin b/big.bin\nBinary or large file big.bin differs\n"
    );

    // A different size differs without hashing.
    content.push(0);
    fs::write(temp.path().join("big.bin"), &content).expect("grow");
    assert_eq!(
        unified(temp.path(), false, None),
        "diff --git a/big.bin b/big.bin\nBinary or large file big.bin differs\n"
    );
}

#[test]
fn a_folder_in_place_of_a_tracked_file_is_not_read_rather_than_changed() {
    let temp = tempfile::tempdir().expect("temp");
    let repo = init(temp.path());
    commit_files(&repo, &[("a.txt", b"one\n")]);
    fs::remove_file(temp.path().join("a.txt")).expect("remove");
    fs::create_dir(temp.path().join("a.txt")).expect("folder");
    assert_eq!(
        unified(temp.path(), false, None),
        "diff --git a/a.txt b/a.txt\nWorktree file a.txt was not read: it is not a file or link\n"
    );
}
