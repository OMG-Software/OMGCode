//! The GitHub token a bound `gh` run gets (ADR-0147).
//!
//! A workspace profile bound to a `github` review host
//! ([`crate::control::GhTokenBinding`]) gives a model command whose program
//! is that profile's `gh` the host's token as `GH_TOKEN`, with network
//! access. `gh` sends `GH_TOKEN` only to `github.com`, `*.ghe.com`, and
//! `github.localhost`, so every argument that could name another GitHub host
//! is refused, as are the commands that start other programs, change `gh`'s
//! own setup, or print a credential. The run gets an empty, read-only `gh`
//! configuration folder, and the token's bytes are replaced in what the run
//! prints.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};

use crate::control::{
    ControlStore, CredentialStore, ReviewHostStatus, ToolchainProfile, Zeroizing,
};
use crate::policy::WorkspaceId;
use crate::review_host::ReviewHostKind;
use crate::workspace::DirectoryRecord;

use super::{RunError, native_form};

/// The `gh` commands a bound run may start. Each reads or changes pull
/// requests, issues, repositories, Actions runs, releases, or labels through
/// GitHub's API and starts no other program.
const ALLOWED_COMMANDS: [&str; 10] = [
    "pr", "issue", "repo", "api", "run", "workflow", "release", "search", "label", "status",
];

/// The allowed commands without subcommands. Every other allowed command
/// must name its subcommand directly after it, so the rules below always see
/// the subcommand `gh` runs: `gh` also accepts flags such as `--repo` before
/// the subcommand.
const LEAF_COMMANDS: [&str; 2] = ["api", "status"];

/// Subcommands of an allowed command that start Git.
const REFUSED_SUBCOMMANDS: [(&str, &str); 2] = [("repo", "clone"), ("pr", "checkout")];

/// Long flags that ask `gh` to start Git: `repo fork --clone` and `--remote`,
/// `repo create --clone`, and `issue develop --checkout`.
const GIT_FLAGS: [&str; 3] = ["--clone", "--remote", "--checkout"];

/// Subcommands whose `-c` short flag is `--clone` or `--checkout`.
const GIT_SHORT_SUBCOMMANDS: [(&str, &str); 2] = [("repo", "create"), ("issue", "develop")];

/// Flags whose value `gh` reads as a repository, `[HOST/]OWNER/REPO`, with
/// `-R` as the short form of `--repo`.
const REPOSITORY_FLAGS: [&str; 4] = ["--repo", "--source", "--template", "--branch-repo"];

/// Subcommands whose `-e` short flag is `--editor`, which starts a text
/// editor that would inherit the run's environment and so the token.
const EDITOR_SUBCOMMANDS: [(&str, &str); 4] = [
    ("issue", "create"),
    ("issue", "comment"),
    ("pr", "create"),
    ("pr", "comment"),
];

/// Text that names a host `gh` would send `GH_TOKEN` to other than
/// `github.com`, compared without regard to case.
const OTHER_TOKEN_HOSTS: [&str; 2] = ["ghe.com", "github.localhost"];

/// The files `gh` reads from its configuration folder.
const CONFIG_FILES: [&str; 3] = ["config.yml", "hosts.yml", "state.yml"];

/// The marker that replaces the token's bytes in a run's output.
pub(crate) const REDACTED: &[u8] = b"[redacted GitHub token]";

/// Refusals. The command tool sends these to a model, so none names a path,
/// host address, or token.
pub(crate) const NOT_GH: &str = "a GitHub token run must start the profile's gh by its bare name";
const NO_COMMAND: &str = "gh with a GitHub token must name one of the commands pr, issue, repo, \
     api, run, workflow, release, search, label, or status first";
const FLAG_BEFORE_SUBCOMMAND: &str = "gh with a GitHub token needs a subcommand directly after \
     the command, before any flag";
const STARTS_GIT: &str = "gh repo clone, gh pr checkout, and the --clone, --remote, and \
     --checkout flags start Git, which a GitHub token run does not offer";
