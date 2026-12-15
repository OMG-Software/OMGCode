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

/// How long each cleanup step may take.
#[cfg(unix)]
const CLEANUP_DEADLINE: std::time::Duration = std::time::Duration::from_secs(5);

/// Run `command` in a process group of its own and return its output, or
/// fail the test when it has not finished within [`GIT_DEADLINE`].
#[cfg(unix)]
fn bounded(command: std::process::Command, what: &str) -> std::process::Output {
    bounded_within(command, what, GIT_DEADLINE)
        .unwrap_or_else(|error| panic!("start {what}: {error}"))
}

/// As [`bounded`], with the deadline given, and a start failure returned.
///
/// Output goes to files, not pipes, so a process the command leaves behind
/// cannot hold the test open. Whether the command finished or not, its whole
/// group is then killed, the command is reaped, and the group must be empty
/// (an `ext::` command runs in it); every wait is bounded.
#[cfg(unix)]
fn bounded_within(
    mut command: std::process::Command,
    what: &str,
    deadline: std::time::Duration,
) -> std::io::Result<std::process::Output> {
    use std::os::unix::process::CommandExt;
    let folder = tempfile::tempdir()?;
    let stdout = folder.path().join("stdout");
    let stderr = folder.path().join("stderr");
    let mut child = command
        .stdin(std::process::Stdio::null())
        .stdout(fs::File::create(&stdout)?)
        .stderr(fs::File::create(&stderr)?)
        .process_group(0)
        .spawn()?;
    let status = wait_within(&mut child, deadline);
    let cleaned = clean_up(&mut child);
    let Some(status) = status else {
        panic!("{what} did not finish within {deadline:?}; cleanup: {cleaned:?}");
    };
    if let Err(problem) = cleaned {
        panic!("{what} finished, but cleanup failed: {problem}");
    }
    Ok(std::process::Output {
        status,
        stdout: fs::read(&stdout)?,
        stderr: fs::read(&stderr)?,
    })
}

/// The child's exit status, or `None` when it has not exited within
/// `deadline` or cannot be polled.
#[cfg(unix)]
fn wait_within(
    child: &mut std::process::Child,
    deadline: std::time::Duration,
) -> Option<std::process::ExitStatus> {
    let end = std::time::Instant::now() + deadline;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) if std::time::Instant::now() < end => {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Ok(None) | Err(_) => return None,
        }
    }
}

/// What the system `kill` reported for one signal.
#[cfg(unix)]
#[derive(Debug, PartialEq, Eq)]
enum Signal {
    /// The signal reached a process.
    Delivered,
    /// No process matched: the only failure that proves absence.
    NoSuchProcess,
    /// Any other failure, such as a refused signal, which proves nothing.
    Failed(String),
}

/// Classify `kill`'s outcome. Its messages are read under `LC_ALL=C`, where
/// every common `kill` names `ESRCH` as "No such process".
#[cfg(unix)]
fn classify(success: bool, stderr: &str) -> Signal {
    if success {
        Signal::Delivered
    } else if stderr.contains("No such process") {
        Signal::NoSuchProcess
    } else {
        Signal::Failed(stderr.trim().to_owned())
    }
}

/// Run the system `kill` with `arguments`, bounded. `omgcode-core` forbids
/// unsafe code, so `killpg` is not used.
#[cfg(unix)]
fn signal(arguments: &[&str]) -> Signal {
    let folder = match tempfile::tempdir() {
        Ok(folder) => folder,
        Err(error) => return Signal::Failed(format!("no folder for kill: {error}")),
    };
    let errors = folder.path().join("stderr");
    let file = match fs::File::create(&errors) {
        Ok(file) => file,
        Err(error) => return Signal::Failed(format!("no file for kill: {error}")),
    };
    let mut kill = match std::process::Command::new("kill")
        .args(arguments)
        .env("LC_ALL", "C")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(file)
        .spawn()
    {
        Ok(kill) => kill,
        Err(error) => return Signal::Failed(format!("kill could not start: {error}")),
    };
    let Some(status) = wait_within(&mut kill, CLEANUP_DEADLINE) else {
        let killed = kill.kill();
        let reaped = wait_within(&mut kill, CLEANUP_DEADLINE).is_some();
        return Signal::Failed(format!(
            "kill did not finish (kill: {killed:?}, reaped: {reaped})"
        ));
    };
    let stderr = fs::read_to_string(&errors).unwrap_or_default();
    classify(status.success(), &stderr)
}

/// Kill the child's whole process group, reap the child, and confirm that
/// no process of the group is left. Each failure is reported; only `ESRCH`
/// counts as the group being gone.
#[cfg(unix)]
fn clean_up(child: &mut std::process::Child) -> Result<(), String> {
    clean_up_with(child, signal)
}

/// [`clean_up`] with the signal sender given, so a test can make it fail.
#[cfg(unix)]
fn clean_up_with(
    child: &mut std::process::Child,
    signal: impl Fn(&[&str]) -> Signal,
) -> Result<(), String> {
    let group = format!("-{}", child.id());
    let mut problems = Vec::new();
    if let Signal::Failed(problem) = signal(&["-KILL", "--", &group]) {
        problems.push(format!("group kill: {problem}"));
    }
    // The child itself, also when the system `kill` could not run.
    if matches!(child.try_wait(), Ok(None)) {
        if let Err(error) = child.kill() {
            problems.push(format!("child kill: {error}"));
        }
        if wait_within(child, CLEANUP_DEADLINE).is_none() {
            problems.push("the child was not reaped".to_owned());
        }
    }
    // Once the child is reaped, the group is gone when signal 0 finds no
    // process of it; orphans are reaped by init.
    let end = std::time::Instant::now() + CLEANUP_DEADLINE;
    loop {
        match signal(&["-0", "--", &group]) {
            Signal::NoSuchProcess => break,
            Signal::Delivered if std::time::Instant::now() < end => {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Signal::Delivered => {
                problems.push("a process of the group survived".to_owned());
                break;
            }
            Signal::Failed(problem) => {
                problems.push(format!("group check: {problem}"));
                break;
            }
        }
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems.join("; "))
    }
}

