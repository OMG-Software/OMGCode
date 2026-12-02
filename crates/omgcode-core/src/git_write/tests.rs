use std::fs;
use std::path::{Path, PathBuf};

use gix::index::entry::Mode;

use super::*;
use crate::control::{MAX_GIT_IDENTITY_EMAIL_CHARS, MAX_GIT_IDENTITY_NAME_CHARS};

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

fn identity() -> GitIdentity {
    GitIdentity::new("Test Author", "test@example.invalid").expect("identity")
}

fn write(directory: &Path, name: &str, bytes: &[u8]) {
    let path = directory.join(name);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("parent");
    }
    fs::write(path, bytes).expect("file");
}

fn append_config(directory: &Path, text: &str) {
    let path = directory.join(".git/config");
    let mut current = fs::read_to_string(&path).expect("config");
    current.push_str(text);
    fs::write(path, current).expect("config");
}

fn stage_request(paths: &[&str]) -> GitWriteRequest {
    GitWriteRequest::Stage {
        paths: paths.iter().map(|path| (*path).to_owned()).collect(),
    }
}

fn unstage_request(paths: &[&str]) -> GitWriteRequest {
    GitWriteRequest::Unstage {
        paths: paths.iter().map(|path| (*path).to_owned()).collect(),
    }
}

fn commit_request(message: &str) -> GitWriteRequest {
    GitWriteRequest::Commit {
        message: message.to_owned(),
    }
}

fn create_request(branch: &str, revision: Option<&str>) -> GitWriteRequest {
    GitWriteRequest::BranchCreate {
        branch: branch.to_owned(),
        revision: revision.map(str::to_owned),
    }
}

fn delete_request(branch: &str) -> GitWriteRequest {
    GitWriteRequest::BranchDelete {
        branch: branch.to_owned(),
    }
}

fn prepare_in(directory: &Path, request: &GitWriteRequest) -> Result<Prepared, GitWriteError> {
    prepare(directory, directory, request)
}

fn apply_in(
    directory: &Path,
    request: &GitWriteRequest,
    prepared: &Prepared,
) -> Result<Applied, GitWriteError> {
    apply(
        directory,
        directory,
        request,
        &prepared.expectations,
        Some(&identity()),
    )
}

/// Prepare and apply in one step.
fn run(directory: &Path, request: &GitWriteRequest) -> Result<Applied, GitWriteError> {
    let prepared = prepare_in(directory, request)?;
    apply_in(directory, request, &prepared)
}

fn stage(directory: &Path, paths: &[&str]) -> Applied {
    run(directory, &stage_request(paths)).expect("stage")
}

fn commit(directory: &Path, message: &str) -> String {
    match run(directory, &commit_request(message)).expect("commit") {
        Applied::Commit { commit } => commit,
        other => panic!("not a commit: {other:?}"),
    }
}

/// The stage-0 index entry at `path`: its id and mode.
fn index_entry(directory: &Path, path: &str) -> Option<(gix::ObjectId, Mode)> {
    let repo = open(directory);
    // No index file is an empty index; one that cannot be read is a failure,
    // never an absent entry.
    if !repo
        .index_path()
        .try_exists()
        .expect("the index file can be checked")
    {
        return None;
    }
    let index = repo.open_index().expect("index");
    index
        .entry_by_path_and_stage(
            path.as_bytes().into(),
            gix::index::entry::Stage::Unconflicted,
        )
        .map(|entry| (entry.id, entry.mode))
}

fn open(directory: &Path) -> gix::Repository {
    gix::open_opts(directory, gix::open::Options::isolated()).expect("open")
}

fn blob(directory: &Path, id: gix::ObjectId) -> Vec<u8> {
    open(directory)
        .find_object(id)
        .expect("object")
        .data
        .clone()
}

fn temp() -> (tempfile::TempDir, PathBuf) {
    let temp = tempfile::tempdir().expect("temp");
    let work = temp.path().join("work");
    fs::create_dir(&work).expect("work");
    (temp, work)
}

/// A repository with one commit holding `a.txt`.
fn with_commit() -> (tempfile::TempDir, PathBuf) {
    let (temp, work) = temp();
    init(&work);
    write(&work, "a.txt", b"one\ntwo\n");
    stage(&work, &["a.txt"]);
    commit(&work, "first");
    (temp, work)
}

/// The optional `git` oracle, started with a cleared environment: only what it
/// needs to run, no system or global configuration, and no prompt.
fn oracle() -> std::process::Command {
    let mut command = std::process::Command::new("git");
    command.env_clear();
    for name in ["PATH", "SystemRoot", "TEMP", "TMP"] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    command
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        )
        .env("HOME", std::env::temp_dir())
        .env("GIT_TERMINAL_PROMPT", "0");
    command
}

fn git_available() -> bool {
    oracle()
        .arg("--version")
        .output()
        .is_ok_and(|output| output.status.success())
}

