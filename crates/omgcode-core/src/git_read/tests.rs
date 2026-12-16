use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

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
        editor
            .upsert(*name, gix::object::tree::EntryKind::Blob, id)
            .expect("upsert");
    }
    editor.write().expect("tree").detach()
}

fn write_index(repo: &gix::Repository, tree: gix::ObjectId) {
    let index = repo.index_from_tree(&tree).expect("index");
    let mut file = fs::File::create(repo.index_path()).expect("index file");
    index
        .write_to(&mut file, gix::index::write::Options::default())
        .expect("write index");
}

fn write_files(directory: &Path, files: &[(&str, &[u8])]) {
    for (name, bytes) in files {
        let path = directory.join(name);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("parent");
        }
        fs::write(path, bytes).expect("file");
    }
}

/// Commit `files` on `HEAD` with `message`, make the worktree and the index
/// match, and return the commit.
fn commit(
    repo: &gix::Repository,
    files: &[(&str, &[u8])],
    message: &str,
    parents: &[gix::ObjectId],
) -> gix::ObjectId {
    let directory = repo.workdir().expect("workdir").to_path_buf();
    write_files(&directory, files);
    let tree = tree_of(repo, files);
    let signature = gix::actor::SignatureRef::from_bytes(SIGNATURE.as_bytes()).expect("sig");
    let id = repo
        .commit_as(
            signature,
            signature,
            "HEAD",
            message,
            tree,
            parents.iter().copied(),
        )
        .expect("commit")
        .detach();
    write_index(repo, tree);
    id
}

/// A repository with two commits. The second changes `a.txt`, adds
/// `dir/b.txt`, and the worktree and index match it.
fn two_commits(directory: &Path) -> (gix::Repository, gix::ObjectId, gix::ObjectId) {
    let repo = init(directory);
    let first = commit(&repo, &[("a.txt", b"one\ntwo\n")], "first commit", &[]);
    let second = commit(
        &repo,
        &[
            ("a.txt", b"one\nTWO\nthree\n"),
            ("dir/b.txt", b"bee\n"),
            ("other.txt", b"other\n"),
        ],
        "second commit\n\nbody line\n",
        &[first],
    );
    (repo, first, second)
}

fn request(operation: GitReadOperation) -> GitReadRequest {
    GitReadRequest::new(operation)
}

fn run_in(
    worktree: &Path,
    boundary: &Path,
    request: &GitReadRequest,
) -> Result<GitReadOutput, GitReadError> {
    read_repository(worktree, boundary, request, BIG, &AtomicBool::new(false))
}

fn run(directory: &Path, request: &GitReadRequest) -> Result<GitReadOutput, GitReadError> {
    run_in(directory, directory, request)
}

fn text(directory: &Path, request: &GitReadRequest) -> String {
    let output = run(directory, request).expect("read");
    assert!(!output.truncated, "unexpected truncation");
    output.text
}

fn unified(directory: &Path, staged: bool, path: Option<&str>) -> String {
    let mut diff = request(GitReadOperation::Diff);
    diff.staged = staged;
    diff.path = path.map(str::to_owned);
    text(directory, &diff)
}

/// The command a configured driver or hook would run: it creates `marker`.
fn marker_command(marker: &Path) -> String {
    format!(
        "echo executed > '{}'",
        marker.display().to_string().replace('\\', "/")
    )
}

fn every_operation() -> Vec<GitReadRequest> {
    let mut staged = request(GitReadOperation::Diff);
    staged.staged = true;
    vec![
        request(GitReadOperation::Status),
        request(GitReadOperation::Diff),
        staged,
        request(GitReadOperation::Log),
        request(GitReadOperation::Show),
        request(GitReadOperation::Branches),
    ]
}

