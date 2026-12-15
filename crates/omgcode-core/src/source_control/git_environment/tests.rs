use super::*;
#[cfg(unix)]
use std::fs;
use std::path::PathBuf;

fn value<'a>(variables: &'a [(OsString, OsString)], name: &str) -> Option<&'a str> {
    variables
        .iter()
        .find(|(key, _)| key == name)
        .and_then(|(_, value)| value.to_str())
}

/// The command-scope entries, as `(key, value)`.
fn entries(variables: &[(OsString, OsString)]) -> Vec<(String, String)> {
    let count: usize = value(variables, "GIT_CONFIG_COUNT")
        .expect("count")
        .parse()
        .expect("number");
    (0..count)
        .map(|index| {
            (
                value(variables, &format!("GIT_CONFIG_KEY_{index}"))
                    .expect("key")
                    .to_owned(),
                value(variables, &format!("GIT_CONFIG_VALUE_{index}"))
                    .expect("value")
                    .to_owned(),
            )
        })
        .collect()
}

#[test]
fn each_account_gets_a_header_for_each_of_its_roots_only() {
    let program = PathBuf::from("C:/Program Files/Git/cmd/git.exe");
    let workspace = PathBuf::from("C:/work/project");
    let github = ["https://github.com".to_owned()];
    let azure = [
        "https://dev.azure.com/org".to_owned(),
        "https://org.visualstudio.com".to_owned(),
    ];
    let environment = credentialed_git(
        &program,
        &workspace,
        &[
            GitAccount {
                web_roots: &github,
                username: "x-access-token",
                token: b"ghp_secret",
            },
            GitAccount {
                web_roots: &azure,
                username: "",
                token: b"pat",
            },
        ],
    );
    let entries = entries(&environment.variables);
    let headers: Vec<&(String, String)> = entries
        .iter()
        .filter(|(key, _)| key.ends_with(".extraHeader"))
        .collect();
    assert_eq!(headers.len(), 3);
    let github_header = format!(
        "Authorization: Basic {}",
        base64::engine::general_purpose::STANDARD.encode("x-access-token:ghp_secret")
    );
    assert!(headers.contains(&&(
        "http.https://github.com/.extraHeader".to_owned(),
        github_header
    )));
    let azure_header = format!(
        "Authorization: Basic {}",
        base64::engine::general_purpose::STANDARD.encode(":pat")
    );
    assert!(headers.contains(&&(
        "http.https://dev.azure.com/org/.extraHeader".to_owned(),
        azure_header.clone()
    )));
    assert!(headers.contains(&&(
        "http.https://org.visualstudio.com/.extraHeader".to_owned(),
        azure_header
    )));
    // Each secret text in the environment is listed for redaction.
    for (_, header) in headers {
        let encoded = header.trim_start_matches("Authorization: Basic ");
        assert!(
            environment
                .secrets
                .iter()
                .any(|secret| secret.as_slice() == encoded.as_bytes())
        );
    }
    assert!(
        environment
            .secrets
            .iter()
            .any(|secret| secret.as_slice() == b"ghp_secret")
    );
}

#[test]
fn helpers_hooks_and_other_transports_are_switched_off() {
    let program = PathBuf::from("/usr/bin/git");
    let workspace = PathBuf::from("/home/someone/project");
    let environment = credentialed_git(&program, &workspace, &[]);
    let entries = entries(&environment.variables);
    let get = |key: &str| {
        entries
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.as_str())
    };
    assert_eq!(get("credential.helper"), Some(""));
    assert_eq!(get("protocol.allow"), Some("never"));
    assert_eq!(get("protocol.https.allow"), Some("always"));
    assert_eq!(get("core.fsmonitor"), Some("false"));
    let hooks = get("core.hooksPath").expect("hooks");
    assert!(Path::new(hooks).starts_with(&program), "{hooks}");
    let global = value(&environment.variables, "GIT_CONFIG_GLOBAL").expect("global");
    assert!(Path::new(global).starts_with(&program), "{global}");
    assert_eq!(
        value(&environment.variables, "GIT_CEILING_DIRECTORIES"),
        Some("/home/someone")
    );
    assert_eq!(
        value(&environment.variables, "GIT_TERMINAL_PROMPT"),
        Some("0")
    );
    assert!(environment.secrets.is_empty());
}

#[test]
fn a_gh_run_gets_the_hardening_without_headers() {
    let gh = PathBuf::from("/usr/bin/gh");
    let variables = hardened_for_gh(&gh, Path::new("/home/someone/project"));
    let entries = entries(&variables);
    assert!(entries.iter().all(|(key, _)| !key.ends_with("extraHeader")));
    assert!(
        entries
            .iter()
            .any(|(key, value)| key == "credential.helper" && value.is_empty())
    );
}

#[test]
fn redirecting_variables_are_replaced() {
    for name in [
        "GIT_DIR",
        "git_config_parameters",
        "GIT_SSH_COMMAND",
        "GCM_TRACE",
        "https_proxy",
        "ALL_PROXY",
        "CURL_CA_BUNDLE",
        "SSL_CERT_FILE",
        "LD_PRELOAD",
        "XDG_CONFIG_HOME",
        "EDITOR",
        "SSH_ASKPASS",
    ] {
        assert!(replaced_variable(name), "{name}");
    }
    for name in ["PATH", "LANG", "RUSTUP_HOME", "TZ"] {
        assert!(!replaced_variable(name), "{name}");
    }
}