const OTHER_HOST: &str = "a GitHub token run reaches github.com only; an argument may not name \
     another host, a URL, or --hostname";
const OPENS_BROWSER: &str = "the --web and -w flags open a browser, which a confined run cannot; \
     use the long form of another flag that -w abbreviates";
const READS_ENVIRONMENT: &str = "the --jq and -q flags run a jq filter that can read the run's \
     environment, which holds the token; print JSON with --json and no filter, and use the long \
     form of another flag that -q abbreviates";
const OPENS_EDITOR: &str = "the --editor and -e flags open a text editor, which a GitHub token \
     run does not offer; pass the text with --body or --body-file";
const NOT_BOUND: &str = "the workspace no longer binds this profile to that GitHub review host";
const OUTSIDE_ROOTS: &str = "the profile's gh must lie in a read-only profile root, outside the workspace and every \
     writable granted folder";
#[cfg(windows)]
const CONTAINER_MAY_CHANGE: &str = "the workspace's container may change the profile's gh or a \
     folder above it, so a GitHub token run cannot trust it";
const HOLDS_CONFIG: &str = "the folder that holds the profile's gh contains a gh configuration \
     file, so a GitHub token run cannot use it as an empty configuration";
const HOLDS_GIT: &str = "the profile's PATH holds git, which would let gh choose a host from a \
     repository's remotes";
const TOKEN_UNUSABLE: &str = "the review host's token cannot be passed to gh";
const NEEDS_NETWORK: &str = "a GitHub token run needs network access";

/// Whether `program` is `gh` by its bare name: `gh`, or on Windows also
/// `gh.exe` in any case.
pub(crate) fn is_gh_program(program: &Path) -> bool {
    let Some(name) = program.to_str() else {
        return false;
    };
    if cfg!(windows) {
        name.eq_ignore_ascii_case("gh") || name.eq_ignore_ascii_case("gh.exe")
    } else {
        name == "gh"
    }
}

/// Why a bound `gh` run may not take these arguments, or `None`.
pub(crate) fn argument_refusal<S: AsRef<OsStr>>(arguments: &[S]) -> Option<&'static str> {
    let text: Vec<&str> = match arguments
        .iter()
        .map(|argument| argument.as_ref().to_str())
        .collect::<Option<Vec<_>>>()
    {
        Some(text) => text,
        None => return Some(OTHER_HOST),
    };
    let Some(command) = text.first() else {
        return Some(NO_COMMAND);
    };
    if !ALLOWED_COMMANDS.contains(command) {
        return Some(NO_COMMAND);
    }
    // A missing subcommand is refused too: what `gh` then runs is left to
    // its version's defaults.
    if !LEAF_COMMANDS.contains(command)
        && !text
            .get(1)
            .is_some_and(|subcommand| !subcommand.starts_with('-'))
    {
        return Some(FLAG_BEFORE_SUBCOMMAND);
    }
    if let Some(subcommand) = text.get(1)
        && REFUSED_SUBCOMMANDS.contains(&(command, subcommand))
    {
        return Some(STARTS_GIT);
    }
    let pair = text.get(1).map(|subcommand| (*command, *subcommand));
    let editor_short = pair.is_some_and(|pair| EDITOR_SUBCOMMANDS.contains(&pair));
    let git_short = pair.is_some_and(|pair| GIT_SHORT_SUBCOMMANDS.contains(&pair));
    let repository_positionals =
        *command == "repo" || matches!(pair, Some(("label", "clone") | ("issue", "transfer")));
    for (index, argument) in text.iter().enumerate() {
        let lower = argument.to_ascii_lowercase();
        let previous = index.checked_sub(1).and_then(|before| text.get(before));
        // The value of a flag that takes text is neither a repository
        // operand nor a host-qualified repository.
        let text_value = repository_positionals && is_text_value(previous.copied(), argument);
        let positional = repository_positionals && index >= 2 && !text_value;
        let operand = repository_operand(previous.copied(), argument, positional);
        // A file flag's value is read from disk, so the host-name checks do
        // not apply to it; a URL and a repository operand are still refused.
        let file_value = is_file_value(previous.copied(), argument);
        if lower.contains("://")
            || (!file_value && OTHER_TOKEN_HOSTS.iter().any(|host| lower.contains(host)))
            || flag_named(argument, "--hostname")
            || operand.is_some_and(names_another_repository_host)
            || (!file_value && !text_value && names_another_host(argument))
        {
            return Some(OTHER_HOST);
        }
        if GIT_FLAGS.iter().any(|flag| flag_named(argument, flag))
            || (git_short && short_flags_include(argument, 'c'))
        {
            return Some(STARTS_GIT);
        }
        // go-gh compiles a jq filter with the process environment, so
        // `env.GH_TOKEN | explode` would print the token in a form the
        // redaction does not match.
        if flag_named(argument, "--jq") || short_flags_include(argument, 'q') {
            return Some(READS_ENVIRONMENT);
        }
        if flag_named(argument, "--editor") || (editor_short && short_flags_include(argument, 'e'))
        {
            return Some(OPENS_EDITOR);
        }
        if flag_named(argument, "--web") || short_flags_include(argument, 'w') {
            return Some(OPENS_BROWSER);
        }
    }
    None
}

