//! Review hosts through the real CLI and the real native credential store. On
//! Linux these need an unlocked Secret Service default collection and fail
//! without one. No test contacts a host: recording a host sends nothing.
#![cfg(any(target_os = "linux", windows))]

mod support;

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};

use omgcode_core::control::{ControlStore, CredentialError, CredentialId, CredentialStore};
use serde_json::Value;
use support::{
    CLI_DEADLINE, assert_control_error, assert_error_code, assert_success, cli_command,
    json_output, run_cli, run_with_deadline,
};
use tempfile::TempDir;

const SENTINEL: &str = "rh-omgcode-cli-sentinel-6a41d2";
const ROTATED: &str = "rh-omgcode-rotated-sentinel-b09e17";
const OTHER: &str = "rh-omgcode-other-sentinel-27c8f0";

struct Scene {
    temporary: TempDir,
    data: PathBuf,
}

/// A private data root that holds no settings yet.
fn scene() -> Scene {
    let temporary = TempDir::new().expect("temporary directory");
    let data = temporary.path().join("application-data");
    #[cfg(windows)]
    support::workspace_fixture::restrict_to_current_user(&data);
    Scene { temporary, data }
}

/// A test deletes the native items its own journal ever named, also after a
/// failed assertion, and nothing else: another test or a real profile may hold
/// items in the same native store. The history includes an item that a
/// rotation or a removal ended and could not delete, which no current binding
/// names, so `assert_absent` failing cannot leave it behind.
impl Drop for Scene {
    fn drop(&mut self) {
        let Ok(credentials) = CredentialStore::open(&self.data) else {
            return;
        };
        for id in journal_credential_ids(&self.data) {
            // The CLI may already have deleted it.
            let _ = credentials.delete(&id);
        }
    }
}

/// Every credential identifier the settings journal of `data` ever named, in
/// order and without repeats. Nothing is returned when the journal cannot be
/// opened, so a drop never panics.
fn journal_credential_ids(data: &Path) -> Vec<CredentialId> {
    let mut found = Vec::new();
    let Ok(Some(store)) = ControlStore::open_existing(data) else {
        return found;
    };
    let Ok(entries) = store.audit(100) else {
        return found;
    };
    for entry in entries {
        if let Ok(value) = serde_json::to_value(&entry) {
            collect_credential_ids(&value, &mut found);
        }
    }
    found
}

fn collect_credential_ids(value: &Value, found: &mut Vec<CredentialId>) {
    match value {
        Value::Object(map) => {
            for (key, inner) in map {
                let id = (key == "credential_id")
                    .then(|| inner.as_str())
                    .flatten()
                    .and_then(|text| CredentialId::parse(text).ok());
                match id {
                    Some(id) if !found.contains(&id) => found.push(id),
                    Some(_) => {}
                    None => collect_credential_ids(inner, found),
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_credential_ids(item, found);
            }
        }
        _ => {}
    }
}

/// Run the CLI with `input` as its standard input, from a file outside the
/// data root so the data-root scan sees only what the CLI wrote.
fn run_with_stdin(scene: &Scene, args: &[&str], input: &str) -> Output {
    let path = scene.temporary.path().join("stdin-input");
    fs::write(&path, input).expect("stdin fixture");
    let mut command = cli_command(&scene.data, args);
    command.stdin(Stdio::from(File::open(&path).expect("open stdin fixture")));
    let result = run_with_deadline(command, CLI_DEADLINE).expect("run CLI");
    assert!(!result.timed_out, "CLI timed out");
    fs::remove_file(&path).expect("remove stdin fixture");
    result.output
}

fn revision(data: &Path) -> u64 {
    let output = run_cli(data, &["review-host", "list"]);
    assert_success(&output);
    json_output(&output)["revision"].as_u64().expect("revision")
}

fn add(scene: &Scene, name: &str, extra: &[&str], token: &str) -> Output {
    let revision = revision(&scene.data).to_string();
    let mut args = vec!["review-host", "add", name];
    args.extend_from_slice(extra);
    args.extend_from_slice(&["--revision", &revision]);
    run_with_stdin(scene, &args, &format!("{token}\n"))
}

fn native(data: &Path) -> CredentialStore {
    CredentialStore::open(data).expect("native credential store")
}

fn credential_id(host: &Value) -> CredentialId {
    CredentialId::parse(
        host["binding"]["credential_id"]
            .as_str()
            .expect("credential id"),
    )
    .expect("valid credential id")
}

fn assert_absent(data: &Path, id: &CredentialId) {
    assert!(
        matches!(native(data).load(id), Err(CredentialError::NotFound)),
        "credential {id} must be deleted"
    );
}

fn assert_no_secret(output: &Output) {
    for secret in [SENTINEL, ROTATED, OTHER] {
        for (name, stream) in [("stdout", &output.stdout), ("stderr", &output.stderr)] {
            assert!(
                !String::from_utf8_lossy(stream).contains(secret),
                "{name} contains a secret"
            );
        }
    }
}

/// Scan every file under the data root, including journals and credential
/// files, for the plaintext tokens.
fn assert_no_secret_in_files(root: &Path) {
    let mut pending = vec![root.to_path_buf()];
    let mut files = 0;
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(&directory).expect("read data directory") {
            let entry = entry.expect("directory entry");
            let kind = entry.file_type().expect("file type");
            if kind.is_dir() {
                pending.push(entry.path());
            } else if kind.is_file() {
                files += 1;
                let bytes = fs::read(entry.path()).expect("read data file");
                for secret in [SENTINEL, ROTATED, OTHER] {
                    assert!(
                        !bytes
                            .windows(secret.len())
                            .any(|window| window == secret.as_bytes()),
                        "{} contains a secret",
                        entry.path().display()
                    );
                }
            }
        }
    }
    assert!(files > 0, "the scan found no files");
}