/// Command-scope keys win over the repository's, so a planted
/// `protocol.<name>.allow` or an implicit bare repository cannot take effect
/// even in a repository the runner did not reach.
#[test]
fn bare_discovery_and_other_transports_are_pinned_off() {
    let program = PathBuf::from("/usr/bin/git");
    let environment = credentialed_git(&program, Path::new("/home/someone/project"), &[]);
    let entries = entries(&environment.variables);
    let get = |key: &str| {
        entries
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.as_str())
    };
    assert_eq!(get("safe.bareRepository"), Some("explicit"));
    for transport in ["ext", "fd", "file", "git", "ssh", "http"] {
        assert_eq!(
            get(&format!("protocol.{transport}.allow")),
            Some("never"),
            "{transport}"
        );
    }
    assert_eq!(get("protocol.https.allow"), Some("always"));
}

/// The real `git`, as an optional oracle, with only the variables a
/// credentialed run sets and what `git` needs to start.
#[cfg(unix)]
fn hardened_git(environment: &GitEnvironment, directory: &Path) -> std::process::Command {
    let mut command = std::process::Command::new("git");
    command.env_clear().current_dir(directory);
    if let Some(path) = std::env::var_os("PATH") {
        command.env("PATH", path);
    }
    command
        .env("HOME", directory)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .envs(
            environment
                .variables
                .iter()
                .map(|(key, value)| (key, value)),
        );
    command
}

/// The real `git` under the hardening before ADR-0158: `protocol.allow=never`
/// and `protocol.https.allow=always` only.
#[cfg(unix)]
fn unhardened_git(home: &Path, directory: &Path) -> std::process::Command {
    let mut command = std::process::Command::new("git");
    command.env_clear().current_dir(directory);
    if let Some(path) = std::env::var_os("PATH") {
        command.env("PATH", path);
    }
    command
        .env("HOME", home)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_COUNT", "2")
        .env("GIT_CONFIG_KEY_0", "protocol.allow")
        .env("GIT_CONFIG_VALUE_0", "never")
        .env("GIT_CONFIG_KEY_1", "protocol.https.allow")
        .env("GIT_CONFIG_VALUE_1", "always");
    command
}

/// With only the run's hardening in force, the real `git` neither uses a
/// bare repository it finds by searching nor starts an `ext::` remote a
/// repository allows, so a planted remote cannot run a command beside the
/// token. The configuration check refuses both layouts first; this shows the
/// hardening holds without it.
#[cfg(unix)]
#[test]
fn the_real_git_runs_no_planted_ext_remote() {
    let available = std::process::Command::new("git")
        .arg("--version")
        .output()
        .is_ok_and(|output| output.status.success());
    if !available {
        eprintln!("SKIPPED: git is not installed");
        return;
    }
    let root = tempfile::tempdir().expect("root");
    let workspace = root.path().join("workspace");
    let marker = root.path().join("ext-ran");
    let program = PathBuf::from("/usr/bin/git");
    let environment = credentialed_git(&program, &workspace, &[]);
    // `ext::` splits its command at spaces, which would make the check vacuous.
    assert!(
        !marker.display().to_string().contains(' '),
        "{}",
        marker.display()
    );
    let remote = format!("ext::touch {}", marker.display());
    let setup = |directory: &Path, args: &[&str]| {
        let output = std::process::Command::new("git")
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", root.path())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .arg("-C")
            .arg(directory)
            .args(args)
            .output()
            .expect("git setup");
        assert!(output.status.success(), "git {args:?}: {output:?}");
    };

    // A bare repository at the working folder.
    let bare = workspace.join("planted");
    fs::create_dir_all(&bare).expect("bare folder");
    setup(&bare, &["init", "--quiet", "--bare"]);
    setup(&bare, &["config", "protocol.ext.allow", "always"]);
    setup(&bare, &["config", "remote.origin.url", &remote]);
    // The control: under the earlier hardening alone, the remote runs.
    let _status = unhardened_git(root.path(), &bare)
        .args(["fetch", "origin"])
        .output()
        .expect("control fetch in bare");
    assert!(marker.exists(), "the control did not run the ext remote");
    fs::remove_file(&marker).expect("remove marker");
    let output = hardened_git(&environment, &bare)
        .args(["fetch", "origin"])
        .output()
        .expect("fetch in bare");
    assert!(!output.status.success(), "{output:?}");
    assert!(
        !marker.exists(),
        "the ext remote ran from a bare repository"
    );

    // An ordinary repository whose own configuration allows `ext`.
    let ordinary = workspace.join("ordinary");
    fs::create_dir_all(&ordinary).expect("ordinary folder");
    setup(&ordinary, &["init", "--quiet"]);
    setup(&ordinary, &["config", "protocol.ext.allow", "always"]);
    setup(&ordinary, &["config", "remote.origin.url", &remote]);
    let _status = unhardened_git(root.path(), &ordinary)
        .args(["fetch", "origin"])
        .output()
        .expect("control fetch in ordinary");
    assert!(marker.exists(), "the control did not run the ext remote");
    fs::remove_file(&marker).expect("remove marker");
    let output = hardened_git(&environment, &ordinary)
        .args(["fetch", "origin"])
        .output()
        .expect("fetch in ordinary");
    assert!(!output.status.success(), "{output:?}");
    assert!(!marker.exists(), "a repository's protocol.ext.allow won");
}