fn git(directory: &Path, args: &[&str]) -> String {
    let output = oracle()
        .arg("-C")
        .arg(directory)
        .args(args)
        .output()
        .expect("git");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// A shell command that writes `marker`. The path is one single-quoted word,
/// with each apostrophe closed, escaped, and reopened.
fn marker_command(marker: &Path) -> String {
    let path = marker.display().to_string().replace('\\', "/");
    format!("echo executed > '{}'", path.replace('\'', "'\\''"))
}

// ---- stage -------------------------------------------------------------

#[test]
fn staging_a_new_a_modified_and_a_deleted_file() {
    let (_temp, work) = with_commit();
    write(&work, "b.txt", b"bee\n");
    let prepared = prepare_in(&work, &stage_request(&["b.txt"])).expect("prepare");
    assert_eq!(
        prepared.review,
        Review::Stage {
            paths: vec![StageReview {
                path: "b.txt".into(),
                change: StageChange::Added,
                size: Some(4),
            }]
        }
    );
    // Prepare wrote nothing.
    assert!(index_entry(&work, "b.txt").is_none());
    apply_in(&work, &stage_request(&["b.txt"]), &prepared).expect("apply");
    let (id, mode) = index_entry(&work, "b.txt").expect("entry");
    assert_eq!(mode, Mode::FILE);
    assert_eq!(blob(&work, id), b"bee\n");

    write(&work, "a.txt", b"one\nTWO\n");
    let prepared = prepare_in(&work, &stage_request(&["a.txt"])).expect("prepare");
    assert!(matches!(
        &prepared.review,
        Review::Stage { paths } if paths.first().map(|item| item.change) == Some(StageChange::Modified)
    ));
    apply_in(&work, &stage_request(&["a.txt"]), &prepared).expect("apply");
    let (id, _) = index_entry(&work, "a.txt").expect("entry");
    assert_eq!(blob(&work, id), b"one\nTWO\n");

    let other_before = index_entry(&work, "b.txt").expect("b.txt entry");
    fs::remove_file(work.join("a.txt")).expect("remove");
    let prepared = prepare_in(&work, &stage_request(&["a.txt"])).expect("prepare");
    assert!(matches!(
        &prepared.review,
        Review::Stage { paths } if paths.first().map(|item| (item.change, item.size)) == Some((StageChange::Removed, None))
    ));
    apply_in(&work, &stage_request(&["a.txt"]), &prepared).expect("apply");
    // The index still exists, so a missing entry means the removal happened.
    assert!(open(&work).index_path().is_file());
    assert!(index_entry(&work, "a.txt").is_none());
    // Removing one path left another's entry exactly as it was.
    assert_eq!(index_entry(&work, "b.txt"), Some(other_before));
}

#[test]
fn staging_an_unchanged_file_reports_unchanged() {
    let (_temp, work) = with_commit();
    let prepared = prepare_in(&work, &stage_request(&["a.txt"])).expect("prepare");
    assert!(matches!(
        &prepared.review,
        Review::Stage { paths } if paths.first().map(|item| item.change) == Some(StageChange::Unchanged)
    ));
}

#[test]
fn a_crlf_file_is_stored_with_lf_when_autocrlf_is_true() {
    let (_temp, work) = temp();
    init(&work);
    append_config(&work, "[core]\n\tautocrlf = true\n");
    write(&work, "a.txt", b"one\r\ntwo\r\n");
    stage(&work, &["a.txt"]);
    let (id, _) = index_entry(&work, "a.txt").expect("entry");
    assert_eq!(blob(&work, id), b"one\ntwo\n");
}

#[test]
fn a_crlf_file_is_stored_as_is_when_autocrlf_is_false() {
    let (_temp, work) = temp();
    init(&work);
    append_config(&work, "[core]\n\tautocrlf = false\n");
    write(&work, "a.txt", b"one\r\ntwo\r\n");
    stage(&work, &["a.txt"]);
    let (id, _) = index_entry(&work, "a.txt").expect("entry");
    assert_eq!(blob(&work, id), b"one\r\ntwo\r\n");
}

#[test]
fn gitattributes_eol_lf_stores_lf() {
    let (_temp, work) = temp();
    init(&work);
    append_config(&work, "[core]\n\tautocrlf = false\n");
    write(&work, ".gitattributes", b"*.txt eol=lf\n");
    write(&work, "a.txt", b"one\r\ntwo\r\n");
    write(&work, "b.bin", b"one\r\ntwo\r\n");
    stage(&work, &["a.txt", "b.bin"]);
    let (id, _) = index_entry(&work, "a.txt").expect("entry");
    assert_eq!(blob(&work, id), b"one\ntwo\n");
    let (id, _) = index_entry(&work, "b.bin").expect("entry");
    assert_eq!(blob(&work, id), b"one\r\ntwo\r\n");
}

#[test]
fn an_included_config_file_is_not_read() {
    let (_temp, work) = temp();
    init(&work);
    append_config(&work, "[include]\n\tpath = more.inc\n");
    fs::write(work.join(".git/more.inc"), "[core]\n\tautocrlf = true\n").expect("include");
    write(&work, "a.txt", b"one\r\ntwo\r\n");
    stage(&work, &["a.txt"]);
    let (id, _) = index_entry(&work, "a.txt").expect("entry");
    assert_eq!(blob(&work, id), b"one\r\ntwo\r\n");
}

#[test]
fn an_oversized_config_file_is_refused() {
    let (_temp, work) = temp();
    init(&work);
    let filler = "# padding\n".repeat(110_000);
    append_config(&work, &filler);
    write(&work, "a.txt", b"x\n");
    assert_eq!(
        prepare_in(&work, &stage_request(&["a.txt"])),
        Err(GitWriteError::TooLarge)
    );
}

#[test]
fn a_worktree_config_is_read_only_when_the_extension_is_on() {
    let (_temp, work) = temp();
    init(&work);
    fs::write(
        work.join(".git/config.worktree"),
        "[core]\n\tautocrlf = true\n",
    )
    .expect("file");
    write(&work, "a.txt", b"one\r\n");
    stage(&work, &["a.txt"]);
    let (id, _) = index_entry(&work, "a.txt").expect("entry");
    assert_eq!(blob(&work, id), b"one\r\n", "no extension, so not read");

    append_config(&work, "[extensions]\n\tworktreeConfig = true\n");
    write(&work, "b.txt", b"one\r\n");
    stage(&work, &["b.txt"]);
    let (id, _) = index_entry(&work, "b.txt").expect("entry");
    assert_eq!(blob(&work, id), b"one\n", "the extension is on");
}

#[test]
fn a_path_with_a_filter_attribute_is_refused() {
    let (_temp, work) = temp();
    init(&work);
    write(
        &work,
        ".gitattributes",
        b"*.bin filter=lfs diff=lfs merge=lfs -text\n*.enc working-tree-encoding=UTF-16\n*.set filter\n*.off -filter\n",
    );
    for name in ["x.bin", "x.enc", "x.set"] {
        write(&work, name, b"data\n");
        assert_eq!(
            prepare_in(&work, &stage_request(&[name])),
            Err(GitWriteError::FilterUnsupported),
            "{name}"
        );
    }
    write(&work, "x.off", b"data\n");
    stage(&work, &["x.off", ".gitattributes"]);
}

#[test]
fn a_filter_macro_is_refused() {
    let (_temp, work) = temp();
    init(&work);
    write(
        &work,
        ".gitattributes",
        b"[attr]lfs filter=lfs diff=lfs merge=lfs -text\n*.bin lfs\n",
    );
    write(&work, "x.bin", b"data\n");
    assert_eq!(
        prepare_in(&work, &stage_request(&["x.bin"])),
        Err(GitWriteError::FilterUnsupported)
    );
}

#[cfg(unix)]
#[test]
fn the_executable_bit_is_recorded_only_when_filemode_is_on() {
    use std::os::unix::fs::PermissionsExt;
    let (_temp, work) = temp();
    init(&work);
    write(&work, "run.sh", b"#!/bin/sh\n");
    fs::set_permissions(work.join("run.sh"), fs::Permissions::from_mode(0o755)).expect("mode");
    stage(&work, &["run.sh"]);
    assert_eq!(
        index_entry(&work, "run.sh").expect("entry").1,
        Mode::FILE_EXECUTABLE
    );

    append_config(&work, "[core]\n\tfilemode = false\n");
    write(&work, "other.sh", b"#!/bin/sh\n");
    fs::set_permissions(work.join("other.sh"), fs::Permissions::from_mode(0o755)).expect("mode");
    stage(&work, &["other.sh"]);
    assert_eq!(index_entry(&work, "other.sh").expect("entry").1, Mode::FILE);
    // An entry that was executable stays so.
    write(&work, "run.sh", b"#!/bin/sh\necho\n");
    fs::set_permissions(work.join("run.sh"), fs::Permissions::from_mode(0o644)).expect("mode");
    stage(&work, &["run.sh"]);
    assert_eq!(
        index_entry(&work, "run.sh").expect("entry").1,
        Mode::FILE_EXECUTABLE
    );
}

#[cfg(unix)]
#[test]
fn a_symbolic_link_is_staged_as_a_link_only_when_symlinks_is_on() {
    let (_temp, work) = temp();
    init(&work);
    std::os::unix::fs::symlink("a.txt", work.join("link")).expect("link");
    stage(&work, &["link"]);
    let (id, mode) = index_entry(&work, "link").expect("entry");
    assert_eq!(mode, Mode::SYMLINK);
    assert_eq!(blob(&work, id), b"a.txt");

    append_config(&work, "[core]\n\tsymlinks = false\n");
    std::os::unix::fs::symlink("b.txt", work.join("link2")).expect("link");
    assert_eq!(
        prepare_in(&work, &stage_request(&["link2"])),
        Err(GitWriteError::PathRefused)
    );
}

#[cfg(unix)]
#[test]
fn a_path_below_a_linked_folder_is_refused() {
    let (temp, work) = temp();
    init(&work);
    let outside = temp.path().join("outside");
    fs::create_dir(&outside).expect("outside");
    fs::write(outside.join("secret.txt"), "secret").expect("secret");
    std::os::unix::fs::symlink(&outside, work.join("dir")).expect("link");
    assert_eq!(
        prepare_in(&work, &stage_request(&["dir/secret.txt"])),
        Err(GitWriteError::PathRefused)
    );
}

#[test]
fn refused_and_invalid_paths() {
    let (_temp, work) = temp();
    init(&work);
    fs::create_dir(work.join("folder")).expect("folder");
    write(&work, "folder/x.txt", b"x\n");
    for (path, expected) in [
        (".git/config", GitWriteError::PathRefused),
        (".GIT/x", GitWriteError::PathRefused),
        (".git", GitWriteError::PathRefused),
        ("sub/.Git/x", GitWriteError::PathRefused),
        (".git./x", GitWriteError::PathRefused),
        ("GIT~1/x", GitWriteError::PathRefused),
        (".OMGCode/x", GitWriteError::PathRefused),
        (".omgcode", GitWriteError::PathRefused),
        ("../x", GitWriteError::InvalidArgument),
        ("a/../b", GitWriteError::InvalidArgument),
        ("/abs", GitWriteError::InvalidArgument),
        ("a\\b", GitWriteError::InvalidArgument),
        ("a//b", GitWriteError::InvalidArgument),
        ("folder/", GitWriteError::InvalidArgument),
        ("", GitWriteError::InvalidArgument),
        ("a\nb", GitWriteError::InvalidArgument),
        // A directory, and a path with nothing at it.
        ("folder", GitWriteError::PathRefused),
        ("missing.txt", GitWriteError::PathRefused),
    ] {
        assert_eq!(
            prepare_in(&work, &stage_request(&[path])),
            Err(expected),
            "{path:?}"
        );
    }
    assert_eq!(
        prepare_in(&work, &stage_request(&[])),
        Err(GitWriteError::InvalidArgument)
    );
    let many: Vec<String> = (0..=MAX_PATHS).map(|index| format!("f{index}")).collect();
    assert_eq!(
        prepare_in(&work, &GitWriteRequest::Stage { paths: many }),
        Err(GitWriteError::InvalidArgument)
    );
    assert_eq!(
        prepare_in(&work, &stage_request(&["folder/x.txt", "folder/x.txt"])),
        Err(GitWriteError::InvalidArgument)
    );
}

#[test]
fn a_gitlink_is_not_staged_or_unstaged() {
    let (_temp, work) = temp();
    let repo = init(&work);
    let commit_id = {
        let tree = repo.empty_tree().id;
        let signature = gix::actor::SignatureRef::from_bytes(b"T <t@e.invalid> 1700000000 +0000")
            .expect("signature");
        repo.commit_as(
            signature,
            signature,
            "refs/heads/other",
            "x",
            tree,
            None::<gix::ObjectId>,
        )
        .expect("commit")
        .detach()
    };
    let mut index = gix::index::State::new(repo.object_hash());
    index.dangerously_push_entry(
        gix::index::entry::Stat::default(),
        commit_id,
        gix::index::entry::Flags::empty(),
        Mode::COMMIT,
        "sub".into(),
    );
    index.sort_entries();
    let mut file = gix::index::File::from_state(index, repo.index_path());
    file.write(gix::index::write::Options::default(), Default::default())
        .expect("write");
    fs::create_dir(work.join("sub")).expect("sub");
    assert_eq!(
        prepare_in(&work, &stage_request(&["sub"])),
        Err(GitWriteError::PathRefused)
    );
    assert_eq!(
        prepare_in(&work, &unstage_request(&["sub"])),
        Err(GitWriteError::PathRefused)
    );
    fs::remove_dir(work.join("sub")).expect("rmdir");
    assert_eq!(
        prepare_in(&work, &stage_request(&["sub"])),
        Err(GitWriteError::PathRefused)
    );
}

#[test]
fn a_file_and_a_folder_with_one_name_are_refused() {
    let (_temp, work) = with_commit();
    // The index has `a.txt`; the worktree now has `a.txt/` holding a file.
    fs::remove_file(work.join("a.txt")).expect("remove");
    write(&work, "a.txt/inner.txt", b"x\n");
    assert_eq!(
        prepare_in(&work, &stage_request(&["a.txt/inner.txt"])),
        Err(GitWriteError::PathRefused)
    );
    // Removing the file first makes room.
    stage(&work, &["a.txt"]);
    stage(&work, &["a.txt/inner.txt"]);
    // And the other way: the index has `a.txt/inner.txt`, the worktree a file.
    fs::remove_dir_all(work.join("a.txt")).expect("remove");
    write(&work, "a.txt", b"file\n");
    assert_eq!(
        prepare_in(&work, &stage_request(&["a.txt"])),
        Err(GitWriteError::PathRefused)
    );
}

#[test]
fn a_file_over_the_limit_is_refused() {
    let (_temp, work) = temp();
    init(&work);
    let size = usize::try_from(MAX_STAGE_FILE_BYTES).expect("size") + 1;
    write(&work, "big.bin", &vec![b'x'; size]);
    assert_eq!(
        prepare_in(&work, &stage_request(&["big.bin"])),
        Err(GitWriteError::TooLarge)
    );
}

#[cfg(unix)]
#[test]
fn a_name_that_differs_only_by_case_is_refused_when_case_is_ignored() {
    let (_temp, work) = temp();
    init(&work);
    append_config(&work, "[core]\n\tignorecase = true\n");
    write(&work, "README", b"x\n");
    stage(&work, &["README"]);
    write(&work, "readme", b"y\n");
    assert_eq!(
        prepare_in(&work, &stage_request(&["readme"])),
        Err(GitWriteError::PathRefused)
    );
}

// ---- unstage -----------------------------------------------------------

#[test]
fn unstaging_resets_an_entry_to_head_or_removes_it() {
    let (_temp, work) = with_commit();
    let head = index_entry(&work, "a.txt").expect("entry");
    write(&work, "a.txt", b"changed\n");
    write(&work, "new.txt", b"new\n");
    stage(&work, &["a.txt", "new.txt"]);
    assert_ne!(index_entry(&work, "a.txt").expect("entry"), head);
    run(&work, &unstage_request(&["a.txt", "new.txt"])).expect("unstage");
    assert_eq!(index_entry(&work, "a.txt").expect("entry"), head);
    assert!(index_entry(&work, "new.txt").is_none());
    // A path in neither is refused.
    assert_eq!(
        prepare_in(&work, &unstage_request(&["new.txt"])),
        Err(GitWriteError::PathRefused)
    );
}

#[test]
fn unstaging_restores_a_staged_removal() {
    let (_temp, work) = with_commit();
    let head = index_entry(&work, "a.txt").expect("entry");
    fs::remove_file(work.join("a.txt")).expect("remove");
    stage(&work, &["a.txt"]);
    assert!(index_entry(&work, "a.txt").is_none());
    run(&work, &unstage_request(&["a.txt"])).expect("unstage");
    assert_eq!(index_entry(&work, "a.txt").expect("entry"), head);
}

#[test]
fn unstaging_on_an_unborn_head_removes_the_entry() {
    let (_temp, work) = temp();
    init(&work);
    write(&work, "a.txt", b"x\n");
    stage(&work, &["a.txt"]);
    run(&work, &unstage_request(&["a.txt"])).expect("unstage");
    assert!(index_entry(&work, "a.txt").is_none());
}

// ---- commit ------------------------------------------------------------

#[test]
fn the_first_commit_on_an_unborn_branch_has_no_parent() {
    let (_temp, work) = temp();
    let repo = init(&work);
    write(&work, "a.txt", b"x\n");
    write(&work, "dir/b.txt", b"y\n");
    stage(&work, &["a.txt", "dir/b.txt"]);
    let prepared = prepare_in(&work, &commit_request("initial\n\nbody")).expect("prepare");
    let Review::Commit {
        parent,
        branch,
        staged,
        staged_count,
        message,
    } = &prepared.review
    else {
        panic!("not a commit review");
    };
    assert_eq!(*parent, None);
    assert_eq!(*branch, format!("refs/heads/{}", repo_branch(&repo)));
    assert_eq!(staged, &vec!["a.txt".to_owned(), "dir/b.txt".to_owned()]);
    assert_eq!(*staged_count, 2);
    assert_eq!(message, "initial\n\nbody");
    let applied = apply_in(&work, &commit_request("initial\n\nbody"), &prepared).expect("apply");
    let Applied::Commit { commit } = applied else {
        panic!("not a commit");
    };
    let repo = open(&work);
    let found = repo
        .find_commit(gix::ObjectId::from_hex(commit.as_bytes()).expect("id"))
        .expect("commit");
    assert_eq!(found.parent_ids().count(), 0);
    let decoded = found.decode().expect("decode");
    assert_eq!(
        decoded.author().expect("author").name.to_string(),
        "Test Author"
    );
    assert_eq!(
        decoded.committer().expect("committer").email.to_string(),
        "test@example.invalid"
    );
    assert_eq!(decoded.message.to_string(), "initial\n\nbody\n");
    assert_eq!(
        repo.head_commit().expect("head").id.to_string(),
        commit,
        "the branch moved"
    );
}

fn repo_branch(repo: &gix::Repository) -> String {
    repo.head()
        .expect("head")
        .referent_name()
        .expect("name")
        .shorten()
        .to_string()
}

#[test]
fn a_commit_moves_the_branch_and_lists_changes_since_the_parent() {
    let (_temp, work) = with_commit();
    write(&work, "a.txt", b"changed\n");
    write(&work, "b.txt", b"b\n");
    stage(&work, &["a.txt", "b.txt"]);
    let prepared = prepare_in(&work, &commit_request("second")).expect("prepare");
    let Review::Commit {
        parent,
        staged,
        staged_count,
        ..
    } = &prepared.review
    else {
        panic!("not a commit review");
    };
    assert!(parent.is_some());
    assert_eq!(staged, &vec!["a.txt".to_owned(), "b.txt".to_owned()]);
    assert_eq!(*staged_count, 2);
    let first = open(&work).head_commit().expect("head").id;
    apply_in(&work, &commit_request("second"), &prepared).expect("apply");
    let repo = open(&work);
    let head = repo.head_commit().expect("head");
    assert_eq!(head.parent_ids().next().map(gix::Id::detach), Some(first));
}

#[test]
fn a_commit_review_lists_at_most_200_names_and_counts_all() {
    let (_temp, work) = temp();
    init(&work);
    let names: Vec<String> = (0..205).map(|index| format!("f{index:03}.txt")).collect();
    for name in &names {
        write(&work, name, b"x\n");
    }
    for chunk in names.chunks(MAX_PATHS) {
        let refs: Vec<&str> = chunk.iter().map(String::as_str).collect();
        stage(&work, &refs);
    }
    let Review::Commit {
        staged,
        staged_count,
        ..
    } = prepare_in(&work, &commit_request("many"))
        .expect("prepare")
        .review
    else {
        panic!("not a commit review");
    };
    assert_eq!(staged.len(), MAX_REVIEW_PATHS);
    assert_eq!(staged_count, 205);
}

#[test]
fn an_empty_commit_is_refused() {
    let (_temp, work) = with_commit();
    assert_eq!(
        prepare_in(&work, &commit_request("again")),
        Err(GitWriteError::NothingToCommit)
    );
    let (_temp, empty) = temp();
    init(&empty);
    assert_eq!(
        prepare_in(&empty, &commit_request("nothing")),
        Err(GitWriteError::NothingToCommit)
    );
}

#[test]
fn a_detached_head_is_refused() {
    let (_temp, work) = with_commit();
    let head = open(&work).head_commit().expect("head").id;
    fs::write(work.join(".git/HEAD"), format!("{head}\n")).expect("head");
    write(&work, "b.txt", b"b\n");
    stage(&work, &["b.txt"]);
    assert_eq!(
        prepare_in(&work, &commit_request("detached")),
        Err(GitWriteError::DetachedHead)
    );
}

#[test]
fn a_branch_can_start_at_a_detached_head() {
    let (_temp, work) = with_commit();
    let head = open(&work).head_commit().expect("head").id;
    fs::write(work.join(".git/HEAD"), format!("{head}\n")).expect("head");
    let applied = run(&work, &create_request("from-detached", None)).expect("create");
    assert_eq!(
        applied,
        Applied::Branch {
            reference: "refs/heads/from-detached".into(),
            id: head.to_string(),
        }
    );
}

#[test]
fn an_index_with_an_unmerged_path_is_refused() {
    let (_temp, work) = with_commit();
    let repo = open(&work);
    let mut state = repo.open_index().expect("index");
    let (id, mode) = index_entry(&work, "a.txt").expect("entry");
    // Stage 2 entry for a path of its own.
    state.dangerously_push_entry(
        gix::index::entry::Stat::default(),
        id,
        gix::index::entry::Flags::from_bits_retain(2 << 12),
        mode,
        "conflict.txt".into(),
    );
    state.sort_entries();
    state
        .write(gix::index::write::Options::default(), Default::default())
        .expect("write");
    assert_eq!(
        prepare_in(&work, &commit_request("conflict")),
        Err(GitWriteError::ConflictedIndex)
    );
    write(&work, "conflict.txt", b"resolved\n");
    assert_eq!(
        prepare_in(&work, &stage_request(&["conflict.txt"])),
        Err(GitWriteError::ConflictedIndex)
    );
    assert_eq!(
        prepare_in(&work, &unstage_request(&["conflict.txt"])),
        Err(GitWriteError::ConflictedIndex)
    );
    // Another path can still be staged.
    write(&work, "other.txt", b"other\n");
    let applied = stage(&work, &["other.txt"]);
    assert_eq!(applied, Applied::Index { index_tree: None });
}

#[test]
fn a_commit_message_is_checked() {
    let (_temp, work) = with_commit();
    for message in [
        "",
        "   \n",
        "a\0b",
        "a\u{1b}[31m",
        &"x".repeat(MAX_MESSAGE_CHARS + 1),
    ] {
        assert_eq!(
            prepare_in(&work, &commit_request(message)),
            Err(GitWriteError::InvalidArgument),
            "{message:?}"
        );
    }
    write(&work, "b.txt", b"b\n");
    stage(&work, &["b.txt"]);
    prepare_in(&work, &commit_request(&"x".repeat(MAX_MESSAGE_CHARS))).expect("longest");
}

// ---- branches ----------------------------------------------------------

#[test]
fn branches_are_created_and_deleted() {
    let (_temp, work) = with_commit();
    let head = open(&work).head_commit().expect("head").id.to_string();
    let prepared = prepare_in(&work, &create_request("feature/one", None)).expect("prepare");
    assert_eq!(
        prepared.review,
        Review::BranchCreate {
            branch: "refs/heads/feature/one".into(),
            target: head.clone(),
        }
    );
    let applied = apply_in(&work, &create_request("feature/one", None), &prepared).expect("apply");
    assert_eq!(
        applied,
        Applied::Branch {
            reference: "refs/heads/feature/one".into(),
            id: head.clone(),
        }
    );
    let repo = open(&work);
    let reference = repo.find_reference("refs/heads/feature/one").expect("ref");
    assert_eq!(reference.id().to_string(), head);

    assert_eq!(
        prepare_in(&work, &create_request("feature/one", None)),
        Err(GitWriteError::BranchExists)
    );
    // A directory and file clash.
    assert_eq!(
        prepare_in(&work, &create_request("feature", None)),
        Err(GitWriteError::BranchExists)
    );
    assert_eq!(
        prepare_in(&work, &create_request("feature/one/two", None)),
        Err(GitWriteError::BranchExists)
    );

    let deleted = run(&work, &delete_request("feature/one")).expect("delete");
    assert_eq!(
        deleted,
        Applied::Branch {
            reference: "refs/heads/feature/one".into(),
            id: head,
        }
    );
    assert!(
        open(&work)
            .try_find_reference("refs/heads/feature/one")
            .expect("lookup")
            .is_none()
    );
}

#[test]
fn a_branch_can_start_at_a_revision() {
    let (_temp, work) = with_commit();
    let first = open(&work).head_commit().expect("head").id.to_string();
    write(&work, "b.txt", b"b\n");
    stage(&work, &["b.txt"]);
    commit(&work, "second");
    let applied = run(&work, &create_request("old", Some(&first))).expect("create");
    assert_eq!(
        applied,
        Applied::Branch {
            reference: "refs/heads/old".into(),
            id: first.clone(),
        }
    );
    run(&work, &create_request("older", Some("old"))).expect("by name");
    assert_eq!(
        prepare_in(&work, &create_request("bad", Some("no-such-revision"))),
        Err(GitWriteError::UnknownRevision)
    );
    assert_eq!(
        prepare_in(&work, &create_request("bad", Some("-x"))),
        Err(GitWriteError::InvalidArgument)
    );
}

#[test]
fn a_branch_from_an_unborn_head_is_refused() {
    let (_temp, work) = temp();
    init(&work);
    assert_eq!(
        prepare_in(&work, &create_request("x", None)),
        Err(GitWriteError::UnbornHead)
    );
}

#[test]
fn branch_names_are_checked() {
    let (_temp, work) = with_commit();
    for name in [
        "",
        "-x",
        "HEAD",
        "a..b",
        "a b",
        "a~b",
        "a^b",
        "a:b",
        "a?b",
        "a*b",
        "a[b",
        "a\\b",
        "a//b",
        "a/",
        "/a",
        ".a",
        "a.",
        "a.lock",
        "a@{b",
        "@",
        "con",
        "x/aux.txt",
        "lpt1",
        "a\nb",
    ] {
        assert_eq!(
            prepare_in(&work, &create_request(name, None)),
            Err(GitWriteError::InvalidArgument),
            "{name:?}"
        );
    }
    assert_eq!(
        prepare_in(
            &work,
            &create_request(&"x".repeat(MAX_BRANCH_BYTES + 1), None)
        ),
        Err(GitWriteError::InvalidArgument)
    );
}

#[test]
fn deleting_the_checked_out_branch_is_refused() {
    let (_temp, work) = with_commit();
    let branch = repo_branch(&open(&work));
    assert_eq!(
        prepare_in(&work, &delete_request(&branch)),
        Err(GitWriteError::BranchCheckedOut)
    );
    assert_eq!(
        prepare_in(&work, &delete_request("missing")),
        Err(GitWriteError::BranchMissing)
    );
}

#[test]
fn deleting_a_branch_checked_out_in_a_linked_worktree_is_refused() {
    let (_temp, work) = with_commit();
    run(&work, &create_request("elsewhere", None)).expect("create");
    let admin = work.join(".git/worktrees/other");
    fs::create_dir_all(&admin).expect("admin");
    fs::write(admin.join("HEAD"), "ref: refs/heads/elsewhere\n").expect("head");
    assert_eq!(
        prepare_in(&work, &delete_request("elsewhere")),
        Err(GitWriteError::BranchCheckedOut)
    );
}

#[test]
fn deleting_an_unmerged_branch_is_refused() {
    let (_temp, work) = with_commit();
    let repo = open(&work);
    let first = repo.head_commit().expect("head");
    let tree = first.tree_id().expect("tree").detach();
    let signature = gix::actor::SignatureRef::from_bytes(b"T <t@e.invalid> 1700000000 +0000")
        .expect("signature");
    repo.commit_as(
        signature,
        signature,
        "refs/heads/ahead",
        "ahead",
        tree,
        [first.id],
    )
    .expect("commit");
    assert_eq!(
        prepare_in(&work, &delete_request("ahead")),
        Err(GitWriteError::BranchNotMerged)
    );
}

// ---- Changed -----------------------------------------------------------

#[test]
fn a_stage_that_changed_since_prepare_is_refused() {
    let (_temp, work) = with_commit();
    write(&work, "b.txt", b"one\n");
    let request = stage_request(&["b.txt"]);
    let prepared = prepare_in(&work, &request).expect("prepare");
    write(&work, "b.txt", b"two\n");
    assert_eq!(
        apply_in(&work, &request, &prepared),
        Err(GitWriteError::Changed)
    );
    assert!(index_entry(&work, "b.txt").is_none(), "nothing was staged");

    // The index entry changed.
    write(&work, "b.txt", b"one\n");
    let prepared = prepare_in(&work, &request).expect("prepare");
    write(&work, "other.txt", b"o\n");
    write(&work, "b.txt", b"mid\n");
    stage(&work, &["b.txt"]);
    write(&work, "b.txt", b"one\n");
    assert_eq!(
        apply_in(&work, &request, &prepared),
        Err(GitWriteError::Changed)
    );

    // The executable bit is part of what was reviewed.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        write(&work, "c.txt", b"c\n");
        let request = stage_request(&["c.txt"]);
        let prepared = prepare_in(&work, &request).expect("prepare");
        fs::set_permissions(work.join("c.txt"), fs::Permissions::from_mode(0o755)).expect("mode");
        assert_eq!(
            apply_in(&work, &request, &prepared),
            Err(GitWriteError::Changed)
        );
    }
}