/// The repository `argument` names, if `gh` reads it as one: the value after
/// a repository flag, joined with `=`, attached to `-R`, or as the next
/// argument; or, where the command takes repository operands, any argument
/// that is not a flag and holds no white space.
fn repository_operand<'a>(
    previous: Option<&str>,
    argument: &'a str,
    positional: bool,
) -> Option<&'a str> {
    if previous.is_some_and(|flag| flag == "-R" || REPOSITORY_FLAGS.contains(&flag)) {
        return Some(argument);
    }
    if let Some(value) = argument.strip_prefix("-R")
        && !value.is_empty()
        && !value.starts_with('-')
    {
        // pflag reads `-R=value` as `value`.
        return Some(value.strip_prefix('=').unwrap_or(value));
    }
    for flag in REPOSITORY_FLAGS {
        if let Some(value) = argument
            .strip_prefix(flag)
            .and_then(|rest| rest.strip_prefix('='))
        {
            return Some(value);
        }
    }
    (positional && !argument.starts_with('-') && !argument.contains(char::is_whitespace))
        .then_some(argument)
}

/// Whether `argument` is the value of a [`TEXT_VALUE_FLAGS`] flag: the
/// argument after one, or one joined to it with `=`.
fn is_text_value(previous: Option<&str>, argument: &str) -> bool {
    previous.is_some_and(|flag| TEXT_VALUE_FLAGS.contains(&flag))
        || TEXT_VALUE_FLAGS.iter().any(|flag| {
            argument
                .strip_prefix(flag)
                .is_some_and(|rest| rest.starts_with('='))
        })
}

/// Whether `argument` is the value of a flag that names a local file, which
/// `gh` reads from disk and never takes as a host: `--body-file`,
/// `--notes-file`, `--input`, and `-F`, whose value is a file in `issue` and
/// `pr` and a `key=value` field in `api`.
fn is_file_value(previous: Option<&str>, argument: &str) -> bool {
    previous.is_some_and(|flag| FILE_FLAGS.contains(&flag))
        || FILE_FLAGS.iter().any(|flag| {
            flag.starts_with("--")
                && argument
                    .strip_prefix(flag)
                    .is_some_and(|rest| rest.starts_with('='))
        })
}

