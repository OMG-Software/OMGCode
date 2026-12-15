//! Helpers shared by the Git write tests: repositories, requests, the
//! prepare-and-apply round trip, index and object reads, and the optional
//! `git` oracle.

use std::fs;
use std::path::{Path, PathBuf};

use gix::index::entry::Mode;

use super::*;

pub(super) fn init(directory: &Path) -> gix::Repository {
    gix::ThreadSafeRepository::init_opts(
        directory,
        gix::create::Kind::WithWorktree,
        gix::create::Options::default(),
        gix::open::Options::isolated(),
    )
    .expect("init")
    .to_thread_local()
}

pub(super) fn identity() -> GitIdentity {
    GitIdentity::new("Test Author", "test@example.invalid").expect("identity")
}

pub(super) fn write(directory: &Path, name: &str, bytes: &[u8]) {
    let path = directory.join(name);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("parent");
    }
    fs::write(path, bytes).expect("file");
}

pub(super) fn append_config(directory: &Path, text: &str) {
    let path = directory.join(".git/config");
    let mut current = fs::read_to_string(&path).expect("config");
    current.push_str(text);
    fs::write(path, current).expect("config");
}

pub(super) fn stage_request(paths: &[&str]) -> GitWriteRequest {
    GitWriteRequest::Stage {
        paths: paths.iter().map(|path| (*path).to_owned()).collect(),
    }
}

pub(super) fn unstage_request(paths: &[&str]) -> GitWriteRequest {
    GitWriteRequest::Unstage {
        paths: paths.iter().map(|path| (*path).to_owned()).collect(),
    }
}

pub(super) fn commit_request(message: &str) -> GitWriteRequest {
    GitWriteRequest::Commit {
        message: message.to_owned(),
    }
}

pub(super) fn create_request(branch: &str, revision: Option<&str>) -> GitWriteRequest {
    GitWriteRequest::BranchCreate {
        branch: branch.to_owned(),
        revision: revision.map(str::to_owned),
    }
}

pub(super) fn delete_request(branch: &str) -> GitWriteRequest {
    GitWriteRequest::BranchDelete {
        branch: branch.to_owned(),
    }
}

pub(super) fn prepare_here(
    directory: &Path,
    request: &GitWriteRequest,
) -> Result<Prepared, GitWriteError> {
    prepare(directory, directory, request)
}

pub(super) fn apply_here(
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
pub(super) fn run(directory: &Path, request: &GitWriteRequest) -> Result<Applied, GitWriteError> {
    let prepared = prepare_here(directory, request)?;
    apply_here(directory, request, &prepared)
}

pub(super) fn stage(directory: &Path, paths: &[&str]) -> Applied {
    run(directory, &stage_request(paths)).expect("stage")
}

pub(super) fn commit(directory: &Path, message: &str) -> String {
    match run(directory, &commit_request(message)).expect("commit") {
        Applied::Commit { commit } => commit,
        other => panic!("not a commit: {other:?}"),
    }
}

/// The stage-0 index entry at `path`: its id and mode.
pub(super) fn index_entry(directory: &Path, path: &str) -> Option<(gix::ObjectId, Mode)> {
    let repo = open_repo(directory);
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

pub(super) fn open_repo(directory: &Path) -> gix::Repository {
    gix::open_opts(directory, gix::open::Options::isolated()).expect("open")
}

pub(super) fn blob(directory: &Path, id: gix::ObjectId) -> Vec<u8> {
    open_repo(directory)
        .find_object(id)
        .expect("object")
        .data
        .clone()
}

pub(super) fn temp() -> (tempfile::TempDir, PathBuf) {
    let temp = tempfile::tempdir().expect("temp");
    let work = temp.path().join("work");
    fs::create_dir(&work).expect("work");
    (temp, work)
}

/// A repository with one commit holding `a.txt`.
pub(super) fn with_commit() -> (tempfile::TempDir, PathBuf) {
    let (temp, work) = temp();
    init(&work);
    write(&work, "a.txt", b"one\ntwo\n");
    stage(&work, &["a.txt"]);
    commit(&work, "first");
    (temp, work)
}

/// The optional `git` oracle, started with a cleared environment: only what it
/// needs to run, no system or global configuration, and no prompt.
pub(super) fn oracle() -> std::process::Command {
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

pub(super) fn git_available() -> bool {
    oracle()
        .arg("--version")
        .output()
        .is_ok_and(|output| output.status.success())
}

pub(super) fn git(directory: &Path, args: &[&str]) -> String {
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