/// A refused group signal makes cleanup fail, both for the kill and for the
/// absence check, and the child is still killed and reaped through
/// `Child::kill`, which needs no signal of the system `kill`.
#[cfg(unix)]
#[test]
fn a_refused_group_signal_fails_the_cleanup() {
    use std::os::unix::process::CommandExt;
    let mut child = std::process::Command::new("sleep")
        .arg("30")
        .process_group(0)
        .spawn()
        .expect("spawn sleep");
    let pid = child.id().to_string();

    let result = clean_up_with(&mut child, |_| Signal::Failed("refused".to_owned()));

    let problem = result.expect_err("a refused signal must fail the cleanup");
    assert!(problem.contains("group kill: refused"), "{problem}");
    assert!(problem.contains("group check: refused"), "{problem}");
    assert!(
        matches!(child.try_wait(), Ok(Some(_))),
        "the child was not reaped"
    );
    assert_eq!(signal(&["-0", &pid]), Signal::NoSuchProcess);

    // A failed kill fails the cleanup even when the group is then gone.
    let mut child = std::process::Command::new("sleep")
        .arg("30")
        .process_group(0)
        .spawn()
        .expect("spawn sleep");
    let result = clean_up_with(&mut child, |arguments| match arguments {
        ["-KILL", ..] => Signal::Failed("refused".to_owned()),
        _ => Signal::NoSuchProcess,
    });
    assert_eq!(result, Err("group kill: refused".to_owned()));
    assert!(matches!(child.try_wait(), Ok(Some(_))));
}

/// Only "No such process" proves a process absent; a refused or otherwise
/// failed signal does not.
#[cfg(unix)]
#[test]
fn only_a_missing_process_counts_as_gone() {
    assert_eq!(classify(true, ""), Signal::Delivered);
    assert_eq!(
        classify(false, "kill: (-4242): No such process\n"),
        Signal::NoSuchProcess
    );
    assert_eq!(
        classify(
            false,
            "kill: sending signal to -4242 failed: No such process\n"
        ),
        Signal::NoSuchProcess
    );
    assert_eq!(
        classify(false, "kill: (1): Operation not permitted\n"),
        Signal::Failed("kill: (1): Operation not permitted".to_owned())
    );
    assert!(matches!(classify(false, ""), Signal::Failed(_)));
    // Init exists: signalling it is delivered (as root) or refused, never
    // taken for its absence.
    assert_ne!(signal(&["-0", "1"]), Signal::NoSuchProcess);
}

/// Whether the `git` the oracle would start runs and is 2.31 or later, the
/// first that reads `GIT_CONFIG_COUNT`, as credentialed runs require.
#[cfg(unix)]
fn git_oracle_available() -> bool {
    let mut version = std::process::Command::new("git");
    version.arg("--version");
    let Ok(output) = bounded_within(version, "git --version", GIT_DEADLINE) else {
        return false;
    };
    let text = String::from_utf8_lossy(&output.stdout);
    let mut numbers = text
        .trim()
        .strip_prefix("git version ")
        .unwrap_or_default()
        .split('.')
        .map(|part| part.parse::<u32>().ok());
    let (Some(Some(major)), Some(Some(minor))) = (numbers.next(), numbers.next()) else {
        return false;
    };
    output.status.success() && (major, minor) >= (2, 31)
}

/// An overrunning command fails the test promptly, and the process it left
/// running in its group is ended as well.
#[cfg(unix)]
#[test]
fn an_overrunning_oracle_command_fails_and_leaves_nothing_running() {
    let folder = tempfile::tempdir().expect("folder");
    let recorded = folder.path().join("pid");
    let mut command = std::process::Command::new("sh");
    command
        .arg("-c")
        .arg("sleep 30 & echo $! > \"$1\"; wait")
        .arg("sh")
        .arg(&recorded);
    let deadline = std::time::Duration::from_millis(500);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        bounded_within(command, "sh", deadline)
    }));
    let payload = result.expect_err("an overrun must fail the test");
    let message = payload
        .downcast_ref::<String>()
        .cloned()
        .unwrap_or_default();
    assert!(message.contains("did not finish"), "{message}");
    assert!(message.contains("cleanup: Ok(())"), "{message}");
    let descendant = fs::read_to_string(&recorded).expect("recorded pid");
    assert_eq!(
        signal(&["-0", descendant.trim()]),
        Signal::NoSuchProcess,
        "the background process survived"
    );
}

/// With only the run's hardening in force, the real `git` neither uses a
/// bare repository it finds by searching nor starts an `ext::` remote a
/// repository allows, so a planted remote cannot run a command beside the
/// token. The configuration check refuses both layouts first; this shows the
/// hardening holds without it.
#[cfg(unix)]
#[test]
fn the_real_git_runs_no_planted_ext_remote() {
    if !git_oracle_available() {
        eprintln!("SKIPPED: no runnable git 2.31 or later");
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
