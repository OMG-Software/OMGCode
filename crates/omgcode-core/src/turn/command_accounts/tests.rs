use super::*;
use std::fs;

use crate::control::{CredentialManagerLogin, NewReviewHost};

struct Scene {
    store: ControlStore,
    workspace: WorkspaceId,
    _directory: tempfile::TempDir,
}

/// A workspace that selects a GitHub login and a GitLab login.
fn scene() -> Scene {
    let directory = tempfile::tempdir().expect("temporary directory");
    let root = directory.path().join("projects");
    fs::create_dir_all(root.join("app")).expect("workspace");
    let mut store = ControlStore::open(&directory.path().join("data")).expect("store");
    store.set_development_root(&root, 0).expect("root");
    let revision = store.revision();
    let workspace = store
        .register_workspace(&root.join("app"), revision)
        .expect("register")
        .id();
    for (name, kind) in [
        ("hub", ReviewHostKind::GitHub),
        ("lab", ReviewHostKind::GitLab),
    ] {
        let revision = store.revision();
        store
            .add_credential_manager_account(
                &NewReviewHost {
                    name,
                    kind,
                    base_url: None,
                    organization: None,
                },
                CredentialManagerLogin::new("someone").expect("login"),
                revision,
            )
            .expect("account");
        let revision = store.revision();
        let _selected = store
            .select_source_control_account(workspace, name, revision)
            .expect("select");
    }
    Scene {
        store,
        workspace,
        _directory: directory,
    }
}

fn arguments(list: &[&str]) -> Vec<String> {
    list.iter().map(|argument| (*argument).to_owned()).collect()
}

fn names(accounts: &CommandAccounts) -> Vec<&str> {
    accounts
        .accounts
        .iter()
        .map(|account| account.name.as_str())
        .collect()
}

#[test]
fn remote_git_commands_get_every_selected_account() {
    let scene = scene();
    for list in [
        &["push", "origin", "main"][..],
        &["fetch", "origin"],
        &["clone", "https://gitlab.com/group/project"],
    ] {
        let got = command_accounts(&scene.store, scene.workspace, "git", &arguments(list))
            .expect("accounts");
        assert_eq!(names(&got), ["hub", "lab"], "{list:?}");
        // Both are logins, whose tokens are read before the run.
        assert_eq!(got.logins.len(), 2);
    }
}

#[test]
fn local_git_commands_and_other_programs_get_none() {
    let scene = scene();
    for (program, list) in [
        ("git", &["status"][..]),
        ("git", &["-C", "sub", "status"]),
        ("git", &["commit", "-m", "push the change"]),
        ("cargo", &["build"]),
        ("tools/git", &["push"]),
    ] {
        let got = command_accounts(&scene.store, scene.workspace, program, &arguments(list))
            .expect("no refusal");
        assert!(got.accounts.is_empty(), "{program} {list:?}");
        assert!(got.logins.is_empty());
    }
}

#[test]
fn gh_gets_only_the_github_account() {
    let scene = scene();
    let got = command_accounts(
        &scene.store,
        scene.workspace,
        "gh",
        &arguments(&["pr", "list"]),
    )
    .expect("accounts");
    assert_eq!(names(&got), ["hub"]);
}

#[test]
fn refused_arguments_are_answered_before_approval() {
    let scene = scene();
    for (program, list, code) in [
        ("git", &["-C", "sub", "push"][..], "git_arguments_refused"),
        (
            "git",
            &["fetch", "--upload-pack=evil", "origin"],
            "git_arguments_refused",
        ),
        (
            "git",
            &["clone", "git@github.com:a/b"],
            "git_arguments_refused",
        ),
        ("gh", &["auth", "token"], "gh_arguments_refused"),
    ] {
        let refusal = command_accounts(&scene.store, scene.workspace, program, &arguments(list))
            .expect_err("refused");
        assert_eq!(refusal.code, code, "{program} {list:?}");
        assert!(refusal.message.contains("no approval was requested"));
    }
}

#[test]
fn a_workspace_without_accounts_runs_commands_as_before() {
    let mut scene = scene();
    for name in ["hub", "lab"] {
        let revision = scene.store.revision();
        scene
            .store
            .deselect_source_control_account(scene.workspace, name, revision)
            .expect("deselect");
    }
    for (program, list) in [
        ("git", &["-C", "sub", "push"][..]),
        ("gh", &["auth", "token"]),
        ("git", &["push", "origin"]),
    ] {
        let got = command_accounts(&scene.store, scene.workspace, program, &arguments(list))
            .expect("no refusal");
        assert!(got.accounts.is_empty(), "{program} {list:?}");
    }
}

#[test]
fn no_login_reads_nothing() {
    let fetched = fetch_logins(&[], &CancelToken::new()).expect("nothing to read");
    assert!(fetched.is_empty());
}