fn listed(data: &Path) -> Vec<Value> {
    let output = run_cli(data, &["review-host", "list"]);
    assert_success(&output);
    assert_no_secret(&output);
    json_output(&output)["review_hosts"]
        .as_array()
        .expect("review hosts")
        .clone()
}

/// Add, list, re-key, and remove with no output or file ever holding a token.
#[test]
fn a_host_is_added_listed_rekeyed_and_removed_without_disclosure() {
    let scene = scene();
    let data = &scene.data;

    // The token is read from piped input, one line ending removed.
    let output = add(&scene, "acme-github", &["--kind", "github"], SENTINEL);
    assert_success(&output);
    assert_no_secret(&output);
    let first = json_output(&output);
    let host = &first["review_host"];
    assert_eq!(host["name"], "acme-github");
    assert_eq!(host["kind"], "github");
    assert_eq!(host["rest_origin"], "https://api.github.com");
    assert_eq!(host["id"], first["host_id"]);
    assert_eq!(host["binding"]["backend"], native(data).backend().as_str());
    assert!(host.get("base_url").is_none() && host.get("organization").is_none());
    let first_id = credential_id(host);
    assert_eq!(
        native(data).load(&first_id).expect("stored").expose(),
        SENTINEL.as_bytes()
    );

    // A self-hosted kind records its base URL, and Azure DevOps Services its
    // organization.
    let output = add(
        &scene,
        "corp-ghe",
        &[
            "--kind",
            "github_enterprise",
            "--base-url",
            "https://ghe.example.com:8443/git",
        ],
        OTHER,
    );
    assert_success(&output);
    assert_no_secret(&output);
    let enterprise = json_output(&output)["review_host"].clone();
    assert_eq!(enterprise["base_url"], "https://ghe.example.com:8443/git");
    assert_eq!(enterprise["rest_origin"], "https://ghe.example.com:8443");
    let output = add(
        &scene,
        "azure",
        &["--kind", "azure_devops", "--organization", "contoso"],
        OTHER,
    );
    assert_success(&output);
    assert_eq!(
        json_output(&output)["review_host"]["organization"],
        "contoso"
    );

    // The list shows endpoints, identifiers, and backends, never a token.
    let hosts = listed(data);
    assert_eq!(hosts.len(), 3);
    assert_eq!(hosts[0]["name"], "acme-github");
    assert_eq!(hosts[0]["binding"]["credential_id"], first_id.as_str());

    // A new token binds a new item and deletes the old one.
    let current = revision(data).to_string();
    let output = run_with_stdin(
        &scene,
        &[
            "review-host",
            "set-token",
            "acme-github",
            "--revision",
            &current,
        ],
        &format!("{ROTATED}\r\n"),
    );
    assert_success(&output);
    assert_no_secret(&output);
    let rotated = json_output(&output);
    let second_id = credential_id(&rotated["review_host"]);
    assert_ne!(second_id, first_id);
    assert_eq!(rotated["replaced_credential_id"], first_id.as_str());
    assert_absent(data, &first_id);
    assert_eq!(
        native(data).load(&second_id).expect("rotated").expose(),
        ROTATED.as_bytes()
    );

    // A removal records the host, then deletes its token.
    let current = revision(data).to_string();
    let output = run_cli(
        data,
        &[
            "review-host",
            "remove",
            "acme-github",
            "--revision",
            &current,
        ],
    );
    assert_success(&output);
    assert_no_secret(&output);
    let removed = &json_output(&output)["removed_review_host"];
    assert_eq!(removed["name"], "acme-github");
    assert_eq!(removed["credential_id"], second_id.as_str());
    assert_eq!(removed["closed_reviews"], serde_json::json!([]));
    assert_absent(data, &second_id);
    let hosts = listed(data);
    assert_eq!(
        hosts
            .iter()
            .map(|host| host["name"].as_str().expect("name"))
            .collect::<Vec<_>>(),
        ["corp-ghe", "azure"]
    );
    // The name is free again, and the new host is a different one.
    let output = add(&scene, "acme-github", &["--kind", "github"], SENTINEL);
    assert_success(&output);
    assert_ne!(json_output(&output)["host_id"], first["host_id"]);
    assert_no_secret_in_files(data);
}