/// Long flags of `repo`, `label clone`, and `issue transfer` subcommands that
/// take a value in every subcommand that has them, so the next argument is
/// that value. A flag missing here leaves its value checked as an operand,
/// which can only refuse more.
const TEXT_VALUE_FLAGS: [&str; 17] = [
    "--add-topic",
    "--branch",
    "--default-branch",
    "--description",
    "--fork-name",
    "--gitignore",
    "--homepage",
    "--json",
    "--language",
    "--license",
    "--limit",
    "--org",
    "--remote-name",
    "--remove-topic",
    "--team",
    "--title",
    "--topic",
];

/// Flags whose value is a local file (or, for `api -F`, a field).
const FILE_FLAGS: [&str; 4] = ["--body-file", "--notes-file", "--input", "-F"];

/// Whether a repository operand names a host other than `github.com`. `gh`
/// reads three `/` segments as `HOST/OWNER/REPO`, whatever the host looks
/// like, so any first segment of three or more is a host.
fn names_another_repository_host(operand: &str) -> bool {
    let mut segments = operand.split('/');
    let first = segments.next().unwrap_or_default();
    segments.count() >= 2 && !first.eq_ignore_ascii_case("github.com")
}

/// Whether any other argument, or a flag's `=value`, looks like a
/// host-qualified repository such as `example.com/owner/repo` whose host is
/// not `github.com`. This catches repository operands of commands not listed
/// above; it leaves `owner/repo`, API paths, and paths that start with `.`.
fn names_another_host(argument: &str) -> bool {
    let mut candidates = vec![argument];
    if argument.starts_with('-')
        && let Some((_, value)) = argument.split_once('=')
    {
        candidates.push(value);
    }
    candidates.into_iter().any(|candidate| {
        let mut segments = candidate.split('/');
        let first = segments.next().unwrap_or_default();
        segments.count() >= 2 && looks_like_host(first) && !first.eq_ignore_ascii_case("github.com")
    })
}

/// Whether `segment` could be a host name: only host characters, not
/// starting with a dot (which a file path such as `.github` does), and with a
/// dot or a port, or `localhost`.
fn looks_like_host(segment: &str) -> bool {
    !segment.is_empty()
        && !segment.starts_with('.')
        && segment
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b':'))
        && (segment.contains(['.', ':']) || segment.eq_ignore_ascii_case("localhost"))
}

/// Whether `argument` is the long flag `name`, alone or with `=value`.
fn flag_named(argument: &str, name: &str) -> bool {
    argument
        .strip_prefix(name)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('='))
}

/// Whether `argument` is a group of short flags that includes `flag`. The
/// scan stops at `R`, which takes the rest of the group as its repository,
/// as pflag reads it. A value attached to any other short flag is counted
/// too, which can refuse an argument that only looks like one; the long form
/// avoids that.
fn short_flags_include(argument: &str, flag: char) -> bool {
    argument.strip_prefix('-').is_some_and(|rest| {
        !rest.starts_with('-') && rest.chars().take_while(|&c| c != 'R').any(|c| c == flag)
    })
}

/// What a bound run adds to the runner's preparation.
pub(super) struct GhTokenRun {
    /// The host's name, recorded with the run.
    pub(super) host: String,
    /// The host's immutable identifier, recorded with the run.
    pub(super) host_id: uuid::Uuid,
    /// The token, kept to replace it in the run's output.
    pub(super) token: Zeroizing<String>,
    /// The variables the run gets, after the profile's own.
    pub(super) environment: Vec<(OsString, OsString)>,
}

/// The inputs of [`prepare`], all read under the runner's settings lock.
pub(super) struct GhTokenRequest<'a> {
    pub(super) control: &'a ControlStore,
    pub(super) data_root: &'a Path,
    pub(super) workspace_id: WorkspaceId,
    pub(super) workspace: &'a DirectoryRecord,
    pub(super) profile: &'a ToolchainProfile,
    pub(super) path_entries: &'a [PathBuf],
    pub(super) requested_program: &'a Path,
    pub(super) program: &'a Path,
    pub(super) arguments: &'a [OsString],
    pub(super) network: bool,
    pub(super) host: &'a str,
    pub(super) host_id: Option<uuid::Uuid>,
}