#[test]
fn a_removal_that_became_a_file_is_refused() {
    let (_temp, work) = with_commit();
    fs::remove_file(work.join("a.txt")).expect("remove");
    let request = stage_request(&["a.txt"]);
    let prepared = prepare_in(&work, &request).expect("prepare");
    write(&work, "a.txt", b"back\n");
    assert_eq!(
        apply_in(&work, &request, &prepared),
        Err(GitWriteError::Changed)
    );
}

#[test]
fn an_unstage_that_changed_since_prepare_is_refused() {
    let (_temp, work) = with_commit();
    write(&work, "a.txt", b"one\n");
    stage(&work, &["a.txt"]);
    let request = unstage_request(&["a.txt"]);
    let prepared = prepare_in(&work, &request).expect("prepare");
    write(&work, "a.txt", b"two\n");
    stage(&work, &["a.txt"]);
    assert_eq!(
        apply_in(&work, &request, &prepared),
        Err(GitWriteError::Changed)
    );
}

#[test]
fn a_commit_that_changed_since_prepare_is_refused() {
    let (_temp, work) = with_commit();
    write(&work, "b.txt", b"b\n");
    stage(&work, &["b.txt"]);
    let request = commit_request("second");
    let prepared = prepare_in(&work, &request).expect("prepare");

    // More staged.
    write(&work, "c.txt", b"c\n");
    stage(&work, &["c.txt"]);
    assert_eq!(
        apply_in(&work, &request, &prepared),
        Err(GitWriteError::Changed)
    );
    // HEAD moved.
    let prepared = prepare_in(&work, &request).expect("prepare");
    commit(&work, "someone else");
    write(&work, "d.txt", b"d\n");
    stage(&work, &["d.txt"]);
    assert_eq!(
        apply_in(&work, &request, &prepared),
        Err(GitWriteError::Changed)
    );
}

