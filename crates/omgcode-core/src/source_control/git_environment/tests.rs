use super::*;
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