#[test]
fn configured_commands_never_run_for_any_operation() {
    let temp = tempfile::tempdir().expect("temp");
    let work = temp.path().join("work");
    fs::create_dir(&work).expect("work");
    let (repo, _, _) = two_commits(&work);
    let marker = temp.path().join("marker-executed");
    let command = marker_command(&marker);
    let hooks = temp.path().join("hooks");
    fs::create_dir(&hooks).expect("hooks");
    // Executable hooks that would create the marker, in the configured hooks
    // folder and in the default one, for every hook a reading Git command or
    // an index or reference update could start.
    for folder in [hooks.clone(), work.join(".git/hooks")] {
        fs::create_dir_all(&folder).expect("hook folder");
        for name in [
            "post-checkout",
            "post-index-change",
            "reference-transaction",
            "fsmonitor-watchman",
            "pre-commit",
            "post-commit",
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

    let config = work.join(".git/config");
    let mut config_text = fs::read_to_string(&config).expect("config");
    config_text.push_str(&format!(
        "[filter \"evil\"]\n\tclean = {command}\n\tsmudge = {command}\n\tprocess = {command}\n\trequired = true\n\
         [core]\n\tfsmonitor = {command}\n\thooksPath = {hooks}\n\
         [diff \"evil\"]\n\ttextconv = {command}\n\tcommand = {command}\n\
         [diff]\n\texternal = {command}\n",
        hooks = hooks.display().to_string().replace('\\', "/"),
    ));
    fs::write(&config, config_text).expect("config");
    fs::write(work.join(".gitattributes"), "* filter=evil diff=evil\n").expect("attributes");
    // An unstaged change and a staged change, so every comparison must read
    // content.
    fs::write(work.join("a.txt"), "one\nchanged in the worktree\n").expect("modify");
    let staged = tree_of(&repo, &[("a.txt", b"staged\n"), ("other.txt", b"other\n")]);
    write_index(&repo, staged);

    for operation in every_operation() {
        let output = run(&work, &operation).expect("read");
        assert!(!output.text.is_empty(), "{operation:?}");
    }
    assert!(!marker.exists(), "a configured command ran");
}

#[test]
fn commands_in_an_included_config_file_never_run() {
    let temp = tempfile::tempdir().expect("temp");
    let work = temp.path().join("work");
    fs::create_dir(&work).expect("work");
    two_commits(&work);
    let marker = temp.path().join("marker-executed");
    let command = marker_command(&marker);

    let config = work.join(".git/config");
    let mut config_text = fs::read_to_string(&config).expect("config");
    config_text
        .push_str("[include]\n\tpath = evil.inc\n[includeIf \"gitdir:**\"]\n\tpath = evil.inc\n");
    fs::write(&config, config_text).expect("config");
    fs::write(
        work.join(".git/evil.inc"),
        format!(
            "[filter \"evil\"]\n\tclean = {command}\n\tsmudge = {command}\n\tprocess = {command}\n\
             [core]\n\tfsmonitor = {command}\n\
             [diff \"evil\"]\n\ttextconv = {command}\n\tcommand = {command}\n\
             [diff]\n\texternal = {command}\n"
        ),
    )
    .expect("included file");
    fs::write(work.join(".gitattributes"), "* filter=evil diff=evil\n").expect("attributes");
    fs::write(work.join("a.txt"), "one\nchanged\n").expect("modify");

    for operation in every_operation() {
        run(&work, &operation).expect("read");
    }
    assert!(!marker.exists(), "a command from an included file ran");
}

#[test]
fn an_alternates_file_is_refused() {
    let temp = tempfile::tempdir().expect("temp");
    two_commits(temp.path());
    let outside = tempfile::tempdir().expect("outside");
    let alternates = temp.path().join(".git/objects/info/alternates");
    fs::create_dir_all(alternates.parent().expect("parent")).expect("info");
    fs::write(
        &alternates,
        format!(
            "{}\n",
            outside.path().display().to_string().replace('\\', "/")
        ),
    )
    .expect("alternates");
    for operation in every_operation() {
        assert!(
            matches!(run(temp.path(), &operation), Err(GitReadError::Refused(_))),
            "{operation:?}"
        );
    }
}

/// An empty `alternates` file names no other object store, so the repository
/// is read; Claude Code's sandbox leaves one in place (ADR-0165). A file with
/// only a blank line is still refused: the rule is the empty file alone.
#[test]
fn an_empty_alternates_file_is_read_and_any_content_is_refused() {
    let temp = tempfile::tempdir().expect("temp");
    two_commits(temp.path());
    let alternates = temp.path().join(".git/objects/info/alternates");
    fs::create_dir_all(alternates.parent().expect("parent")).expect("info");
    fs::write(&alternates, b"").expect("alternates");
    for operation in every_operation() {
        run(temp.path(), &operation).expect("read");
    }
    fs::write(&alternates, b"\n").expect("alternates");
    assert!(matches!(
        run(temp.path(), &request(GitReadOperation::Status)),
        Err(GitReadError::Refused(_))
    ));
}

/// A hard link at `alternates` is refused even when it is empty: its other
/// name may lie outside the repository and be written after the check.
#[test]
fn a_hard_linked_empty_alternates_file_is_refused() {
    let temp = tempfile::tempdir().expect("temp");
    two_commits(temp.path());
    let outside = tempfile::tempdir().expect("outside");
    let empty = outside.path().join("alternates");
    fs::write(&empty, b"").expect("empty");
    let alternates = temp.path().join(".git/objects/info/alternates");
    fs::create_dir_all(alternates.parent().expect("parent")).expect("info");
    fs::hard_link(&empty, &alternates).expect("hard link");
    assert!(matches!(
        run(temp.path(), &request(GitReadOperation::Status)),
        Err(GitReadError::Refused(_))
    ));
}

/// A link at `alternates` is refused even when what it names is empty: the
/// target can change, and `gix` follows the link.
#[cfg(unix)]
#[test]
fn a_linked_empty_alternates_file_is_refused() {
    let temp = tempfile::tempdir().expect("temp");
    two_commits(temp.path());
    let outside = tempfile::tempdir().expect("outside");
    let empty = outside.path().join("alternates");
    fs::write(&empty, b"").expect("empty");
    let alternates = temp.path().join(".git/objects/info/alternates");
    fs::create_dir_all(alternates.parent().expect("parent")).expect("info");
    std::os::unix::fs::symlink(&empty, &alternates).expect("link");
    assert!(matches!(
        run(temp.path(), &request(GitReadOperation::Status)),
        Err(GitReadError::Refused(_))
    ));
}

/// A linked worktree at `temp/linked` of the repository at `temp/main`, laid
/// out by hand. Returns the three folders.
fn linked(temp: &Path, head_branch: bool) -> (PathBuf, PathBuf, PathBuf) {
    let main = temp.join("main");
    fs::create_dir(&main).expect("main");
    let (_, _, second) = two_commits(&main);
    let linked = temp.join("linked");
    fs::create_dir(&linked).expect("linked");
    let admin = main.join(".git/worktrees/wt1");
    fs::create_dir_all(&admin).expect("admin");
    fs::write(
        linked.join(".git"),
        format!(
            "gitdir: {}\n",
            admin.display().to_string().replace('\\', "/")
        ),
    )
    .expect("pointer");
    let head = if head_branch {
        "ref: refs/heads/side\n".to_owned()
    } else {
        format!("{second}\n")
    };
    fs::write(admin.join("HEAD"), head).expect("head");
    if head_branch {
        let refs = main.join(".git/refs/heads");
        fs::create_dir_all(&refs).expect("refs");
        fs::write(refs.join("side"), format!("{second}\n")).expect("side");
    }
    fs::write(admin.join("commondir"), "../..\n").expect("commondir");
    fs::write(
        admin.join("gitdir"),
        format!(
            "{}\n",
            linked.join(".git").display().to_string().replace('\\', "/")
        ),
    )
    .expect("gitdir");
    (main, linked, admin)
}

#[test]
fn a_linked_worktree_inside_the_boundary_is_read() {
    let temp = tempfile::tempdir().expect("temp");
    let (_, linked, _) = linked(temp.path(), true);
    let boundary = temp.path();

    let log = run_in(&linked, boundary, &request(GitReadOperation::Log)).expect("log");
    assert!(log.text.contains("second commit"), "{}", log.text);
    let show = run_in(&linked, boundary, &request(GitReadOperation::Show)).expect("show");
    assert!(show.text.contains("+bee"), "{}", show.text);
    let status = run_in(&linked, boundary, &request(GitReadOperation::Status)).expect("status");
    assert!(status.text.starts_with("branch side\n"), "{}", status.text);
    let branches = run_in(&linked, boundary, &request(GitReadOperation::Branches)).expect("b");
    assert!(branches.text.contains("side "), "{}", branches.text);
    assert!(
        branches.text.contains("worktrees:\n  wt1 side\n"),
        "{}",
        branches.text
    );
}

#[test]
fn a_detached_linked_worktree_reports_detached() {
    let temp = tempfile::tempdir().expect("temp");
    let (_, linked, _) = linked(temp.path(), false);
    let status = run_in(&linked, temp.path(), &request(GitReadOperation::Status)).expect("status");
    assert!(status.text.starts_with("detached "), "{}", status.text);
    let status_line = status.text.lines().next().expect("line");
    assert_eq!(status_line.len(), "detached ".len() + 12);
}

#[test]
fn a_linked_worktree_whose_common_folder_is_outside_the_boundary_is_refused() {
    let temp = tempfile::tempdir().expect("temp");
    let (_, linked, _) = linked(temp.path(), true);
    // The boundary is the linked worktree alone, so the repository it points
    // at lies outside it.
    assert!(matches!(
        run_in(&linked, &linked, &request(GitReadOperation::Log)),
        Err(GitReadError::Refused(_))
    ));
}

#[test]
fn a_linked_layout_of_the_wrong_shape_is_refused_before_any_write_grant() {
    let temp = tempfile::tempdir().expect("temp");
    let (main, linked, admin) = linked(temp.path(), true);
    // The well-formed layout yields its two metadata folders.
    let folders = layout::writable_folders(&linked, temp.path()).expect("folders");
    // Exactly the linked worktree's admin folder and the common `.git`
    // folder, each resolved as the layout resolves it.
    let resolved = |path: &Path| fs::canonicalize(path).expect("canonical");
    assert_eq!(
        folders
            .iter()
            .map(|folder| resolved(folder))
            .collect::<Vec<_>>(),
        vec![resolved(&admin), resolved(&main.join(".git"))],
        "{folders:?}"
    );

    // A Git folder that is not under `<common>/worktrees`: the pointer names
    // the common folder's `refs` folder, given a `commondir` of its own.
    let refs = main.join(".git/refs");
    fs::write(refs.join("commondir"), "..\n").expect("commondir");
    fs::write(refs.join("HEAD"), "ref: refs/heads/side\n").expect("head");
    let pointer = |target: &Path| {
        fs::write(
            linked.join(".git"),
            format!(
                "gitdir: {}\n",
                target.display().to_string().replace('\\', "/")
            ),
        )
        .expect("pointer");
    };
    pointer(&refs);
    assert!(matches!(
        layout::writable_folders(&linked, temp.path()),
        Err(GitReadError::Refused(_))
    ));

    // A common folder that is not a `.git` folder: a plain folder laid out
    // with a `worktrees/<id>` child.
    let other = temp.path().join("other");
    let other_admin = other.join("worktrees/wt1");
    fs::create_dir_all(&other_admin).expect("other admin");
    fs::write(other_admin.join("commondir"), "../..\n").expect("commondir");
    fs::write(other_admin.join("HEAD"), "ref: refs/heads/side\n").expect("head");
    pointer(&other_admin);
    assert!(matches!(
        layout::writable_folders(&linked, temp.path()),
        Err(GitReadError::Refused(_))
    ));

    pointer(&admin);
    assert_eq!(
        layout::writable_folders(&linked, temp.path()).expect("restored"),
        folders
    );
}

#[test]
fn an_oversized_configuration_is_refused_before_the_repository_is_opened() {
    let temp = tempfile::tempdir().expect("temp");
    let work = temp.path().join("work");
    fs::create_dir(&work).expect("work");
    two_commits(&work);
    let config = work.join(".git/config");
    let mut text = fs::read_to_string(&config).expect("config");
    let limit = usize::try_from(layout::CONFIG_LIMIT).expect("limit");
    text.push_str(&"#".repeat(limit));
    fs::write(&config, text).expect("grow");
    assert!(matches!(
        run_in(&work, temp.path(), &request(GitReadOperation::Status)),
        Err(GitReadError::Refused(_))
    ));
    assert!(layout::config_oversized(&work, temp.path()).expect("checked"));
}

/// A `config` or `config.worktree` that is not a regular file has length 0 and
/// would pass the size check; it is refused first, and a missing one is fine.
#[test]
fn a_configuration_that_is_not_a_regular_file_is_refused() {
    let temp = tempfile::tempdir().expect("temp");
    let work = temp.path().join("work");
    fs::create_dir(&work).expect("work");
    two_commits(&work);
    let worktree_config = work.join(".git/config.worktree");
    assert!(!layout::config_oversized(&work, temp.path()).expect("missing is fine"));
    fs::create_dir(&worktree_config).expect("folder");
    assert!(matches!(
        layout::config_oversized(&work, temp.path()),
        Err(GitReadError::Refused(_))
    ));
    fs::remove_dir(&worktree_config).expect("remove");
    fs::write(&worktree_config, "# small\n").expect("regular");
    assert!(!layout::config_oversized(&work, temp.path()).expect("regular is fine"));

    let config = work.join(".git/config");
    let saved = fs::read(&config).expect("config");
    fs::remove_file(&config).expect("remove");
    fs::create_dir(&config).expect("folder");
    assert!(matches!(
        layout::config_oversized(&work, temp.path()),
        Err(GitReadError::Refused(_))
    ));
    fs::remove_dir(&config).expect("remove");
    fs::write(&config, saved).expect("restore");
    assert!(!layout::config_oversized(&work, temp.path()).expect("restored"));
}

/// A FIFO at `config.worktree` would block `gix` when it opens the file.
#[cfg(unix)]
#[test]
fn a_fifo_configuration_is_refused_before_the_repository_is_opened() {
    let temp = tempfile::tempdir().expect("temp");
    let work = temp.path().join("work");
    fs::create_dir(&work).expect("work");
    two_commits(&work);
    make_fifo(&work.join(".git/config.worktree"));
    let boundary = temp.path().to_path_buf();
    let result =
        bounded(move || run_in(&work, &boundary, &request(GitReadOperation::Log)).map(|_| ()));
    assert!(
        matches!(result, Err(GitReadError::Refused(_))),
        "{result:?}"
    );
}

#[cfg(unix)]
#[test]
fn a_linked_worktree_configuration_is_refused_before_the_repository_is_opened() {
    let temp = tempfile::tempdir().expect("temp");
    let work = temp.path().join("work");
    fs::create_dir(&work).expect("work");
    two_commits(&work);
    let large = temp.path().join("large");
    fs::write(&large, "#".repeat(16)).expect("large");
    std::os::unix::fs::symlink(&large, work.join(".git/config.worktree")).expect("link");
    assert!(matches!(
        layout::config_oversized(&work, temp.path()),
        Err(GitReadError::Refused(_))
    ));
    assert!(matches!(
        run_in(&work, temp.path(), &request(GitReadOperation::Status)),
        Err(GitReadError::Refused(_))
    ));
}

#[test]
fn a_git_pointer_to_a_folder_outside_the_boundary_is_refused() {
    let temp = tempfile::tempdir().expect("temp");
    let boundary = temp.path().join("boundary");
    let work = boundary.join("work");
    fs::create_dir_all(&work).expect("work");
    let outside = temp.path().join("outside");
    fs::create_dir(&outside).expect("outside");
    two_commits(&outside);
    fs::write(
        work.join(".git"),
        format!(
            "gitdir: {}\n",
            outside
                .join(".git")
                .display()
                .to_string()
                .replace('\\', "/")
        ),
    )
    .expect("pointer");
    assert!(matches!(
        run_in(&work, &boundary, &request(GitReadOperation::Log)),
        Err(GitReadError::Refused(_))
    ));
}

#[test]
fn a_commondir_outside_the_boundary_is_refused() {
    let temp = tempfile::tempdir().expect("temp");
    let boundary = temp.path().join("boundary");
    fs::create_dir(&boundary).expect("boundary");
    let outside = temp.path().join("outside");
    fs::create_dir(&outside).expect("outside");
    two_commits(&outside);

    let work = boundary.join("work");
    fs::create_dir(&work).expect("work");
    let admin = boundary.join("admin");
    fs::create_dir(&admin).expect("admin");
    fs::write(
        work.join(".git"),
        format!(
            "gitdir: {}\n",
            admin.display().to_string().replace('\\', "/")
        ),
    )
    .expect("pointer");
    fs::write(
        admin.join("commondir"),
        format!(
            "{}\n",
            outside
                .join(".git")
                .display()
                .to_string()
                .replace('\\', "/")
        ),
    )
    .expect("commondir");
    fs::write(admin.join("HEAD"), "ref: refs/heads/master\n").expect("head");
    assert!(matches!(
        run_in(&work, &boundary, &request(GitReadOperation::Log)),
        Err(GitReadError::Refused(_))
    ));

    // A plain `.git` folder that names a common folder is refused too.
    let plain = boundary.join("plain");
    fs::create_dir(&plain).expect("plain");
    let repo = init(&plain);
    drop(repo);
    fs::write(
        plain.join(".git/commondir"),
        format!(
            "{}\n",
            outside
                .join(".git")
                .display()
                .to_string()
                .replace('\\', "/")
        ),
    )
    .expect("commondir");
    assert!(matches!(
        run_in(&plain, &boundary, &request(GitReadOperation::Log)),
        Err(GitReadError::Refused(_))
    ));
}

#[test]
fn a_worktree_outside_the_boundary_and_a_plain_folder_are_refused() {
    let temp = tempfile::tempdir().expect("temp");
    let other = tempfile::tempdir().expect("other");
    two_commits(temp.path());
    assert!(matches!(
        run_in(temp.path(), other.path(), &request(GitReadOperation::Log)),
        Err(GitReadError::Refused(_))
    ));
    assert_eq!(
        run(other.path(), &request(GitReadOperation::Log)),
        Err(GitReadError::NotRepository)
    );
}

#[test]
fn a_core_worktree_setting_is_not_honoured() {
    let temp = tempfile::tempdir().expect("temp");
    let work = temp.path().join("work");
    fs::create_dir(&work).expect("work");
    two_commits(&work);
    let elsewhere = temp.path().join("elsewhere");
    fs::create_dir(&elsewhere).expect("elsewhere");
    let config = work.join(".git/config");
    let mut config_text = fs::read_to_string(&config).expect("config");
    config_text.push_str(&format!(
        "[core]\n\tworktree = {}\n",
        elsewhere.display().to_string().replace('\\', "/")
    ));
    fs::write(&config, config_text).expect("config");
    // The local configuration is not honoured: the worktree stays `work`.
    let output = run(&work, &request(GitReadOperation::Status)).expect("status");
    assert!(output.text.starts_with("branch "));
}

#[test]
fn a_submodule_style_git_file_is_refused() {
    let temp = tempfile::tempdir().expect("temp");
    let (main, _, _) = {
        let main = temp.path().join("super");
        fs::create_dir(&main).expect("super");
        let repo = two_commits(&main);
        (main, repo.1, repo.2)
    };
    let modules = main.join(".git/modules/sub");
    fs::create_dir_all(&modules).expect("modules");
    fs::write(modules.join("HEAD"), "ref: refs/heads/master\n").expect("head");
    let sub = main.join("sub");
    fs::create_dir(&sub).expect("sub");
    fs::write(sub.join(".git"), "gitdir: ../.git/modules/sub\n").expect("pointer");
    assert!(matches!(
        run_in(&sub, temp.path(), &request(GitReadOperation::Log)),
        Err(GitReadError::Refused(_) | GitReadError::Unreadable(_))
    ));
}

#[test]
fn status_lists_the_branch_and_changed_paths_in_short_form() {
    let temp = tempfile::tempdir().expect("temp");
    let (repo, _, _) = two_commits(temp.path());
    fs::write(temp.path().join("a.txt"), "changed\n").expect("modify");
    fs::remove_file(temp.path().join("other.txt")).expect("delete");
    fs::write(temp.path().join("loose.txt"), "x").expect("untracked");
    let staged = tree_of(
        &repo,
        &[
            ("a.txt", b"one\nTWO\nthree\n"),
            ("dir/b.txt", b"bee\n"),
            ("other.txt", b"other\n"),
            ("new.txt", b"new\n"),
        ],
    );
    write_index(&repo, staged);
    fs::write(temp.path().join("new.txt"), "new\n").expect("new");

    let status = text(temp.path(), &request(GitReadOperation::Status));
    let mut lines = status.lines();
    assert!(lines.next().expect("first").starts_with("branch "));
    let rest: Vec<&str> = lines.collect();
    assert!(rest.contains(&" M a.txt"), "{rest:?}");
    assert!(rest.contains(&" D other.txt"), "{rest:?}");
    assert!(rest.contains(&"?? loose.txt"), "{rest:?}");
    assert!(rest.contains(&"A  new.txt"), "{rest:?}");
}

#[test]
fn a_repository_without_a_commit_is_unborn() {
    let temp = tempfile::tempdir().expect("temp");
    let repo = init(temp.path());
    let status = text(temp.path(), &request(GitReadOperation::Status));
    assert!(status.starts_with("unborn "), "{status}");
    assert_eq!(
        run(temp.path(), &request(GitReadOperation::Log)),
        Err(GitReadError::UnknownRevision)
    );
    let branches = text(temp.path(), &request(GitReadOperation::Branches));
    assert_eq!(branches, "worktrees:\n");

    // A staged file in an unborn repository is a new file against the empty
    // tree.
    let tree = tree_of(&repo, &[("n.txt", b"fresh\n")]);
    write_index(&repo, tree);
    let staged = unified(temp.path(), true, None);
    assert!(staged.contains("diff --git a/n.txt b/n.txt\n"), "{staged}");
    assert!(staged.contains("new file mode 100644\n"), "{staged}");
    assert!(staged.contains("--- /dev/null\n+++ b/n.txt\n"), "{staged}");
    assert!(staged.contains("@@ -0,0 +1 @@\n+fresh\n"), "{staged}");
}

#[test]
fn unstaged_and_staged_diffs_compare_the_right_sides() {
    let temp = tempfile::tempdir().expect("temp");
    let (repo, _, _) = two_commits(temp.path());
    assert_eq!(unified(temp.path(), false, None), "");
    assert_eq!(unified(temp.path(), true, None), "");

    fs::write(temp.path().join("a.txt"), "one\nTWO\nthree\nfour\n").expect("modify");
    let unstaged = unified(temp.path(), false, None);
    assert_eq!(
        unstaged,
        "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1,3 +1,4 @@\n one\n TWO\n three\n+four\n"
    );
    assert_eq!(unified(temp.path(), true, None), "");

    // Stage the change: now the index differs from `HEAD`, not the worktree.
    let tree = tree_of(
        &repo,
        &[
            ("a.txt", b"one\nTWO\nthree\nfour\n"),
            ("dir/b.txt", b"bee\n"),
            ("other.txt", b"other\n"),
        ],
    );
    write_index(&repo, tree);
    assert_eq!(unified(temp.path(), false, None), "");
    let staged = unified(temp.path(), true, None);
    assert!(
        staged
            .starts_with("diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1,3 +1,4 @@\n"),
        "{staged}"
    );
    assert!(staged.ends_with("+four\n"), "{staged}");
}

#[test]
fn a_deleted_worktree_file_is_a_deletion() {
    let temp = tempfile::tempdir().expect("temp");
    two_commits(temp.path());
    fs::remove_file(temp.path().join("other.txt")).expect("delete");
    let diff = unified(temp.path(), false, None);
    assert!(diff.contains("deleted file mode 100644\n"), "{diff}");
    assert!(diff.contains("--- a/other.txt\n+++ /dev/null\n"), "{diff}");
    assert!(diff.contains("@@ -1 +0,0 @@\n-other\n"), "{diff}");
}

#[test]
fn binary_and_large_files_are_reported_not_shown() {
    let temp = tempfile::tempdir().expect("temp");
    let repo = init(temp.path());
    let large = vec![b'x'; (1 << 20) + 1];
    commit(
        &repo,
        &[
            ("bin.dat", b"abc\0def"),
            ("big.txt", large.as_slice()),
            ("t.txt", b"text\n"),
        ],
        "binary",
        &[],
    );
    fs::write(temp.path().join("bin.dat"), b"abc\0xyz").expect("bin");
    fs::write(temp.path().join("big.txt"), vec![b'y'; (1 << 20) + 1]).expect("big");
    fs::write(temp.path().join("t.txt"), "text changed\n").expect("t");
    let diff = unified(temp.path(), false, None);
    assert!(
        diff.contains("Binary or large file bin.dat differs\n"),
        "{diff}"
    );
    assert!(
        diff.contains("Binary or large file big.txt differs\n"),
        "{diff}"
    );
    assert!(diff.contains("+text changed\n"), "{diff}");
    assert!(!diff.contains("xyz"));
}

#[test]
fn the_path_filter_selects_an_exact_path_or_a_folder() {
    let temp = tempfile::tempdir().expect("temp");
    two_commits(temp.path());
    fs::write(temp.path().join("a.txt"), "changed\n").expect("a");
    fs::write(temp.path().join("dir/b.txt"), "changed\n").expect("b");
    let all = unified(temp.path(), false, None);
    assert!(all.contains("a/a.txt") && all.contains("a/dir/b.txt"));
    let exact = unified(temp.path(), false, Some("a.txt"));
    assert!(
        exact.contains("a/a.txt") && !exact.contains("dir/b.txt"),
        "{exact}"
    );
    let folder = unified(temp.path(), false, Some("dir"));
    assert!(
        folder.contains("a/dir/b.txt") && !folder.contains("a/a.txt"),
        "{folder}"
    );
    // A prefix of a name is not a folder prefix.
    assert_eq!(unified(temp.path(), false, Some("di")), "");

    let mut show = request(GitReadOperation::Show);
    show.path = Some("dir/".to_owned());
    let shown = text(temp.path(), &show);
    assert!(
        shown.contains("+bee\n") && !shown.contains("a.txt"),
        "{shown}"
    );
}

#[test]
fn log_lists_commits_newest_first_with_a_bounded_limit() {
    let temp = tempfile::tempdir().expect("temp");
    let (_, first, second) = two_commits(temp.path());
    let log = text(temp.path(), &request(GitReadOperation::Log));
    let lines: Vec<&str> = log.lines().collect();
    assert_eq!(
        lines,
        vec![
            format!("{second} 2023-11-14 Test second commit"),
            format!("{first} 2023-11-14 Test first commit"),
        ]
    );

    let mut one = request(GitReadOperation::Log);
    one.limit = Some(1);
    assert_eq!(text(temp.path(), &one).lines().count(), 1);

    let mut from_first = request(GitReadOperation::Log);
    from_first.revision = Some(first.to_string());
    assert_eq!(text(temp.path(), &from_first).lines().count(), 1);

    for bad in [0, 101] {
        let mut request = request(GitReadOperation::Log);
        request.limit = Some(bad);
        assert!(matches!(
            run(temp.path(), &request),
            Err(GitReadError::InvalidArgument(_))
        ));
    }
}

#[test]
fn show_prints_the_commit_and_its_diff_against_the_first_parent() {
    let temp = tempfile::tempdir().expect("temp");
    let (_, first, second) = two_commits(temp.path());
    let shown = text(temp.path(), &request(GitReadOperation::Show));
    assert!(
        shown.starts_with(&format!(
            "commit {second}\nAuthor: Test <test@example.invalid>\nDate: 2023-11-14T22:13:20Z\n\n    second commit\n\n    body line\n\ndiff --git a/a.txt b/a.txt\n"
        )),
        "{shown}"
    );
    assert!(shown.contains("-two\n+TWO\n+three\n"), "{shown}");
    assert!(shown.contains("new file mode 100644\n"), "{shown}");

    // A root commit is shown against the empty tree.
    let mut root = request(GitReadOperation::Show);
    root.revision = Some(first.to_string());
    let shown = text(temp.path(), &root);
    assert!(shown.contains("--- /dev/null\n+++ b/a.txt\n"), "{shown}");
    assert!(shown.contains("@@ -0,0 +1,2 @@\n+one\n+two\n"), "{shown}");
}

#[test]
fn branches_are_sorted_with_the_current_one_marked() {
    let temp = tempfile::tempdir().expect("temp");
    let (repo, first, second) = two_commits(temp.path());
    fs::write(
        temp.path().join(".git/refs/heads/alpha"),
        format!("{first}\n"),
    )
    .expect("alpha");
    let output = text(temp.path(), &request(GitReadOperation::Branches));
    let lines: Vec<&str> = output.lines().collect();
    let head = repo.head_name().expect("head").expect("branch");
    let head_short = head.shorten().to_string();
    assert_eq!(lines.first().map(|line| &line[..2]), Some("  "));
    assert!(lines.contains(&format!("  alpha {}", &first.to_string()[..12]).as_str()));
    assert!(
        lines.contains(&format!("* {head_short} {}", &second.to_string()[..12]).as_str()),
        "{lines:?}"
    );
    assert_eq!(lines.last(), Some(&"worktrees:"));
}

#[test]
fn invalid_requests_are_refused_before_any_io() {
    let missing = Path::new("this-folder-does-not-exist");
    let flag = AtomicBool::new(false);
    let mut cases = Vec::new();
    for revision in [
        String::new(),
        "-x".to_owned(),
        "--output=x".to_owned(),
        "a\u{1b}b".to_owned(),
        "a\nb".to_owned(),
        "a".repeat(257),
    ] {
        let mut log = request(GitReadOperation::Log);
        log.revision = Some(revision);
        cases.push(log);
    }
    for path in [
        String::new(),
        "/etc/passwd".to_owned(),
        "../x".to_owned(),
        "a/../b".to_owned(),
        "a//b".to_owned(),
        "a\0b".to_owned(),
        "a".repeat(1025),
    ] {
        let mut diff = request(GitReadOperation::Diff);
        diff.path = Some(path);
        cases.push(diff);
    }
    let mut revision_on_diff = request(GitReadOperation::Diff);
    revision_on_diff.revision = Some("HEAD".to_owned());
    cases.push(revision_on_diff);
    let mut path_on_log = request(GitReadOperation::Log);
    path_on_log.path = Some("a".to_owned());
    cases.push(path_on_log);
    let mut staged_on_log = request(GitReadOperation::Log);
    staged_on_log.staged = true;
    cases.push(staged_on_log);
    let mut limit_on_status = request(GitReadOperation::Status);
    limit_on_status.limit = Some(1);
    cases.push(limit_on_status);

    for case in cases {
        assert!(
            matches!(case.validate(), Err(GitReadError::InvalidArgument(_))),
            "{case:?}"
        );
        // Validation comes first: the missing folder is never touched.
        assert!(matches!(
            read_repository(missing, missing, &case, BIG, &flag),
            Err(GitReadError::InvalidArgument(_))
        ));
    }
    let mut longest = request(GitReadOperation::Log);
    longest.revision = Some("a".repeat(256));
    assert_eq!(longest.validate(), Ok(()));
}

#[test]
fn an_unknown_or_non_commit_revision_is_a_typed_error() {
    let temp = tempfile::tempdir().expect("temp");
    two_commits(temp.path());
    let mut unknown = request(GitReadOperation::Log);
    unknown.revision = Some("no-such-branch".to_owned());
    assert_eq!(
        run(temp.path(), &unknown),
        Err(GitReadError::UnknownRevision)
    );
    let mut blob = request(GitReadOperation::Show);
    blob.revision = Some("HEAD:a.txt".to_owned());
    assert!(matches!(
        run(temp.path(), &blob),
        Err(GitReadError::InvalidArgument(_))
    ));
}

#[test]
fn output_is_cut_at_the_byte_limit_on_a_character_boundary() {
    let temp = tempfile::tempdir().expect("temp");
    let repo = init(temp.path());
    commit(
        &repo,
        &[("a.txt", "é\n".repeat(200).as_bytes())],
        "é".repeat(50).as_str(),
        &[],
    );
    let flag = AtomicBool::new(false);
    for limit in [0, 1, 7, 11, 100, 301] {
        let output = read_repository(
            temp.path(),
            temp.path(),
            &request(GitReadOperation::Show),
            limit,
            &flag,
        )
        .expect("read");
        assert!(output.text.len() <= limit, "{limit}: {}", output.text.len());
        assert!(output.truncated, "{limit}");
    }
    let whole = read_repository(
        temp.path(),
        temp.path(),
        &request(GitReadOperation::Show),
        BIG,
        &flag,
    )
    .expect("read");
    assert!(!whole.truncated);
}

#[test]
fn control_characters_in_repository_text_are_replaced() {
    let temp = tempfile::tempdir().expect("temp");
    let repo = init(temp.path());
    commit(
        &repo,
        &[("a.txt", b"line\x1b[31mred\n")],
        "subject \u{1b}[2J\u{202e}\n\nbody\x07bell\n",
        &[],
    );
    for operation in [GitReadOperation::Show, GitReadOperation::Log] {
        let shown = text(temp.path(), &request(operation));
        assert!(!shown.contains('\u{1b}'), "{shown:?}");
        assert!(!shown.contains('\u{7}'), "{shown:?}");
        assert!(!shown.contains('\u{202e}'), "{shown:?}");
        assert!(shown.contains('\u{FFFD}'), "{shown:?}");
    }
}

#[test]
fn a_set_interrupt_flag_stops_every_operation() {
    let temp = tempfile::tempdir().expect("temp");
    two_commits(temp.path());
    let flag = AtomicBool::new(true);
    for operation in every_operation() {
        assert_eq!(
            read_repository(temp.path(), temp.path(), &operation, BIG, &flag),
            Err(GitReadError::Interrupted),
            "{operation:?}"
        );
    }
}

#[test]
fn an_index_path_that_could_leave_the_worktree_is_refused() {
    let temp = tempfile::tempdir().expect("temp");
    let repo = init(temp.path());
    commit(&repo, &[("a.txt", b"one\n")], "first", &[]);
    // Build an index that names `../escape.txt`.
    let id = repo.write_blob(b"x\n").expect("blob").detach();
    let mut index = repo
        .index_from_tree(&repo.head_tree_id().expect("tree"))
        .expect("index");
    index.dangerously_push_entry(
        gix::index::entry::Stat::default(),
        id,
        gix::index::entry::Flags::empty(),
        gix::index::entry::Mode::FILE,
        "../escape.txt".into(),
    );
    index.sort_entries();
    let mut file = fs::File::create(repo.index_path()).expect("file");
    index
        .write_to(&mut file, gix::index::write::Options::default())
        .expect("write");
    drop(file);
    assert!(matches!(
        run(temp.path(), &request(GitReadOperation::Diff)),
        Err(GitReadError::Refused(_))
    ));
}

#[cfg(unix)]
#[test]
fn a_worktree_link_is_never_followed() {
    let temp = tempfile::tempdir().expect("temp");
    let outside = tempfile::tempdir().expect("outside");
    fs::write(outside.path().join("secret.txt"), "top secret\n").expect("secret");
    let repo = init(temp.path());
    commit(
        &repo,
        &[("a.txt", b"one\n"), ("sub/f.txt", b"f\n")],
        "first",
        &[],
    );
    fs::remove_file(temp.path().join("a.txt")).expect("remove");
    std::os::unix::fs::symlink(outside.path().join("secret.txt"), temp.path().join("a.txt"))
        .expect("link");
    fs::remove_dir_all(temp.path().join("sub")).expect("remove dir");
    std::os::unix::fs::symlink(outside.path(), temp.path().join("sub")).expect("dir link");
    let diff = unified(temp.path(), false, None);
    assert!(!diff.contains("top secret"), "{diff}");
}

/// A repository whose one commit holds `a.txt` with `blob`, and whose
/// worktree file holds `checkout`.
fn checkout_of(directory: &Path, blob: &[u8], checkout: &[u8]) {
    let repo = init(directory);
    commit(&repo, &[("a.txt", blob)], "first", &[]);
    fs::write(directory.join("a.txt"), checkout).expect("checkout");
}

#[test]
fn an_lf_blob_checked_out_with_crlf_is_not_a_change() {
    let temp = tempfile::tempdir().expect("temp");
    checkout_of(temp.path(), b"one\ntwo\n", b"one\r\ntwo\r\n");
    assert_eq!(unified(temp.path(), false, None), "");
}

#[test]
fn a_crlf_checkout_with_one_changed_line_shows_only_that_line() {
    let temp = tempfile::tempdir().expect("temp");
    checkout_of(temp.path(), b"one\ntwo\n", b"one\r\nTWO\r\n");
    assert_eq!(
        unified(temp.path(), false, None),
        "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1,2 +1,2 @@\n one\n-two\n+TWO\n"
    );
}

#[test]
fn a_blob_that_contains_crlf_is_compared_raw() {
    let temp = tempfile::tempdir().expect("temp");
    checkout_of(temp.path(), b"a\r\nb\r\n", b"a\r\nb\r\n");
    assert_eq!(unified(temp.path(), false, None), "");

    let other = tempfile::tempdir().expect("temp");
    checkout_of(other.path(), b"a\r\nb\r\n", b"a\nb\n");
    let diff = unified(other.path(), false, None);
    assert!(diff.contains("@@ -1,2 +1,2 @@"), "{diff}");
    // The CR of the blob side is shown as a replacement character.
    assert!(diff.contains("-a\u{FFFD}\n"), "{diff}");
    assert!(diff.contains("+a\n"), "{diff}");
}

/// An index entry whose stat data matches its file is unchanged without the
/// file being read. The file is changed behind the entry's back (Windows) or
/// made unreadable (Unix), and is still reported unchanged. Without the stat
/// data the same state is a change.
#[test]
fn a_file_whose_stat_matches_the_index_is_not_read() {
    let temp = tempfile::tempdir().expect("temp");
    let repo = init(temp.path());
    let tree_id = commit(&repo, &[("s.txt", b"abcd\n")], "first", &[]);
    let tree = repo
        .find_commit(tree_id)
        .expect("commit")
        .tree_id()
        .expect("tree")
        .detach();
    let path = temp.path().join("s.txt");
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    let set_old = || {
        fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .expect("open")
            .set_modified(old)
            .expect("mtime");
    };
    set_old();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).expect("chmod");
    }

    let mut index = repo.index_from_tree(&tree).expect("index");
    let metadata = gix::index::fs::Metadata::from_path_no_follow(&path).expect("metadata");
    let stat = gix::index::entry::Stat::from_fs(&metadata).expect("stat");
    for entry in index.entries_mut() {
        entry.stat = stat;
    }
    let mut file = fs::File::create(repo.index_path()).expect("index file");
    index
        .write_to(&mut file, gix::index::write::Options::default())
        .expect("write index");
    drop(file);

    #[cfg(windows)]
    {
        fs::write(&path, "wxyz\n").expect("overwrite");
        set_old();
    }
    assert_eq!(unified(temp.path(), false, None), "");

    // The control: with no recorded stat data the file is read.
    #[cfg(windows)]
    {
        write_index(&repo, tree);
        assert!(unified(temp.path(), false, None).contains("+wxyz\n"));
    }
}

