//! Tests of index writes, staging modes, tree limits, and configuration
//! lookups.

use std::fs;
use std::path::{Path, PathBuf};

use gix::ObjectId;
use gix::index::entry::{Flags, Mode, Stat};

use super::open::{Opened, open as open_bounded};
use super::stage::{load_index, write_index};
use super::test_support::*;
use super::tree::{MAX_ENTRIES, MAX_TREES, flatten, root_tree};
use super::*;
use crate::git_read::layout::Bounds;

fn open(worktree: &Path, boundary: &Path) -> Result<Opened, GitWriteError> {
    open_bounded(worktree, Bounds::folder(boundary))
}

/// Every file below the object folder, as a count.
fn object_files(work: &Path) -> usize {
    fn walk(folder: &Path) -> usize {
        fs::read_dir(folder)
            .expect("read")
            .map(|entry| {
                let path = entry.expect("entry").path();
                if path.is_dir() { walk(&path) } else { 1 }
            })
            .sum()
    }
    walk(&work.join(".git/objects"))
}

// ---- index lock --------------------------------------------------------

/// Another client publishes an index after this one read it and before it
/// writes. The comparison is made under the lock, so the write is refused and
/// the other client's index survives.
#[test]
fn an_index_published_after_the_read_is_not_overwritten() {
    let (_temp, work) = with_commit();
    write(&work, "b.txt", b"bee\n");
    let opened = open(&work, &work).expect("open");
    let loaded = load_index(&opened).expect("load");

    // The other writer.
    write(&work, "c.txt", b"sea\n");
    stage(&work, &["c.txt"]);
    let index_path = work.join(".git/index");
    let theirs = fs::read(&index_path).expect("their index");

    assert_eq!(write_index(loaded), Err(GitWriteError::Changed));
    assert_eq!(
        fs::read(&index_path).expect("index after"),
        theirs,
        "the other index was overwritten"
    );
    assert!(
        !work.join(".git/index.lock").exists(),
        "the lock was left behind"
    );
}

/// With no index file at the read, one that appears is also a change.
#[test]
fn an_index_that_appears_after_an_empty_read_is_not_overwritten() {
    let (_temp, work) = temp();
    init(&work);
    let opened = open(&work, &work).expect("open");
    let loaded = load_index(&opened).expect("load");
    write(&work, "a.txt", b"one\n");
    stage(&work, &["a.txt"]);
    let theirs = fs::read(work.join(".git/index")).expect("their index");
    assert_eq!(write_index(loaded), Err(GitWriteError::Changed));
    assert_eq!(fs::read(work.join(".git/index")).expect("after"), theirs);
}

#[test]
fn a_held_index_lock_is_locked_and_stays() {
    let (_temp, work) = with_commit();
    let opened = open(&work, &work).expect("open");
    let loaded = load_index(&opened).expect("load");
    let before = fs::read(work.join(".git/index")).expect("index");
    let lock = work.join(".git/index.lock");
    fs::write(&lock, b"held").expect("lock");
    assert_eq!(write_index(loaded), Err(GitWriteError::Locked));
    assert_eq!(fs::read(&lock).expect("lock"), b"held");
    assert_eq!(fs::read(work.join(".git/index")).expect("index"), before);
}

#[test]
fn an_unchanged_index_is_written_through_the_lock() {
    let (_temp, work) = with_commit();
    let opened = open(&work, &work).expect("open");
    let loaded = load_index(&opened).expect("load");
    write_index(loaded).expect("write");
    assert!(!work.join(".git/index.lock").exists());
    assert!(index_entry(&work, "a.txt").is_some());
    if git_available() {
        assert_eq!(git(&work, &["ls-files", "--stage"]).lines().count(), 1);
        git(&work, &["fsck", "--no-dangling"]);
    }
}

// ---- links without core.symlinks ----------------------------------------