/// Every refusal is a controlled error that records and stores nothing.
#[test]
fn refusals_are_controlled_and_record_nothing() {
    let scene = scene();
    let data = &scene.data;
    assert_success(&add(&scene, "acme-github", &["--kind", "github"], SENTINEL));
    let before = revision(data);
    let stale = (before - 1).to_string();
    let current = before.to_string();

    // An unknown kind is refused before standard input is read.
    let output = run_with_stdin(
        &scene,
        &[
            "review-host",
            "add",
            "x",
            "--kind",
            "gitea",
            "--revision",
            &current,
        ],
        &format!("{SENTINEL}\n"),
    );
    assert_error_code(&output, "configuration");
    assert_no_secret(&output);

    // Names, endpoints, and duplicates are control refusals.
    for args in [
        vec!["review-host", "add", "Bad Name", "--kind", "github"],
        vec!["review-host", "add", "acme-github", "--kind", "github"],
        vec!["review-host", "add", "again", "--kind", "github"],
        vec![
            "review-host",
            "add",
            "fixed-url",
            "--kind",
            "github",
            "--base-url",
            "https://ghe.example.com",
        ],
        vec![
            "review-host",
            "add",
            "no-url",
            "--kind",
            "github_enterprise",
        ],
        vec![
            "review-host",
            "add",
            "plain-http",
            "--kind",
            "github_enterprise",
            "--base-url",
            "http://ghe.example.com",
        ],
        vec![
            "review-host",
            "add",
            "loopback",
            "--kind",
            "gitlab_self_managed",
            "--base-url",
            "https://localhost",
        ],
        vec![
            "review-host",
            "add",
            "literal",
            "--kind",
            "bitbucket_data_center",
            "--base-url",
            "https://10.1.2.3",
        ],
        vec!["review-host", "add", "no-org", "--kind", "azure_devops"],
    ] {
        let mut args = args;
        args.extend_from_slice(&["--revision", &current]);
        let output = run_with_stdin(&scene, &args, &format!("{OTHER}\n"));
        assert_control_error(&output);
        assert_no_secret(&output);
    }
    // A stale revision, an invalid token, and an unknown host.
    let output = run_with_stdin(
        &scene,
        &[
            "review-host",
            "add",
            "stale",
            "--kind",
            "gitlab",
            "--revision",
            &stale,
        ],
        &format!("{OTHER}\n"),
    );
    assert_control_error(&output);
    let output = run_with_stdin(
        &scene,
        &[
            "review-host",
            "add",
            "spaced",
            "--kind",
            "gitlab",
            "--revision",
            &current,
        ],
        "two words\n",
    );
    assert_control_error(&output);
    assert_control_error(&run_cli(
        data,
        &["review-host", "remove", "missing", "--revision", &current],
    ));
    let output = run_with_stdin(
        &scene,
        &[
            "review-host",
            "set-token",
            "missing",
            "--revision",
            &current,
        ],
        &format!("{OTHER}\n"),
    );
    assert_control_error(&output);
    assert_control_error(&run_cli(
        data,
        &["review-host", "remove", "acme-github", "--revision", &stale],
    ));

    // Nothing changed: one host, the same revision, its token still stored.
    let hosts = listed(data);
    assert_eq!(hosts.len(), 1);
    assert_eq!(revision(data), before);
    let id = credential_id(&hosts[0]);
    assert_eq!(
        native(data).load(&id).expect("kept").expose(),
        SENTINEL.as_bytes()
    );
    assert_no_secret_in_files(data);
}

/// An empty data root lists no hosts and creates no settings.
#[test]
fn listing_an_empty_data_root_shows_no_hosts() {
    let temporary = TempDir::new().expect("temporary directory");
    let output = run_cli(&temporary.path().join("unused"), &["review-host", "list"]);
    assert_success(&output);
    let shown = json_output(&output);
    assert_eq!(shown["review_hosts"], serde_json::json!([]));
    assert_eq!(shown["revision"], 0);
}

/// Capabilities say hosts can be recorded with the native store, and that no
/// review fetch exists.
#[test]
fn capabilities_report_review_hosts_without_a_fetch() {
    let temporary = TempDir::new().expect("temporary directory");
    let output = run_cli(&temporary.path().join("unused"), &["capabilities"]);
    assert_success(&output);
    let capabilities = json_output(&output);
    assert_eq!(
        capabilities["review_hosts"],
        cfg!(any(windows, target_os = "linux"))
    );
    assert_eq!(capabilities["review_fetch"], false);
}