#[test]
fn a_branch_change_since_prepare_is_refused() {
    let (_temp, work) = with_commit();
    let request = create_request("topic", None);
    let prepared = prepare_in(&work, &request).expect("prepare");
    write(&work, "b.txt", b"b\n");
    stage(&work, &["b.txt"]);
    commit(&work, "moves head");
    assert_eq!(
        apply_in(&work, &request, &prepared),
        Err(GitWriteError::Changed)
    );
    // The name was taken after prepare.
    let prepared = prepare_in(&work, &request).expect("prepare");
    run(&work, &request).expect("create");
    assert_eq!(
        apply_in(&work, &request, &prepared),
        Err(GitWriteError::BranchExists)
    );

    // A delete whose branch moved.
    let delete = delete_request("topic");
    let prepared = prepare_in(&work, &delete).expect("prepare");
    let repo = open(&work);
    let head = repo.head_commit().expect("head");
    let signature = gix::actor::SignatureRef::from_bytes(b"T <t@e.invalid> 1700000000 +0000")
        .expect("signature");
    repo.commit_as(
        signature,
        signature,
        "refs/heads/topic",
        "moved",
        head.tree_id().expect("tree").detach(),
        [head.id],
    )
    .expect("commit");
    assert_eq!(
        apply_in(&work, &delete, &prepared),
        Err(GitWriteError::Changed)
    );
}

