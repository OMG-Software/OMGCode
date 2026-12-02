use std::fs;
use std::path::Path;

use super::wire::{WIRE_VERSION, WireOk, WireReply, WireRequest, reply_cap};
use super::*;
use crate::git_read::GitReadOperation;

const SIGNATURE: &str = "Test <test@example.invalid> 1700000000 +0000";

/// A repository with one commit whose message is `message`.
fn repository(directory: &Path, message: &str) -> gix::ObjectId {
    let repo = gix::ThreadSafeRepository::init_opts(
        directory,
        gix::create::Kind::WithWorktree,
        gix::create::Options::default(),
        gix::open::Options::isolated(),
    )
    .expect("init")
    .to_thread_local();
    fs::write(directory.join("a.txt"), b"one\n").expect("file");
    let blob = repo.write_blob(b"one\n").expect("blob").detach();
    let mut editor = repo.empty_tree().edit().expect("editor");
    editor
        .upsert("a.txt", gix::object::tree::EntryKind::Blob, blob)
        .expect("upsert");
    let tree = editor.write().expect("tree").detach();
    let signature = gix::actor::SignatureRef::from_bytes(SIGNATURE.as_bytes()).expect("signature");
    repo.commit_as(
        signature,
        signature,
        "HEAD",
        message,
        tree,
        Vec::<gix::ObjectId>::new(),
    )
    .expect("commit")
    .detach()
}

fn request_for(directory: &Path, operation: GitReadOperation, max_bytes: usize) -> WireRequest {
    let canonical = fs::canonicalize(directory).expect("canonical");
    WireRequest::new(
        &canonical,
        &canonical,
        &GitReadRequest::new(operation),
        max_bytes,
    )
    .expect("request")
}

fn serve_bytes(input: &[u8]) -> (Result<(), GitWorkerError>, Vec<u8>) {
    let mut output = Vec::new();
    let result = serve(input, &mut output);
    (result, output)
}

#[test]
fn a_request_survives_encoding_and_reading() {
    let temp = tempfile::tempdir().expect("temp");
    let mut read = GitReadRequest::new(GitReadOperation::Log);
    read.revision = Some("HEAD".to_owned());
    read.limit = Some(5);
    let canonical = fs::canonicalize(temp.path()).expect("canonical");
    let request = WireRequest::new(&canonical, &canonical, &read, 1000).expect("request");
    let bytes = request.encode().expect("encode");
    let text = String::from_utf8(bytes.clone()).expect("utf-8");
    assert!(text.contains(&format!("\"version\":{WIRE_VERSION}")));
    let back = WireRequest::read(bytes.as_slice()).expect("read");
    assert_eq!(back, request);
    assert_eq!(back.read_request(), Some(read));
    back.check().expect("valid");
}

#[test]
fn a_request_with_an_unknown_field_or_version_is_refused() {
    let temp = tempfile::tempdir().expect("temp");
    let request = request_for(temp.path(), GitReadOperation::Status, 100);
    let mut value: serde_json::Value =
        serde_json::from_slice(&request.encode().expect("encode")).expect("json");
    value["extra"] = serde_json::json!(true);
    let bytes = serde_json::to_vec(&value).expect("bytes");
    assert!(WireRequest::read(bytes.as_slice()).is_err());
    let (result, output) = serve_bytes(&bytes);
    assert!(matches!(result, Err(GitWorkerError::Failed(_))));
    assert!(matches!(
        WireReply::decode(&output, 100),
        Ok(WireReply::Error(_))
    ));

    let mut future = request;
    future.version = WIRE_VERSION + 1;
    assert!(future.check().is_err());
}

#[test]
fn a_request_over_the_size_limit_is_refused() {
    let temp = tempfile::tempdir().expect("temp");
    let request = request_for(temp.path(), GitReadOperation::Status, 100);
    let mut big = request.encode().expect("encode");
    big.resize(MAX_REQUEST_BYTES + 1, b' ');
    assert!(WireRequest::read(big.as_slice()).is_err());
    let (result, _) = serve_bytes(&big);
    assert!(matches!(result, Err(GitWorkerError::Failed(_))));

    // The host refuses to send one as well.
    let mut long = request;
    long.worktree = format!("/{}", "a".repeat(MAX_REQUEST_BYTES));
    assert!(matches!(long.encode(), Err(GitWorkerError::Failed(_))));
}