/// Run `read` on another thread and fail the test if it has not returned
/// within 20 seconds, so a read that blocks is a failure, not a hang.
#[cfg(unix)]
fn bounded<T: Send + 'static>(read: impl FnOnce() -> T + Send + 'static) -> T {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = sender.send(read());
    });
    receiver
        .recv_timeout(std::time::Duration::from_secs(20))
        .expect("the read did not return within 20 seconds")
}

#[test]
fn more_branches_than_listed_still_lists_the_worktrees() {
    let temp = tempfile::tempdir().expect("temp");
    let (main, linked, _) = linked(temp.path(), true);
    let tip = fs::read_to_string(main.join(".git/refs/heads/side")).expect("side");
    let heads = main.join(".git/refs/heads");
    for number in 0..=history::MAX_BRANCHES {
        fs::write(heads.join(format!("b{number:04}")), &tip).expect("branch");
    }

    let output = run_in(&linked, temp.path(), &request(GitReadOperation::Branches)).expect("b");
    assert!(output.truncated, "the branch list was cut");
    assert!(
        output.text.ends_with("worktrees:\n  wt1 side\n"),
        "{}",
        output.text
    );
}

#[test]
fn entries_that_fill_the_worktree_listing_mark_it_truncated() {
    let temp = tempfile::tempdir().expect("temp");
    let (main, linked, _) = linked(temp.path(), true);
    // Plain files are not worktrees, but they use up the listing's limit.
    let folder = main.join(".git/worktrees");
    for number in 0..=history::MAX_WORKTREES {
        fs::write(folder.join(format!("f{number:04}")), "").expect("file");
    }

    let output = run_in(&linked, temp.path(), &request(GitReadOperation::Branches)).expect("b");
    assert!(output.truncated, "{}", output.text);
    assert!(output.text.contains("worktrees:\n"), "{}", output.text);
}

