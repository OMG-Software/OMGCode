use std::fs;
use std::path::Path;

use super::*;

const SIGNATURE: &str = "Test <test@example.invalid> 1700000000 +0000";

fn run(change: LineChange, lines: u32) -> LineRun {
    LineRun { change, lines }
}

/// A repository whose one commit holds `entries`, made with `gix` alone so no
/// Git program is needed. Each entry is a path, its kind, and its bytes.
fn repository(directory: &Path, entries: &[(&str, EntryKind, &[u8])]) -> gix::Repository {
    let repo = gix::ThreadSafeRepository::init_opts(
        directory,
        gix::create::Kind::WithWorktree,
        gix::create::Options::default(),
        gix::open::Options::isolated(),
    )
    .expect("init")
    .to_thread_local();
    let mut editor = repo.empty_tree().edit().expect("editor");
    for (name, kind, bytes) in entries {
        let id = repo.write_blob(bytes).expect("blob").detach();
        editor.upsert(*name, *kind, id).expect("upsert");
    }
    let tree = editor.write().expect("tree").detach();
    let signature = gix::actor::SignatureRef::from_bytes(SIGNATURE.as_bytes()).expect("sig");
    repo.commit_as(
        signature,
        signature,
        "HEAD",
        "first",
        tree,
        std::iter::empty::<gix::ObjectId>(),
    )
    .expect("commit");
    repo
}

/// The broker's anchored handle on `directory`, as a registered workspace
/// would have it.
fn anchored(directory: &Path) -> crate::git_status::ObjectsHandle {
    let folder = crate::workspace::open_directory(directory).expect("open");
    let identity = omgcode_platform::directory_identity(&folder).expect("identity");
    let empty = RelativePath::new(Path::new("")).expect("empty");
    crate::git_status::ObjectsHandle {
        handle: Workspace::open(directory, identity, &empty, identity).expect("workspace"),
        objects: ".git/objects",
    }
}

/// The loose object path of the blob at `path` in `HEAD`.
#[cfg(unix)]
fn loose_object(directory: &Path, repo: &gix::Repository, path: &str) -> std::path::PathBuf {
    let id = repo
        .rev_parse_single(format!("HEAD:{path}").as_str())
        .expect("blob")
        .detach()
        .to_hex()
        .to_string();
    let (folder, name) = id.split_at(2);
    directory.join(".git/objects").join(folder).join(name)
}

fn components(path: &str) -> Vec<String> {
    path.split('/').map(str::to_owned).collect()
}

#[test]
fn line_runs_align_both_sides() {
    assert_eq!(line_runs("", ""), Vec::new());
    assert_eq!(
        line_runs("a\nb\nc\n", "a\nb\nc\n"),
        vec![run(LineChange::Same, 3)]
    );
    assert_eq!(line_runs("", "a\nb\n"), vec![run(LineChange::Added, 2)]);
    assert_eq!(line_runs("a\nb\n", ""), vec![run(LineChange::Removed, 2)]);
    assert_eq!(
        line_runs("a\nb\nc\nd\n", "a\nB\nc\nd\ne\n"),
        vec![
            run(LineChange::Same, 1),
            run(LineChange::Removed, 1),
            run(LineChange::Added, 1),
            run(LineChange::Same, 2),
            run(LineChange::Added, 1),
        ]
    );
}

#[test]
fn a_changed_final_newline_changes_the_last_line() {
    assert_eq!(
        line_runs("a\nb\n", "a\nb"),
        vec![
            run(LineChange::Same, 1),
            run(LineChange::Removed, 1),
            run(LineChange::Added, 1),
        ]
    );
}

/// The runs add up to each side's line count, as the webview checks.
#[test]
fn runs_add_up_to_each_sides_lines() {
    let old = "one\ntwo\nthree\nfour\nfive\nsix\n";
    let new = "zero\none\nthree\nFOUR\nfive\nsix\nseven";
    let runs = line_runs(old, new);
    let count = |changes: &[LineChange]| -> u32 {
        runs.iter()
            .filter(|entry| changes.contains(&entry.change))
            .map(|entry| entry.lines)
            .sum()
    };
    assert_eq!(count(&[LineChange::Same, LineChange::Removed]), 6);
    assert_eq!(count(&[LineChange::Same, LineChange::Added]), 7);
    assert!(runs.iter().all(|entry| entry.lines > 0));
    assert!(runs.windows(2).all(|pair| pair[0].change != pair[1].change));
}

#[test]
fn an_absent_head_version_shows_every_line_added() {
    let content = compare(HeadVersion::Absent, FileContent::Text("x\ny\n".to_owned()));
    assert_eq!(
        content,
        DiffContent::Text(TextDiff {
            in_head: false,
            old: String::new(),
            new: "x\ny\n".to_owned(),
            runs: vec![run(LineChange::Added, 2)],
            normalized: false,
        })
    );
}