#[test]
fn a_byte_limit_over_the_read_tool_limit_is_refused() {
    let temp = tempfile::tempdir().expect("temp");
    for bad in [0, MAX_READ_BYTES + 1, usize::MAX] {
        let mut request = request_for(temp.path(), GitReadOperation::Status, 100);
        request.max_bytes = bad;
        assert!(request.check().is_err(), "{bad}");
        let bytes = serde_json::to_vec(&request).expect("bytes");
        assert!(matches!(
            serve_bytes(&bytes).0,
            Err(GitWorkerError::Failed(_))
        ));
    }
    let mut ok = request_for(temp.path(), GitReadOperation::Status, MAX_READ_BYTES);
    assert!(ok.check().is_ok());
    ok.worktree = "relative".to_owned();
    assert!(ok.check().is_err());
}

#[test]
fn serve_returns_the_log_of_a_repository() {
    let temp = tempfile::tempdir().expect("temp");
    let commit = repository(temp.path(), "first commit");
    let request = request_for(temp.path(), GitReadOperation::Log, 4096);
    let (result, output) = serve_bytes(&request.encode().expect("encode"));
    result.expect("served");
    assert!(output.len() <= reply_cap(4096).expect("cap"));
    let WireReply::Ok(WireOk { text, truncated }) =
        WireReply::decode(&output, 4096).expect("reply")
    else {
        panic!("expected an ok reply");
    };
    assert!(!truncated);
    assert!(text.contains(&commit.to_string()), "{text}");
    assert!(text.contains("first commit"), "{text}");
}

#[test]
fn a_failed_read_is_a_served_error_reply() {
    let temp = tempfile::tempdir().expect("temp");
    let request = request_for(temp.path(), GitReadOperation::Status, 4096);
    let (result, output) = serve_bytes(&request.encode().expect("encode"));
    result.expect("a read error is still served");
    let WireReply::Error(error) = WireReply::decode(&output, 4096).expect("reply") else {
        panic!("expected an error reply");
    };
    assert_eq!(error.kind, GitWorkerErrorKind::NotRepository);

    let mut bad = GitReadRequest::new(GitReadOperation::Status);
    bad.limit = Some(3);
    let canonical = fs::canonicalize(temp.path()).expect("canonical");
    let request = WireRequest::new(&canonical, &canonical, &bad, 100).expect("request");
    let (result, output) = serve_bytes(&request.encode().expect("encode"));
    result.expect("served");
    assert!(matches!(
        WireReply::decode(&output, 100),
        Ok(WireReply::Error(error)) if error.kind == GitWorkerErrorKind::InvalidArgument
    ));
}

#[test]
fn garbage_input_is_an_error_without_a_panic() {
    let inputs: [&[u8]; 6] = [
        b"",
        b"not json",
        b"{}",
        b"[1,2,3]",
        b"\xff\xfe\x00",
        b"{\"version\":1,\"operation\":\"nope\"}",
    ];
    for input in inputs {
        let (result, output) = serve_bytes(input);
        assert!(
            matches!(result, Err(GitWorkerError::Failed(_))),
            "{input:?}"
        );
        assert!(matches!(
            WireReply::decode(&output, 100),
            Ok(WireReply::Error(_))
        ));
    }
}

