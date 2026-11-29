//! The trusted `workspace folder-*` commands (ADR-0118): a workspace is
//! granted folders outside it, each with its own read, write, and execute
//! operations.

mod support;

use std::fs;
use std::path::PathBuf;

use serde_json::Value;
use tempfile::TempDir;
use uuid::Uuid;

use omgcode_core::control::ControlStore;
use support::spawn_gate::without_child_spawns;
use support::{
    assert_control_error, assert_error_code, assert_success, json_output, path_arg, run_cli,
};

struct Scene {
    data_root: PathBuf,
    workspace_id: String,
    workspace: PathBuf,
    outside: PathBuf,
    _temporary: TempDir,
}

/// A registered workspace, recorded through the core so the test does not
/// create a Windows container profile, and a folder beside it.
fn scene() -> Scene {
    let temporary = TempDir::new().expect("private temporary directory");
    let data_root = temporary.path().join("application-data");
    let development_root = temporary.path().join("development");
    let workspace = development_root.join("app");
    let outside = temporary.path().join("elsewhere").join("Reference Docs");
    fs::create_dir_all(&workspace).expect("workspace");
    fs::create_dir_all(&outside).expect("outside folder");
    // The store is opened and closed while no test thread can start a child,
    // which would otherwise share its lock on Unix and make the next open
    // report `Busy`.
    let workspace_id = without_child_spawns(|| {
        let mut store = ControlStore::open(&data_root).expect("store");
        store
            .set_development_root(&development_root, 0)
            .expect("root");
        let revision = store.revision();
        store
            .register_workspace(&workspace, revision)
            .expect("workspace")
            .id()
            .to_string()
    });
    Scene {
        data_root,
        workspace_id,
        workspace,
        outside,
        _temporary: temporary,
    }
}

impl Scene {
    fn revision(&self) -> String {
        let output = run_cli(&self.data_root, &["workspace", "status"]);
        assert_success(&output);
        json_output(&output)["revision"].to_string()
    }

    fn folders(&self) -> Vec<Value> {
        let output = run_cli(
            &self.data_root,
            &["workspace", "folder-list", &self.workspace_id],
        );
        assert_success(&output);
        json_output(&output)["granted_folders"]
            .as_array()
            .expect("granted folders")
            .clone()
    }
}

#[test]
fn a_folder_is_granted_changed_listed_and_removed() {
    // Given a workspace and a folder outside it.
    let scene = scene();
    let revision = scene.revision();

    // When the folder is granted read and write under an explicit name.
    let added = run_cli(
        &scene.data_root,
        &[
            "workspace",
            "folder-add",
            &scene.workspace_id,
            path_arg(&scene.outside),
            "--name",
            "docs",
            "--read",
            "--write",
            "--revision",
            &revision,
        ],
    );

    // Then the grant is recorded with exactly those operations.
    assert_success(&added);
    let added = json_output(&added);
    let grant = &added["granted_folder"];
    assert_eq!(grant["name"], "docs");
    assert_eq!(grant["workspace_id"], scene.workspace_id.as_str());
    assert_eq!(grant["access"]["read"], true);
    assert_eq!(grant["access"]["write"], true);
    assert_eq!(grant["access"]["execute"], false);
    assert_eq!(
        added["snapshot"]["granted_folders"]
            .as_array()
            .expect("snapshot lists the folder")
            .len(),
        1
    );
    let grant_id = grant["id"].as_str().expect("grant id").to_owned();
    assert_eq!(scene.folders().len(), 1);

    // When its operations are replaced with execute alone.
    let revision = scene.revision();
    let set = run_cli(
        &scene.data_root,
        &[
            "workspace",
            "folder-set",
            &grant_id,
            "--execute",
            "--revision",
            &revision,
        ],
    );

    // Then exactly that set remains, and the name and folder are unchanged.
    assert_success(&set);
    let set = json_output(&set);
    assert_eq!(set["granted_folder"]["access"]["read"], false);
    assert_eq!(set["granted_folder"]["access"]["write"], false);
    assert_eq!(set["granted_folder"]["access"]["execute"], true);
    assert_eq!(set["granted_folder"]["name"], "docs");

    // When the grant is removed, the folder stays and the list is empty.
    let revision = scene.revision();
    let removed = run_cli(
        &scene.data_root,
        &[
            "workspace",
            "folder-remove",
            &grant_id,
            "--revision",
            &revision,
        ],
    );
    assert_success(&removed);
    assert_eq!(
        json_output(&removed)["removed_folder"]["id"],
        grant_id.as_str()
    );
    assert!(scene.folders().is_empty());
    assert!(scene.outside.is_dir(), "removing a grant keeps the folder");
}

#[test]
fn the_name_comes_from_the_folder_when_none_is_given() {
    let scene = scene();
    let revision = scene.revision();

    let added = run_cli(
        &scene.data_root,
        &[
            "workspace",
            "folder-add",
            &scene.workspace_id,
            path_arg(&scene.outside),
            "--read",
            "--revision",
            &revision,
        ],
    );

    assert_success(&added);
    assert_eq!(
        json_output(&added)["granted_folder"]["name"],
        "Reference-Docs"
    );
}

#[test]
fn a_grant_that_names_no_operation_is_refused_before_anything_is_recorded() {
    let scene = scene();
    let revision = scene.revision();

    let output = run_cli(
        &scene.data_root,
        &[
            "workspace",
            "folder-add",
            &scene.workspace_id,
            path_arg(&scene.outside),
            "--revision",
            &revision,
        ],
    );

    assert_error_code(&output, "configuration");
    assert_eq!(scene.revision(), revision);
    assert!(scene.folders().is_empty());
}

#[test]
fn unsafe_stale_and_unknown_requests_are_refused_and_change_nothing() {
    let scene = scene();
    let revision = scene.revision();
    let add = |workspace: &str, path: &str, revision: &str| {
        run_cli(
            &scene.data_root,
            &[
                "workspace",
                "folder-add",
                workspace,
                path,
                "--read",
                "--revision",
                revision,
            ],
        )
    };

    // The workspace itself, a missing folder, a stale revision, and an
    // unknown workspace are each a control error.
    assert_control_error(&add(
        &scene.workspace_id,
        path_arg(&scene.workspace),
        &revision,
    ));
    let missing = scene.outside.join("missing");
    assert_control_error(&add(&scene.workspace_id, path_arg(&missing), &revision));
    assert_control_error(&add(&scene.workspace_id, path_arg(&scene.outside), "999"));
    assert_control_error(&add(
        &Uuid::new_v4().to_string(),
        path_arg(&scene.outside),
        &revision,
    ));

    assert_eq!(scene.revision(), revision);
    assert!(scene.folders().is_empty());

    // An unknown grant cannot be changed or removed.
    let unknown = Uuid::new_v4().to_string();
    assert_control_error(&run_cli(
        &scene.data_root,
        &[
            "workspace",
            "folder-remove",
            &unknown,
            "--revision",
            &revision,
        ],
    ));
    assert_control_error(&run_cli(
        &scene.data_root,
        &[
            "workspace",
            "folder-set",
            &unknown,
            "--read",
            "--revision",
            &revision,
        ],
    ));
}