#[test]
fn either_side_binary_or_too_large_returns_no_text() {
    let text = || FileContent::Text("a\n".to_owned());
    let head = |content| HeadVersion::Content(content);
    assert_eq!(
        compare(head(FileContent::Binary), text()),
        DiffContent::Binary
    );
    assert_eq!(
        compare(head(text()), FileContent::Binary),
        DiffContent::Binary
    );
    assert_eq!(
        compare(head(FileContent::TooLarge), text()),
        DiffContent::TooLarge
    );
    assert_eq!(
        compare(head(FileContent::Binary), FileContent::TooLarge),
        DiffContent::TooLarge
    );
    assert_eq!(
        compare(HeadVersion::Unavailable("why"), text()),
        DiffContent::Unavailable("why")
    );
}

/// A checkout that converted LF to CRLF is not shown as every line changed,
/// and a file whose stored version already has CR is compared as it is.
#[test]
fn crlf_is_compared_as_lf_only_when_head_has_no_cr() {
    let converted = compare(
        HeadVersion::Content(FileContent::Text("a\nb\n".to_owned())),
        FileContent::Text("a\r\nB\r\n".to_owned()),
    );
    let DiffContent::Text(diff) = converted else {
        panic!("{converted:?}");
    };
    assert!(diff.normalized);
    assert_eq!(diff.new, "a\nB\n");
    assert_eq!(
        diff.runs,
        vec![
            run(LineChange::Same, 1),
            run(LineChange::Removed, 1),
            run(LineChange::Added, 1),
        ]
    );

    let kept = compare(
        HeadVersion::Content(FileContent::Text("a\r\n".to_owned())),
        FileContent::Text("a\r\nb\r\n".to_owned()),
    );
    let DiffContent::Text(diff) = kept else {
        panic!("{kept:?}");
    };
    assert!(!diff.normalized);
    assert_eq!(diff.new, "a\r\nb\r\n");
}

#[test]
fn reads_the_head_blob_of_a_nested_path_as_stored() {
    let temp = tempfile::tempdir().expect("temp");
    let repo = repository(
        temp.path(),
        &[
            ("src/lib.rs", EntryKind::Blob, b"fn one() {}\n"),
            ("run.sh", EntryKind::BlobExecutable, b"echo hi\n"),
            ("image.bin", EntryKind::Blob, b"a\0b"),
            ("link", EntryKind::Link, b"src/lib.rs"),
        ],
    );
    assert_eq!(
        head_version(&repo, &anchored(temp.path()), &components("src/lib.rs")),
        HeadVersion::Content(FileContent::Text("fn one() {}\n".to_owned()))
    );
    assert_eq!(
        head_version(&repo, &anchored(temp.path()), &components("run.sh")),
        HeadVersion::Content(FileContent::Text("echo hi\n".to_owned()))
    );
    assert_eq!(
        head_version(&repo, &anchored(temp.path()), &components("image.bin")),
        HeadVersion::Content(FileContent::Binary)
    );
    assert_eq!(
        head_version(&repo, &anchored(temp.path()), &components("new.txt")),
        HeadVersion::Absent
    );
    assert_eq!(
        head_version(
            &repo,
            &anchored(temp.path()),
            &components("src/lib.rs/below")
        ),
        HeadVersion::Absent
    );
    assert_eq!(
        head_version(&repo, &anchored(temp.path()), &components("link")),
        HeadVersion::Unavailable("the HEAD version is not a regular file")
    );
    assert_eq!(
        head_version(&repo, &anchored(temp.path()), &components("src")),
        HeadVersion::Unavailable("the HEAD version is not a regular file")
    );
}

#[test]
fn a_head_blob_over_the_bound_is_not_read() {
    let temp = tempfile::tempdir().expect("temp");
    let large = vec![b'x'; MAX_VIEW_BYTES + 1];
    let edge = vec![b'y'; MAX_VIEW_BYTES];
    let repo = repository(
        temp.path(),
        &[
            ("large.txt", EntryKind::Blob, &large),
            ("edge.txt", EntryKind::Blob, &edge),
        ],
    );
    assert_eq!(
        head_version(&repo, &anchored(temp.path()), &components("large.txt")),
        HeadVersion::Content(FileContent::TooLarge)
    );
    assert!(matches!(
        head_version(&repo, &anchored(temp.path()), &components("edge.txt")),
        HeadVersion::Content(FileContent::Text(text)) if text.len() == MAX_VIEW_BYTES
    ));
}

#[test]
fn a_branch_with_no_commit_has_no_head_version() {
    let temp = tempfile::tempdir().expect("temp");
    let repo = gix::ThreadSafeRepository::init_opts(
        temp.path(),
        gix::create::Kind::WithWorktree,
        gix::create::Options::default(),
        gix::open::Options::isolated(),
    )
    .expect("init")
    .to_thread_local();
    fs::write(temp.path().join("new.txt"), "x\n").expect("file");
    assert_eq!(
        head_version(&repo, &anchored(temp.path()), &components("new.txt")),
        HeadVersion::Absent
    );
}