/// Put a link entry in the index without a link on disk.
fn index_link(work: &Path, path: &str, target: &[u8]) {
    let repo = open_repo(work);
    let id = repo.write_blob(target).expect("blob").detach();
    let mut index = if repo.index_path().try_exists().expect("checked") {
        repo.open_index().expect("index")
    } else {
        gix::index::File::from_state(
            gix::index::State::new(repo.object_hash()),
            repo.index_path(),
        )
    };
    index.dangerously_push_entry(
        Stat::default(),
        id,
        Flags::empty(),
        Mode::SYMLINK,
        path.as_bytes().into(),
    );
    index.sort_entries();
    index
        .write(gix::index::write::Options::default(), Default::default())
        .expect("write");
}

#[test]
fn a_link_checked_out_as_a_file_stays_a_link_without_conversion() {
    let (_temp, work) = temp();
    init(&work);
    append_config(&work, "[core]\n\tsymlinks = false\n\tautocrlf = true\n");
    index_link(&work, "link", b"old-target");
    // What Git writes for a link where links are unsupported: the target as
    // the file's bytes. These bytes would be converted as text.
    write(&work, "link", b"to\r\nget");
    write(&work, "plain.txt", b"to\r\nget");

    stage(&work, &["link", "plain.txt"]);

    let (id, mode) = index_entry(&work, "link").expect("link entry");
    assert_eq!(mode, Mode::SYMLINK);
    assert_eq!(blob(&work, id), b"to\r\nget");
    // A new file takes the regular-file path, with conversion.
    let (id, mode) = index_entry(&work, "plain.txt").expect("file entry");
    assert_eq!(mode, Mode::FILE);
    assert_eq!(blob(&work, id), b"to\nget");
}

#[test]
fn a_file_over_a_regular_entry_is_still_converted_without_symlinks() {
    let (_temp, work) = with_commit();
    append_config(&work, "[core]\n\tsymlinks = false\n\tautocrlf = true\n");
    write(&work, "a.txt", b"one\r\nthree\r\n");
    stage(&work, &["a.txt"]);
    let (id, mode) = index_entry(&work, "a.txt").expect("entry");
    assert_eq!(mode, Mode::FILE);
    assert_eq!(blob(&work, id), b"one\nthree\n");
}

// ---- unstage over a directory -------------------------------------------

/// `HEAD` has a directory where the index has a file.
#[test]
fn unstaging_a_file_where_head_has_a_directory_restores_the_directory() {
    let (_temp, work) = temp();
    init(&work);
    write(&work, "d/x", b"x\n");
    write(&work, "d/y/z", b"z\n");
    stage(&work, &["d/x", "d/y/z"]);
    commit(&work, "first");
    let head_x = index_entry(&work, "d/x").expect("x");
    let head_z = index_entry(&work, "d/y/z").expect("z");

    fs::remove_dir_all(work.join("d")).expect("remove");
    stage(&work, &["d/x", "d/y/z"]);
    write(&work, "d", b"now a file\n");
    stage(&work, &["d"]);
    assert!(index_entry(&work, "d").is_some());
    assert!(index_entry(&work, "d/x").is_none());

    let request = unstage_request(&["d"]);
    let prepared = prepare(&work, &work, &request).expect("prepare");
    // Prepare wrote nothing.
    assert!(index_entry(&work, "d").is_some());
    apply(
        &work,
        &work,
        &request,
        &prepared.expectations,
        Some(&identity()),
    )
    .expect("apply");

    assert!(index_entry(&work, "d").is_none(), "the file stayed");
    assert_eq!(index_entry(&work, "d/x"), Some(head_x));
    assert_eq!(index_entry(&work, "d/y/z"), Some(head_z));
    if git_available() {
        assert_eq!(git(&work, &["diff", "--cached", "--name-only"]), "");
        git(&work, &["fsck", "--no-dangling"]);
    }
}