#[test]
fn expectations_of_another_operation_are_refused() {
    let (_temp, work) = with_commit();
    let prepared = prepare_in(&work, &create_request("topic", None)).expect("prepare");
    assert_eq!(
        apply_in(&work, &delete_request("topic"), &prepared),
        Err(GitWriteError::Changed)
    );
    let stage_prepared = {
        write(&work, "b.txt", b"b\n");
        prepare_in(&work, &stage_request(&["b.txt"])).expect("prepare")
    };
    assert_eq!(
        apply_in(&work, &stage_request(&["b.txt", "a.txt"]), &stage_prepared),
        Err(GitWriteError::Changed)
    );
    // No identity: commit, create, and delete need one.
    assert_eq!(
        apply(
            &work,
            &work,
            &create_request("topic", None),
            &prepared.expectations,
            None
        ),
        Err(GitWriteError::IdentityMissing)
    );
}

// ---- locks -------------------------------------------------------------

#[test]
fn a_held_index_lock_fails_without_waiting() {
    let (_temp, work) = with_commit();
    write(&work, "b.txt", b"b\n");
    let request = stage_request(&["b.txt"]);
    let prepared = prepare_in(&work, &request).expect("prepare");
    fs::write(work.join(".git/index.lock"), "").expect("lock");
    let started = std::time::Instant::now();
    assert_eq!(
        apply_in(&work, &request, &prepared),
        Err(GitWriteError::Locked)
    );
    assert!(
        started.elapsed() < std::time::Duration::from_secs(5),
        "waited"
    );
    fs::remove_file(work.join(".git/index.lock")).expect("unlock");
    assert!(index_entry(&work, "b.txt").is_none());
    apply_in(&work, &request, &prepared).expect("after the lock is gone");
}

#[test]
fn a_held_reference_lock_fails_without_waiting() {
    let (_temp, work) = with_commit();
    let request = create_request("topic", None);
    let prepared = prepare_in(&work, &request).expect("prepare");
    fs::write(work.join(".git/refs/heads/topic.lock"), "").expect("lock");
    assert_eq!(
        apply_in(&work, &request, &prepared),
        Err(GitWriteError::Locked)
    );
    fs::remove_file(work.join(".git/refs/heads/topic.lock")).expect("unlock");

    write(&work, "b.txt", b"b\n");
    stage(&work, &["b.txt"]);
    let request = commit_request("second");
    let prepared = prepare_in(&work, &request).expect("prepare");
    let branch = repo_branch(&open(&work));
    let lock = work.join(format!(".git/refs/heads/{branch}.lock"));
    fs::write(&lock, "").expect("lock");
    assert_eq!(
        apply_in(&work, &request, &prepared),
        Err(GitWriteError::Locked)
    );
}

// ---- no program runs ---------------------------------------------------

#[test]
fn no_hook_and_no_filter_runs_for_any_operation() {
    let (temp, work) = with_commit();
    // An apostrophe in the folder name must not break the command's quoting.
    let marker_folder = temp.path().join("it's here");
    fs::create_dir(&marker_folder).expect("marker folder");
    let marker = marker_folder.join("marker-executed");
    let command = marker_command(&marker);
    let hooks = temp.path().join("hooks");
    fs::create_dir(&hooks).expect("hooks");
    for folder in [hooks.clone(), work.join(".git/hooks")] {
        fs::create_dir_all(&folder).expect("hook folder");
        for name in [
            "pre-commit",
            "prepare-commit-msg",
            "commit-msg",
            "post-commit",
            "post-checkout",
            "post-index-change",
            "reference-transaction",
            "fsmonitor-watchman",
            "pre-auto-gc",
        ] {
            let hook = folder.join(name);
            fs::write(&hook, format!("#!/bin/sh\n{command}\n")).expect("hook");
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).expect("mode");
            }
        }
    }
    // In a configuration value a backslash starts an escape, so each is doubled.
    let command = command.replace('\\', "\\\\");
    append_config(
        &work,
        &format!(
            "[filter \"evil\"]\n\tclean = {command}\n\tsmudge = {command}\n\tprocess = {command}\n\trequired = true\n\
             [core]\n\tfsmonitor = {command}\n\thooksPath = {hooks}\n\
             [gpg]\n\tprogram = {command}\n[commit]\n\tgpgsign = true\n",
            hooks = hooks.display().to_string().replace('\\', "/"),
        ),
    );
    // Positive control: with Git itself, the same hook writes the marker. An
    // absent marker below then means the engine ran nothing, not that the
    // fixture could not write it.
    if git_available() {
        git(&work, &["hook", "run", "--ignore-missing", "pre-commit"]);
        assert!(marker.exists(), "the fixture cannot write its marker");
        fs::remove_file(&marker).expect("reset marker");
    } else {
        eprintln!("skipped the positive control: git is not available");
    }
    // The filter driver is configured, but no path names it.
    write(&work, "b.txt", b"b\n");
    stage(&work, &["b.txt"]);
    commit(&work, "with hooks around");
    run(&work, &create_request("topic", None)).expect("create");
    write(&work, "c.txt", b"c\n");
    stage(&work, &["c.txt"]);
    run(&work, &unstage_request(&["c.txt"])).expect("unstage");
    run(&work, &delete_request("topic")).expect("delete");
    // A path that names the driver is refused before anything runs.
    write(&work, ".gitattributes", b"*.evil filter=evil\n");
    write(&work, "x.evil", b"x\n");
    assert_eq!(
        prepare_in(&work, &stage_request(&["x.evil"])),
        Err(GitWriteError::FilterUnsupported)
    );
    assert!(!marker.exists(), "a configured command ran");
}

