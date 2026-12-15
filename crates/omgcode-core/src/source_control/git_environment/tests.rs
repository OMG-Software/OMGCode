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

/// How long one `git` of the oracle test may take. A timeout fails the test.
#[cfg(unix)]
const GIT_DEADLINE: std::time::Duration = std::time::Duration::from_secs(30);

/// Run `command` in a process group of its own and return its output, or
/// fail the test when it has not finished within [`GIT_DEADLINE`].
#[cfg(unix)]
fn bounded(command: std::process::Command, what: &str) -> std::process::Output {
    bounded_within(command, what, GIT_DEADLINE)
}

/// As [`bounded`], with the deadline given. The child is polled, not handed
/// to a waiting thread, so on timeout it can be killed and reaped here.
#[cfg(unix)]
fn bounded_within(
    mut command: std::process::Command,
    what: &str,
    deadline: std::time::Duration,
) -> std::process::Output {
    use std::os::unix::process::CommandExt;
    let mut child = command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .process_group(0)
        .spawn()
        .unwrap_or_else(|error| panic!("start {what}: {error}"));
    let stdout = drain(child.stdout.take());
    let stderr = drain(child.stderr.take());
    let end = std::time::Instant::now() + deadline;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if std::time::Instant::now() < end => {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Ok(None) => stop(&mut child, what, "did not finish within the deadline"),
            Err(_) => stop(&mut child, what, "could not be polled"),
        }
    };
    // The pipes close once the group has exited; a descendant that kept one
    // open fails the test rather than holding it.
    let grace = std::time::Duration::from_secs(5);
    let collect = |pipe: std::sync::mpsc::Receiver<Vec<u8>>, name: &str| {
        pipe.recv_timeout(grace)
            .unwrap_or_else(|_| panic!("{what}: its {name} stayed open after it exited"))
    };
    std::process::Output {
        status,
        stdout: collect(stdout, "stdout"),
        stderr: collect(stderr, "stderr"),
    }
}

/// Read a child's pipe to its end on a thread of its own.
#[cfg(unix)]
fn drain<R: std::io::Read + Send + 'static>(pipe: Option<R>) -> std::sync::mpsc::Receiver<Vec<u8>> {
    let (sender, receiver) = std::sync::mpsc::channel();
    let _reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(mut pipe) = pipe {
            let _read = pipe.read_to_end(&mut bytes);
        }
        let _sent = sender.send(bytes);
    });
    receiver
}

/// Kill and reap a child that overran, and fail the test with what each
/// step reported. `Child::kill` needs no external program and stops `git`
/// itself; the system `kill`, bounded too, also ends the rest of its group
/// (an `ext::` command), since `omgcode-core` forbids the unsafe `killpg`.
#[cfg(unix)]
fn stop(child: &mut std::process::Child, what: &str, why: &str) -> ! {
    let group = format!("-{}", child.id());
    let group_kill = std::process::Command::new("kill")
        .args(["-KILL", "--", &group])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|error| error.to_string())
        .and_then(|mut kill| {
            let end = std::time::Instant::now() + std::time::Duration::from_secs(5);
            loop {
                match kill.try_wait() {
                    Ok(Some(status)) => return Ok(status),
                    Ok(None) if std::time::Instant::now() < end => {
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                    Ok(None) => {
                        let _killed = kill.kill();
                        let _reaped = kill.wait();
                        return Err("kill did not finish".to_owned());
                    }
                    Err(error) => return Err(error.to_string()),
                }
            }
        });
    let killed = child.kill();
    let reaped = child.wait();
    panic!("{what} {why}; group kill: {group_kill:?}, child kill: {killed:?}, reap: {reaped:?}");
}

/// An overrunning child fails the test promptly instead of holding it.
#[cfg(unix)]
#[test]
#[should_panic(expected = "did not finish within the deadline")]
fn an_overrunning_oracle_command_fails_the_test() {
    let mut sleeper = std::process::Command::new("sleep");
    sleeper.arg("30");
    let _output = bounded_within(sleeper, "sleep", std::time::Duration::from_millis(200));
}

/// With only the run's hardening in force, the real `git` neither uses a
/// bare repository it finds by searching nor starts an `ext::` remote a
/// repository allows, so a planted remote cannot run a command beside the
/// token. The configuration check refuses both layouts first; this shows the
/// hardening holds without it.
#[cfg(unix)]
#[test]
fn the_real_git_runs_no_planted_ext_remote() {
    // Found on `PATH` without starting anything, so the check needs no deadline.
    let installed = std::env::var_os("PATH").is_some_and(|path| {
        std::env::split_paths(&path).any(|folder| folder.join("git").is_file())
    });
    let mut version = std::process::Command::new("git");
    version.arg("--version");
    if !installed || !bounded(version, "git --version").status.success() {
        eprintln!("SKIPPED: git is not installed");
        return;
    }
    let root = tempfile::tempdir().expect("root");
    let workspace = root.path().join("workspace");
    let program = PathBuf::from("/usr/bin/git");
    let environment = credentialed_git(&program, &workspace, &[]);
    // A fixed relative name: `ext::` splits its command at spaces and expands
    // `%` placeholders, so a temporary path in it could break the control.
    // The command runs in the repository's folder, where the marker appears.
    let remote = "ext::touch ext-ran";
    let setup = |directory: &Path, args: &[&str]| {
        let mut command = std::process::Command::new("git");
        command
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", root.path())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .arg("-C")
            .arg(directory)
            .args(args);
        let output = bounded(command, "git setup");
        assert!(output.status.success(), "git {args:?}: {output:?}");
    };

    // A bare repository at the working folder.
    let bare = workspace.join("planted");
    fs::create_dir_all(&bare).expect("bare folder");
    setup(&bare, &["init", "--quiet", "--bare"]);
    setup(&bare, &["config", "protocol.ext.allow", "always"]);
    setup(&bare, &["config", "remote.origin.url", remote]);
    let marker = bare.join("ext-ran");
    // The control: under the earlier hardening alone, the remote runs.
    let mut control = unhardened_git(root.path(), &bare);
    control.args(["fetch", "origin"]);
    let _output = bounded(control, "control fetch in bare");
    assert!(marker.exists(), "the control did not run the ext remote");
    fs::remove_file(&marker).expect("remove marker");
    let mut fetch = hardened_git(&environment, &bare);
    fetch.args(["fetch", "origin"]);
    let output = bounded(fetch, "fetch in bare");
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
    setup(&ordinary, &["config", "remote.origin.url", remote]);
    let marker = ordinary.join("ext-ran");
    let mut control = unhardened_git(root.path(), &ordinary);
    control.args(["fetch", "origin"]);
    let _output = bounded(control, "control fetch in ordinary");
    assert!(marker.exists(), "the control did not run the ext remote");
    fs::remove_file(&marker).expect("remove marker");
    let mut fetch = hardened_git(&environment, &ordinary);
    fetch.args(["fetch", "origin"]);
    let output = bounded(fetch, "fetch in ordinary");
    assert!(!output.status.success(), "{output:?}");
    assert!(!marker.exists(), "a repository's protocol.ext.allow won");
}