/// Check a bound run and read the host's token. Nothing is recorded.
///
/// The control store must stay open across the call, as
/// [`ControlStore::load_review_host`] requires.
pub(super) fn prepare(request: &GhTokenRequest<'_>) -> Result<GhTokenRun, RunError> {
    if !request.network {
        return Err(RunError::Refused(NEEDS_NETWORK));
    }
    if !is_gh_program(request.requested_program) {
        return Err(RunError::Program(NOT_GH));
    }
    if let Some(reason) = argument_refusal(request.arguments) {
        return Err(RunError::Refused(reason));
    }
    let host = bound_host(request)?;
    if request
        .path_entries
        .iter()
        .any(|entry| super::search(Path::new("git"), std::slice::from_ref(entry)).is_some())
    {
        return Err(RunError::Refused(HOLDS_GIT));
    }
    let config = config_folder(request)?;
    let credentials =
        CredentialStore::open(request.data_root).map_err(|_| RunError::Refused(TOKEN_UNUSABLE))?;
    let loaded = request
        .control
        .load_review_host(&credentials, host.id(), host.rest_origin())
        .map_err(|_| RunError::Refused(TOKEN_UNUSABLE))?;
    let token = loaded.gh_token().ok_or(RunError::Refused(TOKEN_UNUSABLE))?;
    let mut environment: Vec<(OsString, OsString)> = vec![
        ("GH_TOKEN".into(), token.as_str().into()),
        ("GH_HOST".into(), "github.com".into()),
        ("GH_CONFIG_DIR".into(), config.into_os_string()),
    ];
    for (name, value) in [
        ("GH_PROMPT_DISABLED", "1"),
        ("GH_NO_UPDATE_NOTIFIER", "1"),
        ("GH_NO_EXTENSION_UPDATE_NOTIFIER", "1"),
        ("GH_SPINNER_DISABLED", "1"),
        ("GH_TELEMETRY", "false"),
        ("DO_NOT_TRACK", "1"),
        ("GH_PAGER", "cat"),
        ("NO_COLOR", "1"),
    ] {
        environment.push((name.into(), value.into()));
    }
    Ok(GhTokenRun {
        host: host.name().to_owned(),
        host_id: host.id(),
        token,
        environment,
    })
}

/// The `github` host the workspace binds this profile to, which must be the
/// one the request names, by name and by the identifier read at admission.
fn bound_host<'a>(request: &GhTokenRequest<'a>) -> Result<&'a ReviewHostStatus, RunError> {
    request
        .host_id
        .and_then(|host_id| {
            bound_github_host(
                request.control,
                request.workspace_id,
                request.profile.id(),
                request.host,
                host_id,
            )
        })
        .ok_or(RunError::Refused(NOT_BOUND))
}

/// The `github` host the workspace binds this profile to, when it has both
/// this name and this identifier. A host removed and added again under the
/// same name has another identifier, so it does not match.
pub(crate) fn bound_github_host<'a>(
    control: &'a ControlStore,
    workspace_id: WorkspaceId,
    profile_id: uuid::Uuid,
    name: &str,
    host_id: uuid::Uuid,
) -> Option<&'a ReviewHostStatus> {
    control
        .gh_token_host(workspace_id, profile_id)
        .filter(|host| {
            host.name() == name && host.id() == host_id && host.kind() == ReviewHostKind::GitHub
        })
}