#[test]
fn a_reply_the_host_cannot_trust_is_bounded_and_cleaned() {
    let reply = |value: serde_json::Value| serde_json::to_vec(&value).expect("bytes");
    // Too long for the byte limit.
    let long = reply(serde_json::json!({"ok": {"text": "x".repeat(101), "truncated": false}}));
    assert!(WireReply::decode(&long, 100).is_err());
    // An unknown field, a missing field, and an unknown kind.
    for bad in [
        serde_json::json!({"ok": {"text": "x", "truncated": false, "more": 1}}),
        serde_json::json!({"ok": {"text": "x"}}),
        serde_json::json!({"error": {"kind": "other", "message": "m"}}),
        serde_json::json!({"ok": {"text": "x", "truncated": false}, "error": {"kind": "refused", "message": "m"}}),
        serde_json::json!("ok"),
    ] {
        assert!(WireReply::decode(&reply(bad), 100).is_err());
    }
    // Control characters become U+FFFD, except newline and tab.
    let dirty =
        reply(serde_json::json!({"ok": {"text": "a\u{1b}[31m\nb\tc\u{202e}", "truncated": true}}));
    let Ok(WireReply::Ok(ok)) = WireReply::decode(&dirty, 100) else {
        panic!("expected an ok reply");
    };
    assert_eq!(ok.text, "a\u{FFFD}[31m\nb\tc\u{FFFD}");
    assert!(ok.truncated);
    // An error message is short and single-line.
    let message = format!("{}\n\u{1b}", "m".repeat(1000));
    let error = reply(serde_json::json!({"error": {"kind": "refused", "message": message}}));
    let Ok(WireReply::Error(error)) = WireReply::decode(&error, 100) else {
        panic!("expected an error reply");
    };
    assert!(error.message.len() <= 256);
    assert!(!error.message.contains('\n'));
    // Cleaning turns each one-byte control character into a three-byte
    // replacement, so the bounds hold for the cleaned strings.
    let controls =
        reply(serde_json::json!({"ok": {"text": "\u{1}".repeat(100), "truncated": false}}));
    assert!(WireReply::decode(&controls, 100).is_err());
    let controls =
        reply(serde_json::json!({"error": {"kind": "refused", "message": "\u{1}".repeat(256)}}));
    let Ok(WireReply::Error(error)) = WireReply::decode(&controls, 100) else {
        panic!("expected an error reply");
    };
    assert!(error.message.len() <= 256, "{}", error.message.len());
    assert!(
        error
            .message
            .chars()
            .all(|character| character == '\u{FFFD}')
    );
}

#[test]
fn every_reader_error_has_a_kind() {
    use crate::git_read::GitReadError;
    let errors = [
        GitReadError::NotRepository,
        GitReadError::Refused("r"),
        GitReadError::InvalidArgument("i"),
        GitReadError::UnknownRevision,
        GitReadError::Interrupted,
        GitReadError::Unreadable("u"),
    ];
    let kinds: Vec<GitWorkerErrorKind> = errors
        .into_iter()
        .map(|error| GitWorkerErrorKind::of(error).0)
        .collect();
    assert_eq!(
        kinds,
        [
            GitWorkerErrorKind::NotRepository,
            GitWorkerErrorKind::Refused,
            GitWorkerErrorKind::InvalidArgument,
            GitWorkerErrorKind::UnknownRevision,
            GitWorkerErrorKind::Interrupted,
            GitWorkerErrorKind::Unreadable,
        ]
    );
}

#[test]
fn a_missing_program_is_refused() {
    let temp = tempfile::tempdir().expect("temp");
    assert_eq!(
        checked_program(&temp.path().join("absent")),
        Err(GitWorkerError::NoProgram)
    );
    // A folder is not a program, and a relative path is not accepted.
    assert_eq!(checked_program(temp.path()), Err(GitWorkerError::NoProgram));
    assert_eq!(
        checked_program(Path::new("omgcode")),
        Err(GitWorkerError::NoProgram)
    );
    let file = temp.path().join("omgcode");
    fs::write(&file, b"x").expect("file");
    assert!(checked_program(&file).is_ok());
}

// ------------------------------------------------------------ worker state

/// A development root with one registered workspace, and a worker program in
/// a folder outside the root, as a release archive extracted elsewhere is.
struct OfferScene {
    _temp: tempfile::TempDir,
    store: crate::control::ControlStore,
    workspace: WorkspaceId,
    /// Granted read-write by the Windows tests only.
    #[cfg_attr(not(windows), allow(dead_code))]
    workspace_dir: PathBuf,
    tools: PathBuf,
    program: PathBuf,
}

impl OfferScene {
    fn new() -> Self {
        let temp = tempfile::tempdir().expect("temp");
        let root = temp.path().join("projects");
        let workspace_dir = root.join("app");
        let tools = temp.path().join("omgcode-release");
        for folder in [&root, &workspace_dir, &tools] {
            fs::create_dir_all(folder).expect("scene folder");
        }
        let program = tools.join(if cfg!(windows) {
            "omgcode.exe"
        } else {
            "omgcode"
        });
        fs::write(&program, b"x").expect("program");
        let mut store =
            crate::control::ControlStore::open(&temp.path().join("data")).expect("control store");
        store.set_development_root(&root, 0).expect("root");
        let workspace = store
            .register_workspace(&workspace_dir, 1)
            .expect("workspace")
            .id();
        Self {
            _temp: temp,
            store,
            workspace,
            workspace_dir,
            tools,
            program,
        }
    }

