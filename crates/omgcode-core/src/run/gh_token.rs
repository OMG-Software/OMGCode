//! The rules of a credentialed `gh` run (ADR-0147, ADR-0149).
//!
//! A model command whose program is `gh`, in a workspace that selects a
//! `github` source control account, gets the account's token as `GH_TOKEN`,
//! with network access ([`super::credentialed`]). `gh` sends `GH_TOKEN` only
//! to `github.com`, `*.ghe.com`, and `github.localhost`, so every argument
//! that could name another GitHub host is refused, as are the commands that
//! start other programs, change `gh`'s own setup, or print a credential. The
//! token's bytes are replaced in what the run prints.

use std::ffi::OsStr;
use std::path::Path;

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
pub(super) const CONFIG_FILES: [&str; 3] = ["config.yml", "hosts.yml", "state.yml"];

/// The marker that replaces a token's bytes in a run's output.
pub(crate) const REDACTED: &[u8] = b"[redacted source control token]";

/// Refusals. The command tool sends these to a model, so none names a path,
/// host address, or token.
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

/// Whether the runner must leave a profile variable out of a credentialed
/// `gh` run, so the profile cannot redirect the token, its host, or its
/// configuration.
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
