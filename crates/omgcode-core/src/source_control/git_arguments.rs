//! The `git` commands that get a workspace's source control accounts
//! (ADR-0149, items 7 and 11).
//!
//! Only `push`, `fetch`, `pull`, `clone`, and `ls-remote` reach a remote, so
//! only they get credentials. The subcommand must be the first argument, so
//! no global option such as `-c`, `--config-env`, `--exec-path`, or
//! `--git-dir` reaches Git, and the options that name a program to run on
//! the remote side, a template, configuration, or submodules are refused. A
//! remote given as a URL must use `https`.
//!
//! Every refusal text reaches a model, so none names a path or token.

use std::ffi::OsStr;
use std::path::Path;

/// The subcommands that reach a remote and so get credentials.
pub const CREDENTIALED_SUBCOMMANDS: [&str; 5] = ["push", "fetch", "pull", "clone", "ls-remote"];

/// Long options refused in every credentialed subcommand. Each names a
/// program the remote side runs, a folder of hook templates, configuration,
/// or submodule work, which starts Git in other repositories.
const REFUSED_LONG: [&str; 7] = [
    "--upload-pack",
    "--receive-pack",
    "--exec",
    "--template",
    "--config",
    "--recurse-submodules",
    "--shallow-submodules",
];

/// Subcommands whose `-u` is `--upload-pack`. In `push` it is
/// `--set-upstream`, and in `fetch` and `pull` `--update-head-ok`.
const UPLOAD_PACK_SHORT: [&str; 2] = ["clone", "ls-remote"];

const NOT_FIRST: &str = "a git command that reaches a remote must name push, fetch, pull, clone, \
     or ls-remote as its first argument, with no option before it";
const REFUSED_OPTION: &str = "--upload-pack, --receive-pack, --exec, --template, --config, \
     --recurse-submodules, --shallow-submodules, -u on clone and ls-remote, and -c on clone are \
     refused when git gets credentials";
const NOT_HTTPS: &str = "a remote given as an address must use https://";
const NOT_TEXT: &str =
    "a git argument that is not valid Unicode is refused when git gets credentials";

/// Whether `program` is `git` by its bare name: `git`, or on Windows also
/// `git.exe` in any case.
pub fn is_git_program(program: &Path) -> bool {
    let Some(name) = program.to_str() else {
        return false;
    };
    if cfg!(windows) {
        name.eq_ignore_ascii_case("git") || name.eq_ignore_ascii_case("git.exe")
    } else {
        name == "git"
    }
}

/// The credentialed subcommand `arguments` start, if any. A first argument
/// that is not one of [`CREDENTIALED_SUBCOMMANDS`] is a `git` command that
/// gets no credentials and runs as any other command.
pub fn credentialed_subcommand<S: AsRef<OsStr>>(arguments: &[S]) -> Option<&'static str> {
    let first = arguments.first()?.as_ref().to_str()?;
    CREDENTIALED_SUBCOMMANDS
        .into_iter()
        .find(|subcommand| *subcommand == first)
}

/// Whether the first argument is an option, which may hide a credentialed
/// subcommand behind a global option such as `-C` or `-c`. Such a command
/// gets no credentials, and the turn refuses it when the workspace selects an
/// account, so the model learns to put the subcommand first.
pub fn starts_with_option<S: AsRef<OsStr>>(arguments: &[S]) -> bool {
    arguments
        .first()
        .and_then(|first| first.as_ref().to_str())
        .is_some_and(|first| first.starts_with('-'))
}

/// Why a credentialed `git` run may not take these arguments, or `None`.
pub fn argument_refusal<S: AsRef<OsStr>>(arguments: &[S]) -> Option<&'static str> {
    let Some(text) = arguments
        .iter()
        .map(|argument| argument.as_ref().to_str())
        .collect::<Option<Vec<&str>>>()
    else {
        return Some(NOT_TEXT);
    };
    let Some(subcommand) = credentialed_subcommand(&text) else {
        return Some(NOT_FIRST);
    };
    let mut options_ended = false;
    let mut first_operand = true;
    for argument in text.iter().skip(1) {
        if !options_ended && *argument == "--" {
            options_ended = true;
            continue;
        }
        if !options_ended && argument.starts_with("--") {
            if REFUSED_LONG
                .iter()
                .any(|refused| prefix_of_long(argument, refused))
            {
                return Some(REFUSED_OPTION);
            }
            continue;
        }
        if !options_ended && argument.starts_with('-') && argument.len() > 1 {
            let flags = argument.get(1..).unwrap_or_default();
            if (UPLOAD_PACK_SHORT.contains(&subcommand) && flags.contains('u'))
                || (subcommand == "clone" && flags.contains('c'))
            {
                return Some(REFUSED_OPTION);
            }
            continue;
        }
        if let Some(refusal) = operand_refusal(argument, first_operand) {
            return Some(refusal);
        }
        first_operand = false;
    }
    None
}

/// Whether `argument` is the long option `option` or an abbreviation of it
/// that Git would accept, alone or with `=value`. Git takes any unambiguous
/// prefix of a long option, so a prefix of at least `--` and four letters is
/// treated as the option itself.
fn prefix_of_long(argument: &str, option: &str) -> bool {
    let name = argument.split_once('=').map_or(argument, |(name, _)| name);
    name == option || (name.len() >= 6 && option.starts_with(name))
}

/// Why an operand may not be passed: an address that is not `https://`, a
/// transport such as `ext::`, or, for the repository (the first operand),
/// Git's `host:path` SSH form. A later operand such as the refspec
/// `HEAD:main` has the same shape and is not an address. Git's own
/// `protocol.allow` setting, which the run sets to `https` only, refuses
/// every other transport in any position.
fn operand_refusal(operand: &str, repository: bool) -> Option<&'static str> {
    if operand.contains("::") {
        return Some(NOT_HTTPS);
    }
    if let Some((scheme, _)) = operand.split_once("://") {
        return (!scheme.eq_ignore_ascii_case("https")).then_some(NOT_HTTPS);
    }
    // `host:path` and `user@host:path` are SSH. A Windows drive path such as
    // `C:\work` has a one-letter part before the colon.
    if repository
        && let Some((before, _)) = operand.split_once(':')
        && !before.contains(['/', '\\'])
        && before.len() > 1
    {
        return Some(NOT_HTTPS);
    }
    None
}

#[cfg(test)]
mod tests;