    fn state(&self, program: Option<&Path>) -> WorkerState {
        worker_state(&self.store, self.workspace, program)
    }

    /// The folder core checks: the program's canonical folder, the one
    /// `WorkerState::FolderNotGranted` names.
    fn program_folder(&self) -> PathBuf {
        checked_program(&self.program)
            .expect("program")
            .parent()
            .expect("program folder")
            .to_path_buf()
    }
}

#[test]
fn without_a_usable_program_the_state_says_so_and_nothing_is_offered() {
    let scene = OfferScene::new();
    let missing = scene.tools.join("absent");
    for program in [None, Some(Path::new("omgcode")), Some(missing.as_path())] {
        assert_eq!(scene.state(program), WorkerState::NoProgram, "{program:?}");
        assert!(!worker_offerable(&scene.store, scene.workspace, program));
    }
}

/// The shared check behind every folder grant outside a workspace. On Windows
/// both forms of a path, `\\?\C:\…` and `C:\…`, are compared alike.
#[test]
fn a_root_or_the_home_folder_is_too_broad_to_grant_in_either_form_but_a_release_folder_is_not() {
    let scene = OfferScene::new();
    let folder = scene.program_folder();
    assert!(!too_broad_to_grant(&folder));
    let root = folder
        .ancestors()
        .last()
        .expect("a filesystem or drive root");
    let canonical_root = fs::canonicalize(root).expect("root");
    for root in [root, canonical_root.as_path()] {
        assert!(too_broad_to_grant(root), "{root:?}");
    }
    let home_variable = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    if let Some(home) = std::env::var_os(home_variable)
        && let Ok(canonical) = fs::canonicalize(home)
        && let Ok(plain) = native_form(canonical.clone())
    {
        for home in [&canonical, &plain] {
            assert!(too_broad_to_grant(home), "{home:?}");
            if let Some(parent) = home.parent() {
                assert!(too_broad_to_grant(parent), "{parent:?}");
            }
            assert!(!too_broad_to_grant(&home.join("omgcode-release")));
        }
    }
}

/// The grant check fails only when the program's folder cannot be opened.
/// The program was found, so that is not reported as a missing program.
#[test]
fn a_program_folder_that_cannot_be_opened_is_not_a_missing_program() {
    assert_eq!(
        state_of_grants(Err(GitWorkerError::NoProgram)),
        WorkerState::FolderUnavailable
    );
    assert_eq!(state_of_grants(Ok(None)), WorkerState::Ready);
    assert_eq!(
        state_of_grants(Ok(Some(MissingGrant::Unsettled))),
        WorkerState::GrantsUnsettled
    );
}

/// A link at the worker's path is followed when the folder is captured, and
/// the captured folder is named by its target: the breadth check and the
/// confirmation see the folder that would be granted, not the link's name.
#[test]
fn a_captured_worker_folder_is_named_by_the_folder_a_link_leads_to() {
    let temp = tempfile::tempdir().expect("temp");
    let target = temp.path().join("release");
    fs::create_dir(&target).expect("target");
    let link = temp.path().join("linked-release");
    folder_link(&link, &target);

    let captured = WorkerFolder::capture(&link).expect("capture");
    let expected = native_form(fs::canonicalize(&target).expect("target")).expect("native");
    assert_eq!(captured.path(), expected);
    assert_ne!(captured.path(), link);
    assert_eq!(
        WorkerFolder::capture(&target).expect("capture target"),
        captured
    );
}

#[cfg(unix)]
fn folder_link(link: &Path, target: &Path) {
    std::os::unix::fs::symlink(target, link).expect("symlink");
}