/// The folder that holds the resolved `gh`, used as its configuration folder.
///
/// It must lie in a read-only profile root and outside the workspace and
/// every granted folder the run may write, so the run cannot put a
/// configuration file there, and it must hold none now.
fn config_folder(request: &GhTokenRequest<'_>) -> Result<PathBuf, RunError> {
    let resolved =
        fs::canonicalize(request.program).map_err(|_| RunError::Program(OUTSIDE_ROOTS))?;
    let parent = resolved.parent().ok_or(RunError::Program(OUTSIDE_ROOTS))?;
    let directory = DirectoryRecord::capture(parent)?;
    let mut in_root = false;
    for root in request.profile.read_only_roots() {
        in_root = in_root || root.contains(&directory)?;
    }
    let mut writable = request.workspace.contains(&directory)?;
    for folder in request.control.granted_folders(request.workspace_id) {
        if folder.access().write {
            writable = writable || folder.directory().contains(&directory)?;
        }
    }
    if !in_root || writable {
        return Err(RunError::Program(OUTSIDE_ROOTS));
    }
    #[cfg(windows)]
    container_cannot_change(request.workspace_id, &resolved)?;
    let folder = native_form(directory.live_path()?)?;
    if CONFIG_FILES
        .iter()
        .any(|name| fs::symlink_metadata(folder.join(name)).is_ok())
    {
        return Err(RunError::Refused(HOLDS_CONFIG));
    }
    Ok(folder)
}

/// Refuse the run unless the workspace's container can change neither the
/// resolved `gh` nor any folder above it. A folder that the container may
/// write through an inherited entry, such as one beneath its own profile
/// folder, or that lets it add, delete, or rename an entry, could otherwise
/// hold a configuration file or another `gh` at the next run. A folder whose
/// entries cannot be read refuses the run too.
#[cfg(windows)]
fn container_cannot_change(workspace_id: WorkspaceId, resolved: &Path) -> Result<(), RunError> {
    let name = crate::control::container_name(workspace_id)?;
    for path in resolved.ancestors() {
        if omgcode_platform::container::may_change(path, &name)
            .map_err(|_| RunError::Program(CONTAINER_MAY_CHANGE))?
        {
            return Err(RunError::Program(CONTAINER_MAY_CHANGE));
        }
    }
    Ok(())
}

/// Whether the runner must leave a profile variable out of a bound run, so
/// the profile cannot redirect the token, its host, or its configuration.
/// Names are compared without regard to case, as Windows compares them.
pub(super) fn replaced_variable(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    upper.starts_with("GH_")
        || upper.starts_with("GITHUB_")
        || upper.ends_with("_PROXY")
        || matches!(
            upper.as_str(),
            "PAGER"
                | "BROWSER"
                | "EDITOR"
                | "VISUAL"
                | "DEBUG"
                | "DO_NOT_TRACK"
                | "NO_COLOR"
                | "SSL_CERT_FILE"
                | "SSL_CERT_DIR"
        )
}

/// Replace every occurrence of `token` in `bytes` with [`REDACTED`], and,
/// when the output was truncated, any prefix of it that ends `bytes`, which
/// truncation inside the token leaves.
pub(super) fn redact(bytes: &[u8], token: &[u8], truncated: bool) -> Vec<u8> {
    if token.is_empty() {
        return bytes.to_vec();
    }
    let mut output = Vec::with_capacity(bytes.len());
    let mut rest = bytes;
    while let Some(index) = rest.windows(token.len()).position(|window| window == token) {
        let (before, after) = rest.split_at(index);
        output.extend_from_slice(before);
        output.extend_from_slice(REDACTED);
        rest = after.get(token.len()..).unwrap_or_default();
    }
    // Only a truncated output can end inside the token, so only then is a
    // trailing prefix of any length replaced.
    if !truncated {
        output.extend_from_slice(rest);
        return output;
    }
    let longest = token.len().saturating_sub(1).min(rest.len());
    let tail = (1..=longest)
        .rev()
        .find(|length| rest.ends_with(token.get(..*length).unwrap_or_default()));
    match tail {
        Some(length) => {
            let keep = rest.len().saturating_sub(length);
            output.extend_from_slice(rest.get(..keep).unwrap_or_default());
            output.extend_from_slice(REDACTED);
        }
        None => output.extend_from_slice(rest),
    }
    output
}

#[cfg(test)]
mod tests;
