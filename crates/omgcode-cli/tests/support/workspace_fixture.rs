//! Shared registered-workspace state for tests that drive checkpointed file commands.

use std::fs;
use std::path::PathBuf;

use omgcode_core::control::ControlStore;
use omgcode_core::policy::{Access, PermissionSet, WorkspaceId, WriteToolAccess};
use tempfile::TempDir;
use uuid::Uuid;

use super::spawn_gate::without_child_spawns;

/// Owns all files used by CLI subprocesses so each test starts from isolated state.
pub(crate) struct Fixture {
    pub(crate) _temporary: TempDir,
    pub(crate) data: PathBuf,
    pub(crate) workspace: PathBuf,
    pub(crate) workspace_id: WorkspaceId,
    pub(crate) session_id: Uuid,
}

impl Fixture {
    /// Creates settings, a read/write registered workspace, and `note.txt`.
    pub(crate) fn new(original: &[u8]) -> Self {
        let temporary = tempfile::tempdir().expect("private fixture root");
        let data = temporary.path().join("application-data");
        let development = temporary.path().join("development");
        let workspace = development.join("project");
        fs::create_dir_all(&workspace).expect("workspace directories");
        fs::write(workspace.join("note.txt"), original).expect("original workspace file");
        #[cfg(windows)]
        restrict_to_current_user(&data);

        let workspace_id = without_child_spawns(|| {
            let mut control = ControlStore::open(&data).expect("private control store");
            control
                .set_development_root(&development, control.revision())
                .expect("development root");
            let workspace_id = control
                .register_workspace(&workspace, control.revision())
                .expect("registered workspace")
                .id();
            control
                .set_permissions(
                    workspace_id,
                    PermissionSet {
                        read: Access::Allow,
                        write: Access::Prompt,
                        execute: Access::Deny,
                        task_network: Access::Deny,
                        model_tools: false,
                        host_services: Access::Deny,
                        web_fetch: Access::Deny,
                        git: Access::Deny,
                        write_tools: WriteToolAccess::default(),
                    },
                    control.revision(),
                )
                .expect("explicit file preferences");
            workspace_id
        });

        Self {
            _temporary: temporary,
            data,
            workspace,
            workspace_id,
            session_id: Uuid::new_v4(),
        }
    }

    /// The workspace's checkpoint folder (ADR-0070).
    pub(crate) fn store_dir(&self) -> PathBuf {
        self.workspace.join(".OMGCode")
    }
}

/// Gives `data` the private ACL the Windows store requires of its root.
///
/// Temporary directories inherit grants that the store correctly refuses.
#[cfg(windows)]
pub(crate) fn restrict_to_current_user(data: &std::path::Path) {
    fs::create_dir(data).expect("application data");
    restrict_existing_to_current_user(data);
}

/// Like [`restrict_to_current_user`], for a directory that already exists.
/// Its children inherit the new grant in place of the old ones.
#[cfg(windows)]
pub(crate) fn restrict_existing_to_current_user(data: &std::path::Path) {
    use std::process::Command;

    use super::{CLI_DEADLINE, run_with_deadline};

    let run = |command: Command| {
        let result = run_with_deadline(command, CLI_DEADLINE).expect("run ACL fixture command");
        assert!(!result.timed_out, "ACL fixture command timed out");
        assert!(result.output.status.success(), "ACL fixture command failed");
        String::from_utf8(result.output.stdout).expect("UTF-8 output")
    };
    let mut whoami = Command::new("whoami");
    whoami.args(["/user", "/fo", "csv", "/nh"]);
    let identity = run(whoami);
    let sid = identity
        .trim()
        .rsplit(',')
        .next()
        .expect("SID column")
        .trim_matches('"')
        .to_owned();
    let mut icacls = Command::new("icacls");
    icacls
        .arg(data)
        .args(["/inheritance:r", "/grant:r", &format!("*{sid}:(OI)(CI)F")]);
    run(icacls);
}
