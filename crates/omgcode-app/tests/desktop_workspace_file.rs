//! View a file of the open session's workspace and open it with another
//! application (ADR-0155): the file is named by relative components, read
//! through the broker without the `read` preference, and an application is
//! started only after a native confirmation, chosen by an identifier Rust
//! looked up. The diff view (ADR-0159) compares the file with its version in
//! `HEAD`, read in process with no Git program.

mod common;

use std::fs;
use std::sync::Mutex;

use omgcode_app::desktop::{
    Confirmation, DesktopError, DesktopService, FileDiffView, FileHandlers, FileView,
    FolderPurpose, SettingsPrompt,
};
use serde_json::json;
use uuid::Uuid;

use common::{Fixture, Workspace, json_of, text_only, wire};

fn new_session(service: &DesktopService, workspace: &Workspace) -> Uuid {
    service
        .session_create(wire(
            json!({"workspace_id": workspace.id, "title": "files"}),
        ))
        .expect("create session")
        .session_id
}

fn view(service: &DesktopService, session: Uuid, path: &[&str]) -> Result<FileView, DesktopError> {
    service.workspace_file_view(wire(json!({"session_id": session, "path": path})))
}

fn diff(
    service: &DesktopService,
    session: Uuid,
    path: &[&str],
) -> Result<FileDiffView, DesktopError> {
    service.workspace_file_diff(wire(json!({"session_id": session, "path": path})))
}

const SIGNATURE: &str = "Test <test@example.invalid> 1700000000 +0000";