/// A directory junction, which needs no privilege, unlike a symbolic link.
#[cfg(windows)]
fn folder_link(link: &Path, target: &Path) {
    use std::process::{Command, Stdio};
    let status = Command::new("cmd.exe")
        .args(["/d", "/c", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .expect("run mklink");
    assert!(status.success(), "create the junction");
}

#[test]
fn an_unregistered_workspace_is_unavailable() {
    let scene = OfferScene::new();
    assert_eq!(
        worker_state(&scene.store, WorkspaceId::fresh(), Some(&scene.program)),
        WorkerState::Unavailable
    );
}

/// Linux records no container grants; a program is all the worker needs.
#[cfg(not(windows))]
#[test]
fn off_windows_a_program_is_enough() {
    let scene = OfferScene::new();
    assert_eq!(scene.state(Some(&scene.program)), WorkerState::Ready);
    assert!(worker_offerable(
        &scene.store,
        scene.workspace,
        Some(&scene.program)
    ));
}

/// Real grants on temporary folders; the last revocation deletes the
/// container profile they made.
#[cfg(windows)]
#[test]
fn on_windows_the_state_names_the_program_folder_until_it_is_granted() {
    use crate::control::ContainerGrantAccess;

    let mut scene = OfferScene::new();
    let program = scene.program.clone();
    let folder = scene.program_folder();
    // Nothing is granted. The program folder is named first: it is the
    // grant the settings window can make.
    assert_eq!(
        scene.state(Some(&program)),
        WorkerState::FolderNotGranted {
            folder: folder.clone()
        }
    );
    assert!(!worker_offerable(
        &scene.store,
        scene.workspace,
        Some(&program)
    ));

    let revision = scene.store.revision();
    let tools = scene
        .store
        .grant_container_access(
            scene.workspace,
            &folder,
            ContainerGrantAccess::ReadExecute,
            revision,
        )
        .expect("program folder grant");
    assert_eq!(
        scene.state(Some(&program)),
        WorkerState::WorkspaceNotGranted
    );

    let revision = scene.store.revision();
    let own = scene
        .store
        .grant_container_access(
            scene.workspace,
            &scene.workspace_dir,
            ContainerGrantAccess::ReadWrite,
            revision,
        )
        .expect("workspace grant");
    assert_eq!(scene.state(Some(&program)), WorkerState::Ready);
    assert!(worker_offerable(
        &scene.store,
        scene.workspace,
        Some(&program)
    ));

    // Revoking the program folder's grant takes the tools away again.
    scene
        .store
        .revoke_container_grant(tools.id())
        .expect("revoke program folder");
    assert_eq!(
        scene.state(Some(&program)),
        WorkerState::FolderNotGranted { folder }
    );
    let last = scene
        .store
        .revoke_container_grant(own.id())
        .expect("revoke workspace");
    assert!(last.profile_deleted);
}

/// A grant left revoking, here on a folder moved away from its recorded path,
/// refuses every run of the workspace, so the state names it rather than a
/// missing grant, even though both grants the worker needs are active. Real
/// grants on temporary folders; the folder is put back and every grant
/// revoked at the end.
#[cfg(windows)]
#[test]
fn on_windows_a_grant_left_revoking_is_named_before_any_missing_grant() {
    use crate::control::ContainerGrantAccess;

    let mut scene = OfferScene::new();
    let program = scene.program.clone();
    let folder = scene.program_folder();
    let old = scene.tools.with_file_name("old-release");
    fs::create_dir(&old).expect("old release");
    let mut grant = |path: &Path, access| {
        let revision = scene.store.revision();
        scene
            .store
            .grant_container_access(scene.workspace, path, access, revision)
            .expect("grant")
    };
    let tools = grant(&folder, ContainerGrantAccess::ReadExecute);
    let own = grant(&scene.workspace_dir, ContainerGrantAccess::ReadWrite);
    let stale = grant(&old, ContainerGrantAccess::ReadExecute);
    assert_eq!(scene.state(Some(&program)), WorkerState::Ready);

    let moved = old.with_file_name("moved-release");
    fs::rename(&old, &moved).expect("move");
    assert!(scene.store.revoke_container_grant(stale.id()).is_err());
    assert_eq!(scene.state(Some(&program)), WorkerState::GrantsUnsettled);
    assert!(!worker_offerable(
        &scene.store,
        scene.workspace,
        Some(&program)
    ));

    fs::rename(&moved, &old).expect("restore");
    scene
        .store
        .revoke_container_grant(stale.id())
        .expect("retry the revocation");
    assert_eq!(scene.state(Some(&program)), WorkerState::Ready);
    scene
        .store
        .revoke_container_grant(tools.id())
        .expect("revoke program folder");
    let last = scene
        .store
        .revoke_container_grant(own.id())
        .expect("revoke workspace");
    assert!(last.profile_deleted);
}

/// A grant recorded on an earlier copy of the program folder, such as a
/// release archive extracted again to the same path, does not cover the new
/// folder: the state names the folder again.
#[cfg(windows)]
#[test]
fn on_windows_a_grant_on_a_replaced_program_folder_no_longer_counts() {
    use crate::control::ContainerGrantAccess;

    let mut scene = OfferScene::new();
    let program = scene.program.clone();
    let folder = scene.program_folder();
    let revision = scene.store.revision();
    let own = scene
        .store
        .grant_container_access(
            scene.workspace,
            &scene.workspace_dir,
            ContainerGrantAccess::ReadWrite,
            revision,
        )
        .expect("workspace grant");
    let revision = scene.store.revision();
    let old = scene
        .store
        .grant_container_access(
            scene.workspace,
            &folder,
            ContainerGrantAccess::ReadExecute,
            revision,
        )
        .expect("program folder grant");
    assert_eq!(scene.state(Some(&program)), WorkerState::Ready);

    // Move the granted folder aside and extract a new copy at the same path.
    let earlier = scene.tools.with_file_name("omgcode-release-earlier");
    fs::rename(&scene.tools, &earlier).expect("move the old copy aside");
    fs::create_dir(&scene.tools).expect("new copy");
    fs::write(&program, b"y").expect("new program");
    assert_eq!(
        scene.state(Some(&program)),
        WorkerState::FolderNotGranted {
            folder: folder.clone()
        }
    );

    // A grant on the new copy is accepted beside the stale one.
    let revision = scene.store.revision();
    let fresh = scene
        .store
        .grant_container_access(
            scene.workspace,
            &folder,
            ContainerGrantAccess::ReadExecute,
            revision,
        )
        .expect("grant the new copy");
    assert_eq!(scene.state(Some(&program)), WorkerState::Ready);

    // Clean up: put the old copy back to revoke its grant, then the rest.
    scene
        .store
        .revoke_container_grant(fresh.id())
        .expect("revoke the new copy");
    fs::remove_dir_all(&scene.tools).expect("remove the new copy");
    fs::rename(&earlier, &scene.tools).expect("restore the old copy");
    scene
        .store
        .revoke_container_grant(old.id())
        .expect("revoke the old copy");
    let last = scene
        .store
        .revoke_container_grant(own.id())
        .expect("revoke workspace");
    assert!(last.profile_deleted);
}

/// The grant is bound to the folder captured before the confirmation: a
/// folder put at the same path meanwhile is refused before anything is
/// recorded, and a folder captured again is granted (ADR-0139).
#[cfg(windows)]
#[test]
fn on_windows_a_worker_folder_grant_reaches_only_the_captured_folder() {
    use crate::control::ContainerGrantAccess;

    let mut scene = OfferScene::new();
    let program = scene.program.clone();
    let folder = scene.program_folder();
    let captured = WorkerFolder::capture(&folder).expect("capture");
    assert_eq!(captured.path(), folder);

    // Replaced at the same path while the confirmation was open.
    let earlier = scene.tools.with_file_name("omgcode-release-earlier");
    fs::rename(&scene.tools, &earlier).expect("move the captured folder aside");
    fs::create_dir(&scene.tools).expect("new folder");
    fs::write(&program, b"y").expect("new program");
    let revision = scene.store.revision();
    let refused = grant_worker_folder(&mut scene.store, scene.workspace, &captured, revision);
    assert!(
        matches!(
            refused,
            Err(ControlError::GrantRefused(reason)) if reason.contains("changed after")
        ),
        "{refused:?}"
    );
    assert_eq!(scene.store.revision(), revision);
    assert!(scene.store.container_grants().is_empty());

    // Captured again, the folder now at the path is granted.
    let current = WorkerFolder::capture(&folder).expect("capture again");
    let grant = grant_worker_folder(&mut scene.store, scene.workspace, &current, revision)
        .expect("grant the folder captured again");
    assert_eq!(grant.access(), ContainerGrantAccess::ReadExecute);
    assert_eq!(
        scene.state(Some(&program)),
        WorkerState::WorkspaceNotGranted
    );
    scene
        .store
        .revoke_container_grant(grant.id())
        .expect("revoke the grant");
}

#[test]
fn the_host_handles_every_kind_of_bad_reply_without_a_panic() {
    let max = 100;
    let cap = reply_cap(max).expect("cap");
    // Larger than the cap, even though it is valid JSON.
    let huge = format!(
        "{{\"ok\":{{\"text\":\"{}\",\"truncated\":false}}}}",
        "x".repeat(cap)
    );
    assert!(matches!(
        WireReply::decode(huge.as_bytes(), max),
        Err(GitWorkerError::Failed(_))
    ));
    // Not JSON, empty, and not UTF-8.
    for bytes in [&b"not json"[..], b"", b"\xff\xfe", b"{\"ok\":"] {
        assert!(matches!(
            WireReply::decode(bytes, max),
            Err(GitWorkerError::Failed(_))
        ));
    }
    // An unknown field at either level.
    for text in [
        r#"{"ok":{"text":"a","truncated":false,"extra":1}}"#,
        r#"{"ok":{"text":"a","truncated":false},"extra":1}"#,
        r#"{"error":{"kind":"refused","message":"m","extra":1}}"#,
    ] {
        assert!(WireReply::decode(text.as_bytes(), max).is_err(), "{text}");
    }
    // Control characters in an ok text are cleaned, not passed on.
    let dirty = r#"{"ok":{"text":"a\u001b[2Jb\u0000c\nd","truncated":false}}"#;
    let Ok(WireReply::Ok(ok)) = WireReply::decode(dirty.as_bytes(), max) else {
        panic!("expected a cleaned ok reply");
    };
    assert_eq!(ok.text, "a\u{FFFD}[2Jb\u{FFFD}c\nd");
}

mod writes;

/// The sandbox of a write run is bound to the workspace and each writable
/// folder, with the identity and creation time of each folder now (ADR-0135).
/// The expected entries come from the file system.
#[cfg(target_os = "linux")]
#[test]
fn a_write_runs_checked_folders_are_the_workspace_and_each_writable_folder() {
    let temp = tempfile::tempdir().expect("temp");
    let root = temp.path().join("dev");
    let git_dir = root.join("work").join(".git");
    fs::create_dir_all(&git_dir).expect("git folder");
    let mut control =
        crate::control::ControlStore::open(&temp.path().join("data")).expect("control store");
    control.set_development_root(&root, 0).expect("root");
    let id = control
        .register_workspace(&root.join("work"), 1)
        .expect("workspace")
        .id();
    let program = std::env::current_exe().expect("test executable");
    let scope = GitWorkerScope::capture(&control, id, &program).expect("scope");
    let opened = open_scope(&scope.file).expect("opened scope");
    let workspace = opened.workspace_path.clone();
    let writable = [workspace.join(".git")];

    let checked = checked_folders(&scope, &opened, &workspace, &writable).expect("checked");

    let expected: Vec<_> = [workspace.clone(), writable[0].clone()]
        .into_iter()
        .map(|path| {
            let folder = fs::File::open(&path).expect("folder");
            CheckedFolder {
                path,
                identity: omgcode_platform::directory_identity(&folder).expect("identity"),
                created: folder
                    .metadata()
                    .expect("metadata")
                    .created()
                    .expect("creation time"),
            }
        })
        .collect();
    assert_eq!(checked, expected);
}

/// A Git folder on another mount, behind a link, or not a folder is refused,
/// as the layout checks refuse it; any other failure to open it is a failure
/// to read it (ADR-0135).
#[cfg(target_os = "linux")]
#[test]
fn a_git_folder_that_cannot_be_bound_is_refused_only_for_a_layout_reason() {
    for errno in [libc::EXDEV, libc::ELOOP, libc::ENOTDIR] {
        assert_eq!(
            folder_identity_error(&std::io::Error::from_raw_os_error(errno)),
            GitWriteError::Refused,
            "{errno}"
        );
    }
    for errno in [libc::ENOENT, libc::EMFILE, libc::EIO] {
        assert_eq!(
            folder_identity_error(&std::io::Error::from_raw_os_error(errno)),
            GitWriteError::Unreadable,
            "{errno}"
        );
    }
}