#[test]
fn an_unreadable_or_invalid_worktree_head_is_named_not_detached() {
    let temp = tempfile::tempdir().expect("temp");
    let (main, linked, _) = linked(temp.path(), true);
    let unreadable = main.join(".git/worktrees/wt2");
    // A folder where the HEAD file belongs cannot be read as one.
    fs::create_dir_all(unreadable.join("HEAD")).expect("wt2");
    let invalid = main.join(".git/worktrees/wt3");
    fs::create_dir_all(&invalid).expect("wt3");
    fs::write(invalid.join("HEAD"), "not a ref\n").expect("head");

    let output = run_in(&linked, temp.path(), &request(GitReadOperation::Branches))
        .expect("branches")
        .text;
    assert!(
        output.ends_with("worktrees:\n  wt1 side\n  wt2 (HEAD unreadable)\n  wt3 (HEAD invalid)\n"),
        "{output}"
    );
}

#[test]
fn an_entry_limit_marks_the_output_without_stopping_later_text() {
    let mut out = output::Output::new(64);
    out.mark_truncated();
    assert!(out.push("after the limit\n"));
    assert!(!out.push(&"x".repeat(100)));
    assert!(!out.push("y"));
    let (text, truncated) = out.finish();
    assert!(truncated);
    assert_eq!(text.len(), 64);
    assert!(text.starts_with("after the limit\n"));
}

