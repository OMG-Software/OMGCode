//! The environment of a credentialed run (ADR-0149, item 9).
//!
//! Git reads command-scope configuration from `GIT_CONFIG_COUNT`,
//! `GIT_CONFIG_KEY_<n>`, and `GIT_CONFIG_VALUE_<n>`, which outranks every
//! file. A credentialed `git` run, and every `git` a credentialed `gh` run
//! starts, gets entries that run no credential helper, no hook, and no
//! file-system monitor, allow only the `https` transport (pinning each other
//! transport Git names, so a repository's `protocol.<name>.allow` loses),
//! use no bare repository Git finds by searching, and turn off submodule
//! recursion and automatic maintenance. A `git` run then gets one
//! `http.<root>/.extraHeader` per web root of each selected account, which
//! Git sends only to addresses under that root, after any rewriting.
//!
//! `GIT_CONFIG_GLOBAL` names a file that cannot exist (beneath the checked
//! program file, which only administrators can change), because the
//! sandbox's home folder is writable by every run, and `GIT_CEILING_DIRECTORIES` stops
//! Git's repository search at the workspace; the runner checked every
//! repository that search could reach ([`super::git_config`]). The profile's variables that could
//! redirect Git, its transport, or the loader are left out
//! ([`replaced_variable`]).

use std::ffi::OsString;
use std::path::Path;

use base64::Engine as _;

use crate::control::Zeroizing;

/// One account's token, as a credentialed `git` run sends it.
pub struct GitAccount<'a> {
    /// The web roots the account's token is sent to, without trailing `/`.
    pub web_roots: &'a [String],
    /// The username Git's HTTPS sign-in sends.
    pub username: &'a str,
    /// The token.
    pub token: &'a [u8],
}

/// The variables a credentialed run adds, and the secret values in them,
/// which the runner replaces in what the run prints.
pub struct GitEnvironment {
    /// The variables, after the profile's own.
    pub variables: Vec<(OsString, OsString)>,
    /// Every secret text the variables hold: each header value and the
    /// base64 credential inside it.
    pub secrets: Vec<Zeroizing<Vec<u8>>>,
}

/// The environment of a credentialed `git` run. `program` is the resolved
/// `git`; a hooks folder beneath it cannot exist, because it is a file only
/// administrators can change.
pub fn credentialed_git(
    program: &Path,
    workspace: &Path,
    accounts: &[GitAccount<'_>],
) -> GitEnvironment {
    let mut entries = hardening(program);
    let mut secrets = Vec::new();
    let beneath = program;
    for account in accounts {
        let mut joined = Zeroizing::new(Vec::with_capacity(
            account.username.len() + 1 + account.token.len(),
        ));
        joined.extend_from_slice(account.username.as_bytes());
        joined.push(b':');
        joined.extend_from_slice(account.token);
        let encoded = Zeroizing::new(base64::engine::general_purpose::STANDARD.encode(&*joined));
        let header = Zeroizing::new(format!("Authorization: Basic {}", encoded.as_str()));
        for root in account.web_roots {
            let root = root.trim_end_matches('/');
            entries.push((
                format!("http.{root}/.extraHeader"),
                Zeroizing::new(header.as_str().to_owned()),
            ));
        }
        secrets.push(Zeroizing::new(encoded.as_bytes().to_vec()));
        secrets.push(Zeroizing::new(account.token.to_vec()));
    }
    GitEnvironment {
        variables: variables(entries, beneath, workspace),
        secrets,
    }
}

/// The environment every `git` a credentialed `gh` run starts gets: the same
/// hardening, without any header. `gh` is the resolved, checked `gh`.
pub fn hardened_for_gh(gh: &Path, workspace: &Path) -> Vec<(OsString, OsString)> {
    variables(hardening(gh), gh, workspace)
}

/// The configuration entries that run nothing a repository names.
fn hardening(beneath: &Path) -> Vec<(String, Zeroizing<String>)> {
    let no_hooks = beneath.join("hooks").to_string_lossy().into_owned();
    [
        ("credential.helper", String::new()),
        ("core.hooksPath", no_hooks),
        ("core.fsmonitor", "false".to_owned()),
        ("core.askPass", String::new()),
        // A command-scope `protocol.<name>.allow` outranks the repository's,
        // while `protocol.allow` is read only for a transport that has no
        // key of its own anywhere, so each transport is pinned (ADR-0158).
        ("protocol.allow", "never".to_owned()),
        ("protocol.ext.allow", "never".to_owned()),
        ("protocol.fd.allow", "never".to_owned()),
        ("protocol.file.allow", "never".to_owned()),
        ("protocol.git.allow", "never".to_owned()),
        ("protocol.ssh.allow", "never".to_owned()),
        ("protocol.http.allow", "never".to_owned()),
        ("protocol.https.allow", "always".to_owned()),
        // Git takes a bare repository only when it is named, never one it
        // finds by searching upwards.
        ("safe.bareRepository", "explicit".to_owned()),
        ("fetch.recurseSubmodules", "false".to_owned()),
        ("push.recurseSubmodules", "no".to_owned()),
        ("submodule.recurse", "false".to_owned()),
        ("maintenance.auto", "false".to_owned()),
        ("gc.auto", "0".to_owned()),
    ]
    .into_iter()
    .map(|(key, value)| (key.to_owned(), Zeroizing::new(value)))
    .collect()
}

/// The variables that carry `entries`, and the fixed variables around them.
fn variables(
    entries: Vec<(String, Zeroizing<String>)>,
    beneath: &Path,
    workspace: &Path,
) -> Vec<(OsString, OsString)> {
    let mut variables: Vec<(OsString, OsString)> = vec![
        ("GIT_CONFIG_COUNT".into(), entries.len().to_string().into()),
        (
            "GIT_CONFIG_GLOBAL".into(),
            beneath.join("gitconfig").into_os_string(),
        ),
        (
            "GIT_CEILING_DIRECTORIES".into(),
            workspace
                .parent()
                .unwrap_or(workspace)
                .as_os_str()
                .to_owned(),
        ),
        ("GIT_TERMINAL_PROMPT".into(), "0".into()),
        ("GIT_ASKPASS".into(), OsString::new()),
        ("SSH_ASKPASS".into(), OsString::new()),
        ("GIT_MERGE_AUTOEDIT".into(), "no".into()),
        ("GIT_PAGER".into(), "cat".into()),
        ("GIT_EDITOR".into(), ":".into()),
        ("GCM_INTERACTIVE".into(), "never".into()),
    ];
    for (index, (key, value)) in entries.into_iter().enumerate() {
        variables.push((format!("GIT_CONFIG_KEY_{index}").into(), key.into()));
        variables.push((
            format!("GIT_CONFIG_VALUE_{index}").into(),
            value.as_str().into(),
        ));
    }
    variables
}

/// Whether the runner must leave a profile variable out of a credentialed
/// run, so the profile cannot redirect Git, its transport, its configuration,
/// or the loader. Names are compared without regard to case, as Windows
/// compares them.
pub fn replaced_variable(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    ["GIT_", "GCM_", "CURL_", "SSL_", "LD_", "XDG_CONFIG"]
        .iter()
        .any(|prefix| upper.starts_with(prefix))
        || upper.ends_with("_PROXY")
        || matches!(
            upper.as_str(),
            "SSH_ASKPASS" | "PAGER" | "EDITOR" | "VISUAL" | "BROWSER" | "PREFIX" | "EXEPATH"
        )
}

#[cfg(test)]
mod tests;