#[test]
fn a_repository_with_an_alternate_object_store_is_refused() {
    let temp = tempfile::tempdir().expect("temp");
    let other = tempfile::tempdir().expect("other");
    repository(other.path(), &[("a.txt", EntryKind::Blob, b"outside\n")]);
    repository(temp.path(), &[("a.txt", EntryKind::Blob, b"inside\n")]);
    let info = temp.path().join(".git/objects/info");
    fs::create_dir_all(&info).expect("info");
    fs::write(
        info.join("alternates"),
        format!("{}\n", other.path().join(".git/objects").display()),
    )
    .expect("alternates");
    // Reopened, so `gix` itself sees the alternate store.
    let repo = gix::open_opts(temp.path(), gix::open::Options::isolated()).expect("open");
    assert_eq!(
        head_version(&repo, &anchored(temp.path()), &components("a.txt")),
        HeadVersion::Unavailable(OBJECTS_OUTSIDE)
    );
}

/// An empty `alternates` file names no store, so the `HEAD` version is read
/// (ADR-0165); one with any content is still refused.
#[test]
fn an_empty_alternates_file_does_not_stop_the_head_version() {
    let temp = tempfile::tempdir().expect("temp");
    repository(temp.path(), &[("a.txt", EntryKind::Blob, b"inside\n")]);
    let info = temp.path().join(".git/objects/info");
    fs::create_dir_all(&info).expect("info");
    fs::write(info.join("alternates"), b"").expect("alternates");
    let repo = gix::open_opts(temp.path(), gix::open::Options::isolated()).expect("open");
    assert_eq!(
        head_version(&repo, &anchored(temp.path()), &components("a.txt")),
        HeadVersion::Content(FileContent::Text("inside\n".to_owned()))
    );
    fs::write(info.join("alternates"), b"# a comment\n").expect("alternates");
    let repo = gix::open_opts(temp.path(), gix::open::Options::isolated()).expect("open");
    assert_eq!(
        head_version(&repo, &anchored(temp.path()), &components("a.txt")),
        HeadVersion::Unavailable(OBJECTS_OUTSIDE)
    );
}

#[cfg(unix)]
#[test]
fn a_linked_object_file_or_folder_is_not_read() {
    use std::os::unix::fs::symlink;

    // The blob's loose file is a link to a copy outside the workspace.
    let temp = tempfile::tempdir().expect("temp");
    let outside = tempfile::tempdir().expect("outside");
    let repo = repository(temp.path(), &[("a.txt", EntryKind::Blob, b"a\n")]);
    let object = loose_object(temp.path(), &repo, "a.txt");
    fs::copy(&object, outside.path().join("copy")).expect("copy");
    fs::remove_file(&object).expect("remove");
    symlink(outside.path().join("copy"), &object).expect("link");
    assert_eq!(
        head_version(&repo, &anchored(temp.path()), &components("a.txt")),
        HeadVersion::Unavailable(OBJECTS_LINKED)
    );

    // A hard link has a second name, which may be outside the workspace.
    let temp = tempfile::tempdir().expect("temp");
    let repo = repository(temp.path(), &[("a.txt", EntryKind::Blob, b"a\n")]);
    let object = loose_object(temp.path(), &repo, "a.txt");
    fs::hard_link(&object, temp.path().join("second")).expect("hard link");
    assert_eq!(
        head_version(&repo, &anchored(temp.path()), &components("a.txt")),
        HeadVersion::Unavailable(OBJECTS_LINKED)
    );

    // A link in the pack folder could be a pack from anywhere.
    let temp = tempfile::tempdir().expect("temp");
    let repo = repository(temp.path(), &[("a.txt", EntryKind::Blob, b"a\n")]);
    let pack = temp.path().join(".git/objects/pack");
    fs::create_dir_all(&pack).expect("pack");
    symlink(outside.path().join("copy"), pack.join("pack-1.pack")).expect("link");
    assert_eq!(
        head_version(&repo, &anchored(temp.path()), &components("a.txt")),
        HeadVersion::Unavailable(OBJECTS_LINKED)
    );

    // The whole object folder is a link to a copy outside the workspace.
    let temp = tempfile::tempdir().expect("temp");
    let moved = tempfile::tempdir().expect("moved");
    let repo = repository(temp.path(), &[("a.txt", EntryKind::Blob, b"a\n")]);
    let objects = temp.path().join(".git/objects");
    fs::rename(&objects, moved.path().join("objects")).expect("move");
    symlink(moved.path().join("objects"), &objects).expect("link");
    assert_eq!(
        head_version(&repo, &anchored(temp.path()), &components("a.txt")),
        HeadVersion::Unavailable(OBJECTS_LINKED)
    );
}

#[test]
fn ordinary_pack_files_are_read() {
    let temp = tempfile::tempdir().expect("temp");
    let repo = repository(temp.path(), &[("a.txt", EntryKind::Blob, b"a\n")]);
    let pack = temp.path().join(".git/objects/pack");
    fs::create_dir_all(&pack).expect("pack");
    // An ordinary file there is checked and passes; `gix` ignores a name
    // without a matching index.
    fs::write(pack.join("notes"), "x").expect("file");
    assert_eq!(
        head_version(&repo, &anchored(temp.path()), &components("a.txt")),
        HeadVersion::Content(FileContent::Text("a\n".to_owned()))
    );
}