/// A FIFO at `path`, made with the `mkfifo` program.
#[cfg(unix)]
fn make_fifo(path: &Path) {
    let status = std::process::Command::new("mkfifo")
        .arg(path)
        .status()
        .expect("mkfifo");
    assert!(status.success(), "mkfifo failed");
}

#[cfg(unix)]
#[test]
fn a_fifo_pointer_file_is_refused_without_blocking() {
    let temp = tempfile::tempdir().expect("temp");
    let (_, linked, admin) = linked(temp.path(), true);
    fs::remove_file(admin.join("commondir")).expect("remove");
    make_fifo(&admin.join("commondir"));

    let boundary = temp.path().to_path_buf();
    let result =
        bounded(move || run_in(&linked, &boundary, &request(GitReadOperation::Log)).map(|_| ()));
    assert!(
        matches!(result, Err(GitReadError::Refused(_))),
        "{result:?}"
    );
}

/// A pointer file is never read through a link, even one whose target holds
/// a valid pointer inside the boundary. Ordinary pointer files still work.
#[cfg(unix)]
#[test]
fn a_linked_pointer_file_is_refused_and_an_ordinary_one_is_read() {
    let temp = tempfile::tempdir().expect("temp");
    let (main, linked, admin) = linked(temp.path(), true);
    // The control: the ordinary layout reads.
    run_in(&linked, temp.path(), &request(GitReadOperation::Log)).expect("ordinary pointers");

    // A second worktree whose HEAD is a link to a valid HEAD file.
    let second = main.join(".git/worktrees/wt2");
    fs::create_dir_all(&second).expect("wt2");
    let real_head = temp.path().join("real-head");
    fs::write(&real_head, "ref: refs/heads/side\n").expect("real head");
    std::os::unix::fs::symlink(&real_head, second.join("HEAD")).expect("head link");
    let branches = run_in(&linked, temp.path(), &request(GitReadOperation::Branches))
        .expect("branches")
        .text;
    assert!(
        branches.ends_with("  wt1 side\n  wt2 (HEAD unreadable)\n"),
        "{branches}"
    );

    // The commondir pointer as a link to a file with the same, valid text.
    let real_commondir = temp.path().join("real-commondir");
    fs::copy(admin.join("commondir"), &real_commondir).expect("copy");
    fs::remove_file(admin.join("commondir")).expect("remove");
    std::os::unix::fs::symlink(&real_commondir, admin.join("commondir")).expect("link");
    assert!(matches!(
        run_in(&linked, temp.path(), &request(GitReadOperation::Log)),
        Err(GitReadError::Refused("a Git pointer file is a link"))
    ));
}

/// `gix` reads the configuration while it opens. A configuration link to a
/// FIFO would hold that open, so the link must be refused before it.
#[cfg(unix)]
#[test]
fn a_linked_configuration_is_refused_before_the_repository_is_opened() {
    let temp = tempfile::tempdir().expect("temp");
    let work = temp.path().join("work");
    fs::create_dir(&work).expect("work");
    two_commits(&work);
    let fifo = temp.path().join("config-fifo");
    make_fifo(&fifo);
    let config = work.join(".git/config");
    fs::remove_file(&config).expect("remove");
    std::os::unix::fs::symlink(&fifo, &config).expect("link");

    let boundary = temp.path().to_path_buf();
    let result =
        bounded(move || run_in(&work, &boundary, &request(GitReadOperation::Log)).map(|_| ()));
    assert!(
        matches!(result, Err(GitReadError::Refused(_))),
        "{result:?}"
    );
}