/// Make `directory` a repository whose one commit holds `files`, with `gix`
/// alone, so no Git program runs.
fn commit(directory: &std::path::Path, files: &[(&str, &str)]) {
    let repo = gix::ThreadSafeRepository::init_opts(
        directory,
        gix::create::Kind::WithWorktree,
        gix::create::Options::default(),
        gix::open::Options::isolated(),
    )
    .expect("init")
    .to_thread_local();
    let mut editor = repo.empty_tree().edit().expect("editor");
    for (name, text) in files {
        let id = repo.write_blob(text.as_bytes()).expect("blob").detach();
        editor
            .upsert(*name, gix::object::tree::EntryKind::Blob, id)
            .expect("upsert");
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
}

fn handlers(
    service: &DesktopService,
    session: Uuid,
    path: &[&str],
) -> Result<FileHandlers, DesktopError> {
    service.workspace_file_handlers(wire(json!({"session_id": session, "path": path})))
}

/// A native dialog that answers every confirmation the same way and keeps what
/// it was asked. `during` runs while it is open.
struct Prompt {
    confirm: bool,
    asked: Mutex<Vec<String>>,
    during: Option<Box<dyn Fn() + Send + Sync>>,
}

impl Prompt {
    fn new(confirm: bool) -> Self {
        Self {
            confirm,
            asked: Mutex::new(Vec::new()),
            during: None,
        }
    }

    fn asked(&self) -> Vec<String> {
        self.asked.lock().expect("asked").clone()
    }
}

impl SettingsPrompt for Prompt {
    fn pick_folder(
        &self,
        _purpose: FolderPurpose,
        _start: Option<&std::path::Path>,
    ) -> Option<std::path::PathBuf> {
        None
    }

    fn confirm(&self, confirmation: &Confirmation) -> bool {
        self.asked
            .lock()
            .expect("asked")
            .push(format!("{}\n{}", confirmation.title, confirmation.message));
        if let Some(during) = &self.during {
            during();
        }
        self.confirm
    }
}

/// The operator's view needs no `read` preference, returns the whole text,
/// and says when a file is binary or too large without returning it.
#[test]
fn views_text_and_names_binary_and_large_files_without_the_read_preference() {
    let fixture = Fixture::new();
    let workspace = fixture.workspace("project", text_only());
    fs::create_dir(workspace.path.join("src")).expect("src");
    fs::write(workspace.path.join("src").join("lib.rs"), "fn main() {}\n").expect("file");
    fs::write(workspace.path.join("empty.txt"), "").expect("file");
    fs::write(
        workspace.path.join("image.png"),
        [0x89, b'P', b'N', b'G', 0, 1],
    )
    .expect("file");
    fs::write(workspace.path.join("latin1.txt"), [b'c', b'a', b'f', 0xe9]).expect("file");
    fs::write(workspace.path.join("big.log"), vec![b'x'; 1024 * 1024 + 1]).expect("file");
    fs::write(workspace.path.join("edge.log"), vec![b'x'; 1024 * 1024]).expect("file");
    let service = fixture.service("http://127.0.0.1:1234/v1");
    let session = new_session(&service, &workspace);

    let shown = json_of(&view(&service, session, &["src", "lib.rs"]).expect("text"));
    assert_eq!(
        shown,
        json!({"state": "text", "text": "fn main() {}\n", "max_bytes": 1_048_576})
    );
    assert_eq!(
        json_of(&view(&service, session, &["empty.txt"]).expect("empty"))["state"],
        "text"
    );
    for binary in ["image.png", "latin1.txt"] {
        let shown = json_of(&view(&service, session, &[binary]).expect("binary"));
        assert_eq!(shown["state"], "binary", "{binary}");
        assert_eq!(shown["text"], "", "{binary}");
    }
    let large = json_of(&view(&service, session, &["big.log"]).expect("large"));
    assert_eq!(large["state"], "too_large");
    assert_eq!(large["text"], "");
    let edge = json_of(&view(&service, session, &["edge.log"]).expect("at the bound"));
    assert_eq!(edge["state"], "text");
}

#[test]
fn refuses_folders_missing_files_the_store_and_unacceptable_paths() {
    let fixture = Fixture::new();
    let workspace = fixture.workspace("project", text_only());
    fs::create_dir(workspace.path.join("src")).expect("src");
    fs::create_dir(workspace.path.join(".OMGCode")).expect("store");
    fs::write(workspace.path.join(".OMGCode").join("ledger"), "secret").expect("store file");
    let service = fixture.service("http://127.0.0.1:1234/v1");
    let session = new_session(&service, &workspace);

    let missing = view(&service, session, &["missing.txt"]).expect_err("missing");
    assert_eq!(missing.code(), "not_found");
    for path in [
        &[][..],
        &["src"],
        &[".OMGCode", "ledger"],
        &[".omgcode", "ledger"],
        &[".."],
        &["src/../x"],
        &["a\\b"],
        &["a\0b"],
    ] {
        for error in [
            view(&service, session, path).expect_err("view refused"),
            handlers(&service, session, path).expect_err("handlers refused"),
        ] {
            assert_eq!(error.code(), "invalid_request", "{path:?}");
            assert!(!error.message().contains("project"), "{}", error.message());
            assert!(!error.message().contains("secret"), "{}", error.message());
        }
    }
    let error = view(&service, Uuid::new_v4(), &["a.txt"]).expect_err("unknown session");
    assert_eq!(error.code(), "not_found");
}

#[cfg(unix)]
#[test]
fn a_link_is_not_followed_even_inside_the_workspace() {
    let fixture = Fixture::new();
    let workspace = fixture.workspace("project", text_only());
    let outside = fixture.development.join("outside.txt");
    fs::write(&outside, "outside secret").expect("outside");
    fs::write(workspace.path.join("inside.txt"), "inside").expect("inside");
    std::os::unix::fs::symlink(&outside, workspace.path.join("out.txt")).expect("link out");
    std::os::unix::fs::symlink("inside.txt", workspace.path.join("in.txt")).expect("link in");
    fs::hard_link(
        workspace.path.join("inside.txt"),
        workspace.path.join("hard.txt"),
    )
    .expect("hard link");
    let service = fixture.service("http://127.0.0.1:1234/v1");
    let session = new_session(&service, &workspace);

    for name in ["out.txt", "in.txt", "hard.txt"] {
        let error = view(&service, session, &[name]).expect_err("refused");
        assert_eq!(error.code(), "invalid_request", "{name}");
        let error = handlers(&service, session, &[name]).expect_err("refused");
        assert_eq!(error.code(), "invalid_request", "{name}");
    }
}

/// An identifier that names no handler is refused before any dialog, so the
/// webview cannot make Rust ask about, or start, a program it named.
#[test]
fn an_unknown_application_is_refused_before_any_dialog() {
    let fixture = Fixture::new();
    let workspace = fixture.workspace("project", text_only());
    fs::write(workspace.path.join("a.txt"), "x").expect("file");
    let service = fixture.service("http://127.0.0.1:1234/v1");
    let session = new_session(&service, &workspace);
    let prompt = Prompt::new(true);

    for id in [
        "/bin/sh",
        "C:\\Windows\\System32\\cmd.exe",
        "no-such-application.desktop",
        "",
        &"x".repeat(2048),
    ] {
        let error = service
            .workspace_file_open_with(
                wire(json!({"session_id": session, "path": ["a.txt"], "handler_id": id})),
                &prompt,
            )
            .expect_err("unknown handler");
        assert_eq!(error.code(), "invalid_request", "{id}");
    }
    assert!(prompt.asked().is_empty());
}

#[test]
fn requests_name_no_host_path_or_program() {
    let id = Uuid::new_v4();
    let view_rejected = |value: serde_json::Value| {
        serde_json::from_value::<omgcode_app::desktop::WorkspaceFileRequest>(value).is_err()
    };
    assert!(view_rejected(json!({"session_id": id})));
    assert!(view_rejected(json!({"session_id": id, "path": "a.txt"})));
    assert!(view_rejected(
        json!({"session_id": id, "path": ["a"], "root": "/"})
    ));
    let open_rejected = |value: serde_json::Value| {
        serde_json::from_value::<omgcode_app::desktop::WorkspaceOpenWithRequest>(value).is_err()
    };
    assert!(open_rejected(json!({"session_id": id, "path": ["a"]})));
    assert!(open_rejected(
        json!({"session_id": id, "path": ["a"], "handler_id": "x", "program": "/bin/sh"})
    ));
    assert!(open_rejected(
        json!({"session_id": id, "path": ["a"], "handler_id": "x", "arguments": ["-c"]})
    ));
}

/// The launch tests read the operator's desktop from the environment, so they
/// run in a child test process whose environment names a fake desktop made by
/// the parent: its XDG folders, one MIME glob, one desktop entry, and a
/// program that records its arguments.
#[cfg(target_os = "linux")]
mod linux_launch {
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::time::{Duration, Instant};

    use super::*;

    const DESKTOP_ENV: &str = "OMGCODE_TEST_FAKE_DESKTOP";
    /// Longer than the child's own waits, which each stop at 30 seconds.
    const CHILD_DEADLINE: Duration = Duration::from_secs(120);

    #[test]
    fn opens_with_a_listed_application_only_after_confirmation() {
        let root = tempfile::tempdir().expect("fake desktop");
        let data = root.path().join("data");
        let bin = root.path().join("bin");
        let empty = root.path().join("empty");
        for folder in [
            data.join("applications"),
            data.join("mime"),
            bin.clone(),
            empty.clone(),
        ] {
            fs::create_dir_all(folder).expect("create folder");
        }
        fs::write(
            data.join("mime").join("globs2"),
            "50:text/x-notes:*.notes\n",
        )
        .expect("globs");
        common::write_script(
            &bin.join("record"),
            "#!/bin/sh\nPATH=/usr/bin:/bin\nout=\"$OMGCODE_TEST_FAKE_DESKTOP/out\"\nprintf '%s\\n' \"$@\" > \"$out.tmp\"\nmv \"$out.tmp\" \"$out\"\n",
        );
        fs::write(
            data.join("applications").join("record.desktop"),
            "[Desktop Entry]\nType=Application\nName=Recorder\nExec=record --open %f\nMimeType=text/x-notes;\n",
        )
        .expect("entry");
        let mut child = Command::new(std::env::current_exe().expect("test binary"))
            .args([
                "--exact",
                "linux_launch::in_a_fake_desktop",
                "--ignored",
                "--test-threads=1",
                "--nocapture",
            ])
            .env(DESKTOP_ENV, root.path())
            .env("XDG_DATA_HOME", &data)
            .env("XDG_DATA_DIRS", &empty)
            .env("XDG_CONFIG_HOME", &empty)
            .env("XDG_CONFIG_DIRS", &empty)
            .env("XDG_CURRENT_DESKTOP", "Test")
            .env("PATH", &bin)
            .spawn()
            .expect("start the child test");
        // A child that never finishes fails this test instead of hanging it.
        let deadline = Instant::now() + CHILD_DEADLINE;
        let status = loop {
            if let Some(status) = child.try_wait().expect("poll the child test") {
                break status;
            }
            if Instant::now() >= deadline {
                child.kill().expect("end the child test");
                let ended = child.wait().expect("reap the child test");
                panic!("the child test did not finish within {CHILD_DEADLINE:?}: {ended}");
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        assert!(status.success(), "the child test failed: {status}");
    }

    fn wait_for(path: &Path) -> String {
        let deadline = Instant::now() + Duration::from_secs(30);
        while !path.exists() {
            assert!(Instant::now() < deadline, "the application did not run");
            std::thread::sleep(Duration::from_millis(20));
        }
        fs::read_to_string(path).expect("read record")
    }

    #[test]
    #[ignore = "run by opens_with_a_listed_application_only_after_confirmation"]
    fn in_a_fake_desktop() {
        let root = PathBuf::from(std::env::var_os(DESKTOP_ENV).expect("run by the parent test"));
        let out = root.join("out");
        let fixture = Fixture::new();
        let workspace = fixture.workspace("project", text_only());
        fs::write(workspace.path.join("todo.notes"), "buy milk").expect("file");
        fs::write(workspace.path.join("moved.notes"), "x").expect("file");
        let service = fixture.service("http://127.0.0.1:1234/v1");
        let session = new_session(&service, &workspace);

        let listed = json_of(&handlers(&service, session, &["todo.notes"]).expect("handlers"));
        assert_eq!(
            listed,
            json!({"handlers": [{"id": "record.desktop", "name": "Recorder", "default": false}], "note": null})
        );
        let open = |path: &str, prompt: &Prompt| {
            service.workspace_file_open_with(
                wire(
                    json!({"session_id": session, "path": [path], "handler_id": "record.desktop"}),
                ),
                prompt,
            )
        };

        // Declined: nothing starts.
        let declined = Prompt::new(false);
        let error = open("todo.notes", &declined).expect_err("declined");
        assert_eq!(error.code(), "cancelled");
        std::thread::sleep(Duration::from_millis(300));
        assert!(!out.exists(), "a declined open started the application");

        // A file replaced by a link while the dialog is open is not opened.
        let mut replaced = Prompt::new(true);
        let moved = workspace.path.join("moved.notes");
        let outside = fixture.development.join("outside.notes");
        fs::write(&outside, "outside").expect("outside");
        replaced.during = Some(Box::new(move || {
            fs::remove_file(&moved).expect("remove");
            std::os::unix::fs::symlink(&outside, &moved).expect("link");
        }));
        let error = open("moved.notes", &replaced).expect_err("replaced");
        assert_eq!(error.code(), "invalid_request");
        std::thread::sleep(Duration::from_millis(300));
        assert!(!out.exists(), "a replaced file was opened");

        // An entry whose arguments change while the dialog is open is not
        // started, though its program is the same.
        let entry = root
            .join("data")
            .join("applications")
            .join("record.desktop");
        let original = fs::read_to_string(&entry).expect("entry");
        let mut changed = Prompt::new(true);
        let (rewrite, rewritten) = (entry.clone(), original.replace("--open", "--other"));
        changed.during = Some(Box::new(move || {
            fs::write(&rewrite, &rewritten).expect("rewrite entry");
        }));
        let error = open("todo.notes", &changed).expect_err("changed");
        assert_eq!(error.code(), "invalid_request");
        std::thread::sleep(Duration::from_millis(300));
        assert!(!out.exists(), "a changed entry was started");
        fs::write(&entry, &original).expect("restore entry");

        // Confirmed: the dialog names the application, its program, and the
        // file, and says where it runs; then the program gets the file.
        let confirmed = Prompt::new(true);
        open("todo.notes", &confirmed).expect("opened");
        let asked = confirmed.asked();
        assert_eq!(asked.len(), 1);
        let file = workspace.path.join("todo.notes");
        let message = asked.first().expect("asked");
        assert!(
            message.starts_with("Open with another application\n"),
            "{message}"
        );
        assert!(
            message.contains("Open todo.notes with Recorder?"),
            "{message}"
        );
        assert!(
            message.contains(&format!(
                "Program: {}",
                root.join("bin").join("record").display()
            )),
            "{message}"
        );
        assert!(
            message.contains(&format!("File: {}", file.display())),
            "{message}"
        );
        assert!(message.contains("outside the sandbox"), "{message}");
        let recorded = wait_for(&out);
        assert_eq!(
            recorded.lines().collect::<Vec<_>>(),
            ["--open", file.to_str().expect("unicode")]
        );
    }
}

/// The diff view compares the working file with its `HEAD` blob without the
/// `read` preference, says when a file is new, and returns runs that count
/// both sides' lines.
#[test]
fn diffs_a_file_with_its_head_version() {
    let fixture = Fixture::new();
    let workspace = fixture.workspace("project", text_only());
    commit(
        &workspace.path,
        &[("src/lib.rs", "one\ntwo\nthree\n"), ("same.txt", "x\n")],
    );
    fs::create_dir(workspace.path.join("src")).expect("src");
    fs::write(
        workspace.path.join("src").join("lib.rs"),
        "one\nTWO\nthree\nfour\n",
    )
    .expect("file");
    fs::write(workspace.path.join("same.txt"), "x\n").expect("file");
    fs::write(workspace.path.join("new.txt"), "a\nb\n").expect("file");
    let service = fixture.service("http://127.0.0.1:1234/v1");
    let session = new_session(&service, &workspace);

    let changed = json_of(&diff(&service, session, &["src", "lib.rs"]).expect("diff"));
    assert_eq!(
        changed,
        json!({
            "state": "text",
            "note": null,
            "in_head": true,
            "old_text": "one\ntwo\nthree\n",
            "new_text": "one\nTWO\nthree\nfour\n",
            "runs": [
                {"kind": "same", "lines": 1},
                {"kind": "removed", "lines": 1},
                {"kind": "added", "lines": 1},
                {"kind": "same", "lines": 1},
                {"kind": "added", "lines": 1},
            ],
            "line_endings_normalized": false,
            "max_bytes": 1_048_576,
        })
    );
    let same = json_of(&diff(&service, session, &["same.txt"]).expect("same"));
    assert_eq!(same["runs"], json!([{"kind": "same", "lines": 1}]));
    let new = json_of(&diff(&service, session, &["new.txt"]).expect("new"));
    assert_eq!(new["in_head"], false);
    assert_eq!(new["old_text"], "");
    assert_eq!(new["runs"], json!([{"kind": "added", "lines": 2}]));
}

/// A folder that is not a repository, a binary side, and a missing file are
/// states or controlled errors; a link is not followed.
#[test]
fn diff_names_states_and_refuses_what_view_refuses() {
    let fixture = Fixture::new();
    let workspace = fixture.workspace("project", text_only());
    fs::write(workspace.path.join("plain.txt"), "x\n").expect("file");
    let service = fixture.service("http://127.0.0.1:1234/v1");
    let session = new_session(&service, &workspace);

    let plain = json_of(&diff(&service, session, &["plain.txt"]).expect("no repository"));
    assert_eq!(plain["state"], "not_repository");
    assert_eq!(plain["new_text"], "");

    commit(&workspace.path, &[("bin.dat", "a\u{0}b")]);
    fs::write(workspace.path.join("bin.dat"), "text now\n").expect("file");
    let binary = json_of(&diff(&service, session, &["bin.dat"]).expect("binary"));
    assert_eq!(binary["state"], "binary");
    assert_eq!(binary["old_text"], "");
    assert_eq!(binary["new_text"], "");

    let missing = diff(&service, session, &["missing.txt"]).expect_err("missing");
    assert_eq!(missing.code(), "not_found");
    let store = diff(&service, session, &[".OMGCode", "ledger"]).expect_err("store");
    assert_eq!(store.code(), "invalid_request");
    let empty = diff(&service, session, &[]).expect_err("empty");
    assert_eq!(empty.code(), "invalid_request");
    let unknown = diff(&service, Uuid::new_v4(), &["plain.txt"]).expect_err("unknown");
    assert_eq!(unknown.code(), "not_found");

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("plain.txt", workspace.path.join("link.txt")).expect("link");
        let link = diff(&service, session, &["link.txt"]).expect_err("link");
        assert_eq!(link.code(), "invalid_request");
    }
}