// ---- identity and requests ----------------------------------------------

#[test]
fn identities_are_checked() {
    assert!(GitIdentity::new("A", "a@b").is_ok());
    for (name, email) in [
        ("", "a@b.c"),
        ("A", "ab"),
        ("<A>", "a@b.c"),
        ("A", "a<@b.c"),
        ("A\nB", "a@b.c"),
        ("A", "a@b.c\0"),
        (&"n".repeat(MAX_GIT_IDENTITY_NAME_CHARS + 1), "a@b.c"),
        ("A", &"e".repeat(MAX_GIT_IDENTITY_EMAIL_CHARS + 1)),
        ("   ", "a@b.c"),
        (" A", "a@b.c"),
    ] {
        assert!(GitIdentity::new(name, email).is_err(), "{name:?} {email:?}");
    }
    assert!(GitIdentity::new(&"n".repeat(MAX_GIT_IDENTITY_NAME_CHARS), "a@b.c").is_ok());
    let parsed: Result<GitIdentity, _> = serde_json::from_str(r#"{"name":"A<","email":"a@b.c"}"#);
    assert!(parsed.is_err(), "deserializing checks too");
    let parsed: Result<GitIdentity, _> =
        serde_json::from_str(r#"{"name":"A","email":"a@b.c","extra":1}"#);
    assert!(parsed.is_err());
}

#[test]
fn requests_round_trip_and_refuse_unknown_fields() {
    for request in [
        stage_request(&["a", "b/c"]),
        unstage_request(&["a"]),
        commit_request("m"),
        create_request("b", Some("HEAD~1")),
        create_request("b", None),
        delete_request("b"),
    ] {
        let text = serde_json::to_string(&request).expect("encode");
        let back: GitWriteRequest = serde_json::from_str(&text).expect("decode");
        assert_eq!(back, request);
    }
    assert!(
        serde_json::from_str::<GitWriteRequest>(r#"{"operation":"stage","paths":["a"],"x":1}"#)
            .is_err()
    );
    assert!(
        serde_json::from_str::<GitWriteRequest>(r#"{"operation":"reset","paths":["a"]}"#).is_err()
    );
}

#[test]
fn error_codes_are_stable() {
    assert_eq!(GitWriteError::Changed.code(), "git_changed");
    assert_eq!(GitWriteError::Locked.code(), "git_locked");
    assert_eq!(
        GitWriteError::FilterUnsupported.code(),
        "git_filter_unsupported"
    );
    let text = serde_json::to_string(&GitWriteError::BranchNotMerged).expect("encode");
    assert_eq!(text, "\"git_branch_not_merged\"");
    let back: GitWriteError = serde_json::from_str(&text).expect("decode");
    assert_eq!(back, GitWriteError::BranchNotMerged);
}

#[test]
fn a_folder_that_is_not_a_repository_is_refused() {
    let (_temp, work) = temp();
    assert_eq!(
        prepare_in(&work, &stage_request(&["a"])),
        Err(GitWriteError::NotRepository)
    );
}

// ---- agreement with Git -------------------------------------------------

#[test]
fn git_accepts_what_the_engine_wrote() {
    if !git_available() {
        eprintln!("skipped: git is not available");
        return;
    }
    let (_temp, work) = temp();
    init(&work);
    append_config(&work, "[core]\n\tautocrlf = false\n");
    write(&work, "a.txt", b"one\n");
    write(&work, "dir/sub/b.txt", b"two\n");
    write(&work, "dir/a-b.txt", b"three\n");
    write(&work, "dir.txt", b"four\n");
    let Applied::Index { index_tree } =
        stage(&work, &["a.txt", "dir/sub/b.txt", "dir/a-b.txt", "dir.txt"])
    else {
        panic!("not an index write");
    };
    let git_tree = git(&work, &["write-tree"]);
    assert_eq!(index_tree.expect("tree"), git_tree.trim());
    let commit_id = commit(&work, "subject line\n\nbody");
    git(&work, &["fsck", "--strict", "--no-dangling"]);
    let log = git(&work, &["log", "-1", "--format=%an|%ae|%cn|%ce|%s|%H"]);
    assert_eq!(
        log.trim(),
        format!(
            "Test Author|test@example.invalid|Test Author|test@example.invalid|subject line|{commit_id}"
        )
    );
    assert!(git(&work, &["status", "--porcelain"]).trim().is_empty());
    run(&work, &create_request("topic", None)).expect("create");
    assert!(git(&work, &["branch", "--list", "topic"]).contains("topic"));
    run(&work, &delete_request("topic")).expect("delete");
    assert!(git(&work, &["branch", "--list", "topic"]).trim().is_empty());
}

// ---- review findings ------------------------------------------------------

/// Add one entry to the index file, whatever its stage or flags.
fn push_entry(
    directory: &Path,
    path: &str,
    id: gix::ObjectId,
    mode: Mode,
    flags: gix::index::entry::Flags,
) {
    let repo = open(directory);
    let mut state = repo.open_index().expect("index");
    state.dangerously_push_entry(
        gix::index::entry::Stat::default(),
        id,
        flags,
        mode,
        path.into(),
    );
    state.sort_entries();
    state
        .write(gix::index::write::Options::default(), Default::default())
        .expect("write");
}

/// How many index entries (of any stage) have exactly `path`.
fn entries_named(directory: &Path, path: &str) -> usize {
    let repo = open(directory);
    let index = repo.open_index().expect("index");
    index
        .entries()
        .iter()
        .filter(|entry| entry.path(&index) == path.as_bytes())
        .count()
}

#[test]
fn a_commit_or_a_branch_change_without_an_identity_reports_it_missing() {
    let (_temp, work) = with_commit();
    // Stage and unstage need no identity.
    write(&work, "b.txt", b"b\n");
    let request = stage_request(&["b.txt"]);
    let prepared = prepare_in(&work, &request).expect("prepare");
    apply(&work, &work, &request, &prepared.expectations, None).expect("stage needs none");

    let request = commit_request("second");
    let prepared = prepare_in(&work, &request).expect("prepare");
    assert_eq!(
        apply(&work, &work, &request, &prepared.expectations, None),
        Err(GitWriteError::IdentityMissing)
    );
    // Unstage needs none either, and the refused commit left the index alone.
    assert!(index_entry(&work, "b.txt").is_some());
    let request = unstage_request(&["b.txt"]);
    let prepared = prepare_in(&work, &request).expect("prepare");
    apply(&work, &work, &request, &prepared.expectations, None).expect("unstage needs none");
    assert!(index_entry(&work, "b.txt").is_none());
    let request = create_request("topic", None);
    let prepared = prepare_in(&work, &request).expect("prepare");
    assert_eq!(
        apply(&work, &work, &request, &prepared.expectations, None),
        Err(GitWriteError::IdentityMissing)
    );
    run(&work, &request).expect("create");
    let request = delete_request("topic");
    let prepared = prepare_in(&work, &request).expect("prepare");
    assert_eq!(
        apply(&work, &work, &request, &prepared.expectations, None),
        Err(GitWriteError::IdentityMissing)
    );
    assert!(
        open(&work)
            .try_find_reference("refs/heads/topic")
            .expect("find")
            .is_some()
    );
}

#[test]
fn more_linked_worktrees_than_are_scanned_refuse_a_branch_delete() {
    let (_temp, work) = with_commit();
    run(&work, &create_request("elsewhere", None)).expect("create");
    let admin = |number: usize| work.join(format!(".git/worktrees/w{number}"));
    for number in 0..branch::MAX_WORKTREES {
        fs::create_dir_all(admin(number)).expect("admin");
        fs::write(admin(number).join("HEAD"), "ref: refs/heads/other\n").expect("head");
    }
    // Exactly the limit is scanned in full and finds nothing.
    prepare_in(&work, &delete_request("elsewhere")).expect("within the limit");
    // One more is never skipped as if the branch were free.
    let extra = admin(branch::MAX_WORKTREES);
    fs::create_dir_all(&extra).expect("admin");
    fs::write(extra.join("HEAD"), "ref: refs/heads/elsewhere\n").expect("head");
    assert_eq!(
        prepare_in(&work, &delete_request("elsewhere")),
        Err(GitWriteError::TooLarge)
    );
}

#[cfg(unix)]
#[test]
fn an_unreadable_linked_worktree_head_refuses_a_branch_delete() {
    let (_temp, work) = with_commit();
    run(&work, &create_request("elsewhere", None)).expect("create");
    // A file where the worktree's folder should be: its `HEAD` cannot be
    // looked at, which is not the same as having none.
    fs::create_dir_all(work.join(".git/worktrees")).expect("worktrees");
    fs::write(work.join(".git/worktrees/other"), "x").expect("file");
    assert_eq!(
        prepare_in(&work, &delete_request("elsewhere")),
        Err(GitWriteError::Unreadable)
    );
}

#[test]
fn a_branch_is_deleted_from_a_detached_head_by_its_commit() {
    let (_temp, work) = with_commit();
    let first = open(&work).head_commit().expect("head").id;
    run(&work, &create_request("merged", None)).expect("create");
    write(&work, "b.txt", b"b\n");
    stage(&work, &["b.txt"]);
    commit(&work, "second");
    run(&work, &create_request("ahead", None)).expect("create");
    fs::write(work.join(".git/HEAD"), format!("{first}\n")).expect("detach");
    // Reachable from the detached commit.
    let applied = run(&work, &delete_request("merged")).expect("delete");
    assert_eq!(
        applied,
        Applied::Branch {
            reference: "refs/heads/merged".into(),
            id: first.to_string(),
        }
    );
    // Not reachable from it.
    assert_eq!(
        prepare_in(&work, &delete_request("ahead")),
        Err(GitWriteError::BranchNotMerged)
    );
    // A commit still needs a branch.
    assert_eq!(
        prepare_in(&work, &commit_request("detached")),
        Err(GitWriteError::DetachedHead)
    );
}

#[test]
fn a_file_is_read_only_up_to_the_remaining_budget() {
    let (_temp, work) = temp();
    write(&work, "f.bin", b"0123456789");
    write(&work, "empty.bin", b"");
    let path = work.join("f.bin");
    let (bytes, ..) = stage::read_file(&path, 10).expect("a file that fits exactly");
    assert_eq!(bytes, b"0123456789");
    assert_eq!(
        stage::read_file(&path, 9).map(|_| ()),
        Err(GitWriteError::TooLarge)
    );
    assert_eq!(
        stage::read_file(&path, 0).map(|_| ()),
        Err(GitWriteError::TooLarge)
    );
    stage::read_file(&work.join("empty.bin"), 0).expect("an empty file needs no budget");
}

#[test]
fn a_stat_is_kept_only_when_the_file_did_not_change_while_it_was_read() {
    use gix::index::entry::Stat;
    let one = Stat {
        size: 1,
        ..Stat::default()
    };
    let two = Stat {
        size: 2,
        ..Stat::default()
    };
    assert_eq!(stage::settled_stat(Some(one), Some(one), 1, 1), Some(one));
    assert_eq!(stage::settled_stat(Some(one), Some(two), 1, 1), None);
    assert_eq!(stage::settled_stat(Some(one), Some(one), 2, 1), None);
    assert_eq!(stage::settled_stat(None, Some(one), 1, 1), None);
    assert_eq!(stage::settled_stat(Some(one), None, 1, 1), None);
}

#[test]
fn two_new_names_that_differ_only_by_case_are_refused_together() {
    let (_temp, work) = temp();
    init(&work);
    append_config(&work, "[core]\n\tignorecase = true\n");
    write(&work, "README", b"x\n");
    #[cfg(unix)]
    write(&work, "readme", b"y\n");
    assert_eq!(
        prepare_in(&work, &stage_request(&["README", "readme"])),
        Err(GitWriteError::PathRefused)
    );
    // Apply refuses too, whatever the expectations say, and changes nothing.
    let single = prepare_in(&work, &stage_request(&["README"])).expect("prepare");
    let Expectations::Stage { paths } = single.expectations else {
        panic!("not a stage");
    };
    let mut twice = paths.clone();
    twice.push(StageExpectation {
        path: "readme".into(),
        ..paths[0].clone()
    });
    assert_eq!(
        apply(
            &work,
            &work,
            &stage_request(&["README", "readme"]),
            &Expectations::Stage { paths: twice },
            Some(&identity()),
        ),
        Err(GitWriteError::PathRefused)
    );
    assert!(index_entry(&work, "README").is_none());
    // Each alone is fine.
    stage(&work, &["README"]);
}

#[test]
fn a_new_path_before_an_indexed_one_leaves_one_entry_each() {
    let (_temp, work) = temp();
    init(&work);
    write(&work, "z.txt", b"one\n");
    stage(&work, &["z.txt"]);
    commit(&work, "first");
    write(&work, "z.txt", b"two\n");
    write(&work, "a.txt", b"new\n");
    stage(&work, &["a.txt", "z.txt"]);
    assert_eq!(entries_named(&work, "a.txt"), 1);
    assert_eq!(entries_named(&work, "z.txt"), 1);
    let repo = open(&work);
    assert_eq!(repo.open_index().expect("index").entries().len(), 2);
    let (id, _) = index_entry(&work, "z.txt").expect("entry");
    assert_eq!(blob(&work, id), b"two\n");
}

#[test]
fn an_unrelated_unmerged_path_does_not_hide_a_file_and_folder_clash() {
    let (_temp, work) = with_commit();
    // The index holds `a.txt/inner.txt` and not `a.txt`; `HEAD` holds `a.txt`.
    fs::remove_file(work.join("a.txt")).expect("remove");
    write(&work, "a.txt/inner.txt", b"x\n");
    stage(&work, &["a.txt"]);
    stage(&work, &["a.txt/inner.txt"]);
    let (id, mode) = index_entry(&work, "a.txt/inner.txt").expect("entry");
    push_entry(
        &work,
        "conflict.txt",
        id,
        mode,
        gix::index::entry::Flags::from_bits_retain(2 << 12),
    );

    // Restoring `a.txt` alone would put a file and a folder under one name.
    let request = unstage_request(&["a.txt"]);
    let prepared = prepare_in(&work, &request).expect("prepare");
    assert_eq!(
        apply_in(&work, &request, &prepared),
        Err(GitWriteError::PathRefused)
    );
    assert!(index_entry(&work, "a.txt").is_none());

    // Together with removing the inner file, the final index is valid. An
    // unmerged path remains, so no tree is named.
    let request = unstage_request(&["a.txt", "a.txt/inner.txt"]);
    let prepared = prepare_in(&work, &request).expect("prepare");
    assert_eq!(
        apply_in(&work, &request, &prepared),
        Ok(Applied::Index { index_tree: None })
    );
    assert!(index_entry(&work, "a.txt").is_some());
    assert!(index_entry(&work, "a.txt/inner.txt").is_none());
}

#[test]
fn an_intent_to_add_entry_is_not_committed_but_an_empty_staged_file_is() {
    let (_temp, work) = with_commit();
    write(&work, "empty.txt", b"");
    stage(&work, &["empty.txt"]);
    let empty = gix::ObjectId::empty_blob(open(&work).object_hash());
    push_entry(
        &work,
        "ita.txt",
        empty,
        Mode::FILE,
        gix::index::entry::Flags::INTENT_TO_ADD | gix::index::entry::Flags::EXTENDED,
    );
    // The entry is in the index, and a lookup finds it.
    assert!(index_entry(&work, "ita.txt").is_some());
    prepare_in(&work, &unstage_request(&["ita.txt"])).expect("a physical lookup finds it");

    let prepared = prepare_in(&work, &commit_request("second")).expect("prepare");
    let Review::Commit {
        staged,
        staged_count,
        ..
    } = &prepared.review
    else {
        panic!("not a commit review");
    };
    assert_eq!(staged, &vec!["empty.txt".to_owned()]);
    assert_eq!(*staged_count, 1);
    apply_in(&work, &commit_request("second"), &prepared).expect("commit");
    let repo = open(&work);
    let tree = repo
        .head_commit()
        .expect("head")
        .tree_id()
        .expect("tree")
        .detach();
    let committed = tree::flatten(&repo, tree).expect("flatten");
    assert!(committed.contains_key(b"empty.txt".as_slice()));
    assert!(!committed.contains_key(b"ita.txt".as_slice()));
    assert!(index_entry(&work, "ita.txt").is_some());
}

#[test]
fn an_index_path_deeper_than_a_stored_tree_may_be_is_too_large() {
    let deep = |directories: usize| {
        let (_temp, work) = with_commit();
        let empty = gix::ObjectId::empty_blob(open(&work).object_hash());
        let path = format!("{}f", "d/".repeat(directories));
        push_entry(
            &work,
            &path,
            empty,
            Mode::FILE,
            gix::index::entry::Flags::empty(),
        );
        prepare_in(&work, &commit_request("deep")).map(|_| ())
    };
    assert_eq!(deep(256), Ok(()));
    assert_eq!(deep(257), Err(GitWriteError::TooLarge));
}

// ---- merge, reset, and rebase ---------------------------------------------

fn head_id(directory: &Path) -> gix::ObjectId {
    open(directory).head_commit().expect("head").id
}

fn parent_count(directory: &Path, commit: &str) -> usize {
    let id = gix::ObjectId::from_hex(commit.as_bytes()).expect("commit id");
    open(directory)
        .find_commit(id)
        .expect("commit")
        .parent_ids()
        .count()
}

#[test]
fn a_commit_is_refused_while_a_merge_is_in_progress() {
    let (_temp, work) = with_commit();
    write(&work, "b.txt", b"b\n");
    stage(&work, &["b.txt"]);
    let request = commit_request("merge");
    let prepared = prepare_in(&work, &request).expect("prepare without a merge");
    let head = head_id(&work);

    // Every conflict resolved and staged: the index has no higher stage.
    fs::write(work.join(".git/MERGE_HEAD"), format!("{head}\n")).expect("merge head");
    assert_eq!(
        prepare_in(&work, &request),
        Err(GitWriteError::ConflictedIndex)
    );
    assert_eq!(
        apply_in(&work, &request, &prepared),
        Err(GitWriteError::ConflictedIndex)
    );
    assert_eq!(head_id(&work), head, "nothing was committed");

    // An ordinary single-parent commit works once no merge is in progress.
    fs::remove_file(work.join(".git/MERGE_HEAD")).expect("remove");
    let Applied::Commit { commit } = apply_in(&work, &request, &prepared).expect("apply") else {
        panic!("not a commit");
    };
    assert_eq!(parent_count(&work, &commit), 1);
}

#[test]
fn a_linked_worktrees_merge_is_read_from_its_own_git_folder() {
    if !git_available() {
        eprintln!("skipped: git is not available");
        return;
    }
    let (temp, work) = with_commit();
    let linked = temp.path().join("linked");
    git(
        &work,
        &[
            "worktree",
            "add",
            "-b",
            "side",
            linked.to_str().expect("utf-8"),
        ],
    );
    let boundary = temp.path();
    write(&linked, "b.txt", b"b\n");
    let request = stage_request(&["b.txt"]);
    let prepared = prepare(&linked, boundary, &request).expect("prepare stage");
    apply(&linked, boundary, &request, &prepared.expectations, None).expect("stage");

    let request = commit_request("in the linked worktree");
    let prepared = prepare(&linked, boundary, &request).expect("prepare commit");
    // A merge in the main worktree is not this worktree's merge.
    let head = head_id(&work);
    fs::write(work.join(".git/MERGE_HEAD"), format!("{head}\n")).expect("main merge head");
    prepare(&linked, boundary, &request).expect("the common folder's MERGE_HEAD is not ours");
    fs::remove_file(work.join(".git/MERGE_HEAD")).expect("remove");

    let admin = work.join(".git/worktrees/linked");
    fs::write(admin.join("MERGE_HEAD"), format!("{head}\n")).expect("own merge head");
    assert_eq!(
        prepare(&linked, boundary, &request),
        Err(GitWriteError::ConflictedIndex)
    );
    assert_eq!(
        apply(
            &linked,
            boundary,
            &request,
            &prepared.expectations,
            Some(&identity())
        ),
        Err(GitWriteError::ConflictedIndex)
    );
    fs::remove_file(admin.join("MERGE_HEAD")).expect("remove");
    apply(
        &linked,
        boundary,
        &request,
        &prepared.expectations,
        Some(&identity()),
    )
    .expect("commit without a merge");
}

#[test]
fn an_index_reset_since_prepare_is_changed_and_a_clean_index_has_nothing_to_commit() {
    let (_temp, work) = with_commit();
    write(&work, "b.txt", b"b\n");
    stage(&work, &["b.txt"]);
    let request = commit_request("second");
    let prepared = prepare_in(&work, &request).expect("prepare");
    // The index is reset to `HEAD`, so a fresh commit would be empty.
    run(&work, &unstage_request(&["b.txt"])).expect("unstage");
    assert_eq!(
        apply_in(&work, &request, &prepared),
        Err(GitWriteError::Changed)
    );
    assert_eq!(
        prepare_in(&work, &request),
        Err(GitWriteError::NothingToCommit)
    );
}

/// A fake linked worktree's Git folder at `.git/worktrees/other`, detached at
/// `HEAD`, with the rebase folder `rebase` holding `head_name` when it is set.
fn rebasing_worktree(work: &Path, rebase: &str, head_name: Option<&str>) {
    let admin = work.join(".git/worktrees/other");
    fs::create_dir_all(admin.join(rebase)).expect("rebase folder");
    fs::write(admin.join("HEAD"), format!("{}\n", head_id(work))).expect("detached head");
    if let Some(text) = head_name {
        fs::write(admin.join(rebase).join("head-name"), text).expect("head-name");
    }
}

#[test]
fn a_branch_a_linked_worktree_is_rebasing_cannot_be_deleted() {
    for rebase in ["rebase-merge", "rebase-apply"] {
        let (_temp, work) = with_commit();
        run(&work, &create_request("topic", None)).expect("create");
        rebasing_worktree(&work, rebase, Some("refs/heads/topic\n"));
        assert_eq!(
            prepare_in(&work, &delete_request("topic")),
            Err(GitWriteError::BranchCheckedOut),
            "{rebase}"
        );
        // A branch the rebase does not name is free.
        run(&work, &create_request("other-topic", None)).expect("create");
        prepare_in(&work, &delete_request("other-topic")).expect("another branch");
    }
}

#[test]
fn a_branch_the_main_worktree_is_rebasing_cannot_be_deleted() {
    let (_temp, work) = with_commit();
    run(&work, &create_request("topic", None)).expect("create");
    let folder = work.join(".git/rebase-merge");
    fs::create_dir(&folder).expect("rebase folder");
    fs::write(folder.join("head-name"), "refs/heads/topic\n").expect("head-name");
    assert_eq!(
        prepare_in(&work, &delete_request("topic")),
        Err(GitWriteError::BranchCheckedOut)
    );
}

#[test]
fn a_rebase_whose_branch_cannot_be_read_blocks_a_branch_delete() {
    for rebase in ["rebase-merge", "rebase-apply"] {
        for head_name in [
            None,
            Some("garbage\n"),
            Some("\n"),
            // Malformed names with the `refs/` prefix.
            Some("refs/\n"),
            Some("refs/heads/topic..\n"),
            Some("refs/heads/to~pic\n"),
            Some("refs/heads/topic.lock\n"),
        ] {
            let (_temp, work) = with_commit();
            run(&work, &create_request("topic", None)).expect("create");
            rebasing_worktree(&work, rebase, head_name);
            assert_eq!(
                prepare_in(&work, &delete_request("topic")),
                Err(GitWriteError::Unreadable),
                "{rebase} {head_name:?}"
            );
        }
    }
}

#[test]
fn a_merged_branch_is_deleted_beside_a_detached_worktree_with_no_operation() {
    let (_temp, work) = with_commit();
    run(&work, &create_request("topic", None)).expect("create");
    // Detached, with no rebase folder, as an ordinary detached checkout.
    let admin = work.join(".git/worktrees/other");
    fs::create_dir_all(&admin).expect("admin");
    fs::write(admin.join("HEAD"), format!("{}\n", head_id(&work))).expect("head");
    run(&work, &delete_request("topic")).expect("delete");

    // A rebase of a detached `HEAD` names no branch.
    run(&work, &create_request("again", None)).expect("create");
    rebasing_worktree(&work, "rebase-merge", Some("detached HEAD\n"));
    run(&work, &delete_request("again")).expect("delete beside a detached rebase");
}