#[test]
fn unstaging_a_path_that_is_a_directory_in_head_and_not_in_the_index_is_refused() {
    let (_temp, work) = temp();
    init(&work);
    write(&work, "d/x", b"x\n");
    stage(&work, &["d/x"]);
    commit(&work, "first");
    assert_eq!(
        prepare(&work, &work, &unstage_request(&["d"])),
        Err(GitWriteError::PathRefused)
    );
}

// ---- tree limits --------------------------------------------------------

fn dummy_id(work: &Path) -> ObjectId {
    open_repo(work).write_blob(b"x").expect("blob").detach()
}

/// `count` one-file directories.
fn directories(count: usize, id: ObjectId) -> std::collections::BTreeMap<Vec<u8>, tree::Flat> {
    (0..count)
        .map(|n| {
            (
                format!("d{n:06}/f").into_bytes(),
                tree::Flat {
                    mode: Mode::FILE,
                    id,
                },
            )
        })
        .collect()
}

/// The root counts as a tree: `MAX_TREES - 1` directories are the largest
/// accepted (the id is computed; writing 100,000 objects would take over a
/// minute, so `flatten`'s reading of such a tree is covered by the leaf test
/// and by `flatten`'s own `trees >= MAX_TREES` bound), and one more is refused
/// before any object is written.
#[test]
fn the_largest_tree_count_flatten_reads_is_accepted_and_one_more_is_not() {
    let (_temp, work) = temp();
    init(&work);
    let id = dummy_id(&work);
    let repo = open_repo(&work);

    let accepted = directories(MAX_TREES - 1, id);
    root_tree(&repo, &accepted, false).expect("computed");
    assert_eq!(object_files(&work), 1, "computing wrote an object");

    let before = object_files(&work);
    let over = directories(MAX_TREES, id);
    assert_eq!(root_tree(&repo, &over, true), Err(GitWriteError::TooLarge));
    assert_eq!(root_tree(&repo, &over, false), Err(GitWriteError::TooLarge));
    assert_eq!(object_files(&work), before, "an object was written");
}

#[test]
fn the_largest_entry_count_flatten_reads_is_written_and_one_more_is_not() {
    let (_temp, work) = temp();
    init(&work);
    let id = dummy_id(&work);
    let repo = open_repo(&work);
    let files = |count: usize| -> std::collections::BTreeMap<Vec<u8>, tree::Flat> {
        (0..count)
            .map(|n| {
                (
                    format!("f{n:06}").into_bytes(),
                    tree::Flat {
                        mode: Mode::FILE,
                        id,
                    },
                )
            })
            .collect()
    };

    let written = root_tree(&repo, &files(MAX_ENTRIES), true).expect("written");
    assert_eq!(flatten(&repo, written).expect("flatten").len(), MAX_ENTRIES);

    let before = object_files(&work);
    let over = files(MAX_ENTRIES + 1);
    assert_eq!(root_tree(&repo, &over, true), Err(GitWriteError::TooLarge));
    assert_eq!(object_files(&work), before, "an object was written");
}

// ---- configuration lookups ----------------------------------------------

/// A repository whose `config.worktree` is read.
fn with_worktree_config(main: &str, worktree: &str) -> (tempfile::TempDir, PathBuf) {
    let (temp, work) = temp();
    init(&work);
    append_config(&work, "[extensions]\n\tworktreeConfig = true\n");
    append_config(&work, main);
    fs::write(work.join(".git/config.worktree"), worktree).expect("worktree config");
    (temp, work)
}

fn autocrlf_override(work: &Path) -> Option<String> {
    open(work, work)
        .expect("open")
        .settings
        .overrides()
        .into_iter()
        .find(|line| line.starts_with("core.autocrlf="))
}

#[test]
fn a_bare_autocrlf_key_in_the_worktree_file_is_true_and_wins() {
    let (_temp, work) =
        with_worktree_config("[core]\n\tautocrlf = input\n", "[core]\n\tautocrlf\n");
    assert_eq!(
        autocrlf_override(&work).as_deref(),
        Some("core.autocrlf=true")
    );
}

#[test]
fn the_first_file_that_sets_autocrlf_wins() {
    let (_temp, work) = with_worktree_config(
        "[core]\n\tautocrlf = true\n",
        "[core]\n\tautocrlf = input\n",
    );
    assert_eq!(
        autocrlf_override(&work).as_deref(),
        Some("core.autocrlf=input")
    );
    let (_temp, work) =
        with_worktree_config("[core]\n\tautocrlf = input\n", "[core]\n\tautocrlf = off\n");
    assert_eq!(
        autocrlf_override(&work).as_deref(),
        Some("core.autocrlf=false")
    );
    // A worktree file without the key leaves the main file's value, which may
    // itself be a bare key or `input`.
    let (_temp, work) = with_worktree_config("[core]\n\tautocrlf\n", "[core]\n\tfilemode = true\n");
    assert_eq!(
        autocrlf_override(&work).as_deref(),
        Some("core.autocrlf=true")
    );
    let (_temp, work) = with_worktree_config("[core]\n\tautocrlf = INPUT\n", "");
    assert_eq!(
        autocrlf_override(&work).as_deref(),
        Some("core.autocrlf=input")
    );
}

#[test]
fn an_unset_autocrlf_adds_no_override_and_a_bad_value_is_unreadable() {
    let (_temp, work) = with_worktree_config("", "");
    assert_eq!(autocrlf_override(&work), None);
    let (_temp, work) = with_worktree_config("[core]\n\tautocrlf = maybe\n", "");
    assert_eq!(open(&work, &work).err(), Some(GitWriteError::Unreadable));
}

// ---- sparse checkout ---------------------------------------------------

/// Set `flags` on the index entry for `path`, as `git update-index
/// --skip-worktree` does. An extended flag is written only with `EXTENDED`.
fn set_entry_flags(work: &Path, path: &str, flags: Flags) {
    let opened = open(work, work).expect("open");
    let mut loaded = load_index(&opened).expect("load");
    let entry = loaded
        .file
        .entry_mut_by_path_and_stage(path.into(), gix::index::entry::Stage::Unconflicted)
        .expect("entry");
    entry.flags.insert(flags | Flags::EXTENDED);
    write_index(loaded).expect("write");
}

fn entry_flags(work: &Path, path: &str) -> Flags {
    let index = open_repo(work).open_index().expect("index");
    index.entry_by_path(path.into()).expect("entry").flags
}

/// A path outside a sparse checkout has no file on disk. Staging it would
/// record its deletion, so it is refused, as Git's own `add` refuses it.
#[test]
fn a_skip_worktree_path_is_not_staged_as_deleted() {
    let (_temp, work) = with_commit();
    let head = index_entry(&work, "a.txt").expect("entry");
    set_entry_flags(&work, "a.txt", Flags::SKIP_WORKTREE);
    fs::remove_file(work.join("a.txt")).expect("remove");
    assert_eq!(
        prepare_here(&work, &stage_request(&["a.txt"])),
        Err(GitWriteError::PathRefused)
    );
    assert_eq!(index_entry(&work, "a.txt"), Some(head));
}

/// An unstage resets what is staged and keeps how the entry is checked out.
#[test]
fn an_unstage_keeps_skip_worktree_and_assume_valid() {
    let (_temp, work) = with_commit();
    let head = index_entry(&work, "a.txt").expect("entry");
    write(&work, "a.txt", b"changed\n");
    stage(&work, &["a.txt"]);
    assert_ne!(index_entry(&work, "a.txt"), Some(head));
    set_entry_flags(&work, "a.txt", Flags::SKIP_WORKTREE | Flags::ASSUME_VALID);
    run(&work, &unstage_request(&["a.txt"])).expect("unstage");
    assert_eq!(index_entry(&work, "a.txt"), Some(head));
    let flags = entry_flags(&work, "a.txt");
    assert!(flags.contains(Flags::SKIP_WORKTREE), "{flags:?}");
    assert!(flags.contains(Flags::ASSUME_VALID), "{flags:?}");
}
