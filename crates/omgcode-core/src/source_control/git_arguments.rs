//! The `git` commands that get a workspace's source control accounts
//! (ADR-0149, items 7 and 11).
//!
//! Only `push`, `fetch`, `pull`, `clone`, and `ls-remote` reach a remote, so
//! only they get credentials. The subcommand must be the first argument, so
//! no global option such as `-c`, `--config-env`, `--exec-path`, or
//! `--git-dir` reaches Git. Each subcommand then takes only the options
//! listed here, spelled in full. Git accepts any unambiguous abbreviation of
//! a long option, and some options have synonyms, so a list of refused
//! options always misses one. No listed option names a program for either
//! side to run, a template, configuration, another repository, or a
//! submodule to recurse into. The lists also say which options take a
//! value, so a value such as `--` is skipped as Git skips it rather than
//! read as the end of the options. A remote given as a URL must use
//! `https`.
//!
//! Every refusal text reaches a model, so none names a path or token.

use std::ffi::OsStr;
use std::path::Path;

/// The subcommands that reach a remote and so get credentials.
pub const CREDENTIALED_SUBCOMMANDS: [&str; 5] = ["push", "fetch", "pull", "clone", "ls-remote"];

/// How an option takes its value, as Git's option parser reads it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Takes {
    /// No value; `--name=value` is refused.
    Nothing,
    /// A value after `=`, or joined to a short letter, or else the next
    /// argument, whatever that argument is.
    Next,
    /// An optional value, only after `=` or joined to a short letter; the
    /// next argument is never its value.
    Joined,
}

use Takes::{Joined, Next, Nothing};

/// The options one subcommand takes: long names without `--`, and short
/// letters.
struct Options {
    long: &'static [&'static [(&'static str, Takes)]],
    short: &'static [&'static [(char, Takes)]],
}

impl Options {
    fn long(&self, name: &str) -> Option<Takes> {
        self.long
            .iter()
            .flat_map(|list| list.iter())
            .find(|(listed, _)| *listed == name)
            .map(|(_, takes)| *takes)
    }

    fn short(&self, letter: char) -> Option<Takes> {
        self.short
            .iter()
            .flat_map(|list| list.iter())
            .find(|(listed, _)| *listed == letter)
            .map(|(_, takes)| *takes)
    }
}

/// Options of every subcommand except `ls-remote`.
const TRANSFER_LONG: &[(&str, Takes)] = &[
    ("quiet", Nothing),
    ("verbose", Nothing),
    ("progress", Nothing),
    ("no-progress", Nothing),
    ("ipv4", Nothing),
    ("ipv6", Nothing),
    ("no-recurse-submodules", Nothing),
];
const TRANSFER_SHORT: &[(char, Takes)] = &[
    ('q', Nothing),
    ('v', Nothing),
    ('4', Nothing),
    ('6', Nothing),
];

/// Options of `fetch`, `pull`, and `clone` that limit the history fetched.
const SHALLOW_LONG: &[(&str, Takes)] = &[
    ("depth", Next),
    ("shallow-since", Next),
    ("shallow-exclude", Next),
];

/// Options of `fetch` and `pull`.
const FETCH_LONG: &[(&str, Takes)] = &[
    ("all", Nothing),
    ("append", Nothing),
    ("force", Nothing),
    ("tags", Nothing),
    ("no-tags", Nothing),
    ("prune", Nothing),
    ("dry-run", Nothing),
    ("keep", Nothing),
    ("deepen", Next),
    ("unshallow", Nothing),
    ("set-upstream", Nothing),
    ("server-option", Next),
];
const FETCH_SHORT: &[(char, Takes)] = &[
    ('a', Nothing),
    ('f', Nothing),
    ('t', Nothing),
    ('p', Nothing),
    ('k', Nothing),
    ('o', Next),
];

const FETCH: Options = Options {
    long: &[
        TRANSFER_LONG,
        SHALLOW_LONG,
        FETCH_LONG,
        &[
            ("atomic", Nothing),
            ("jobs", Next),
            ("prune-tags", Nothing),
            ("filter", Next),
            ("no-write-fetch-head", Nothing),
            ("no-auto-maintenance", Nothing),
            ("no-auto-gc", Nothing),
            ("show-forced-updates", Nothing),
            ("no-show-forced-updates", Nothing),
        ],
    ],
    short: &[
        TRANSFER_SHORT,
        FETCH_SHORT,
        &[('n', Nothing), ('j', Next), ('P', Nothing)],
    ],
};

/// `pull` also takes the options of the merge or rebase it runs, but not
/// a strategy, which names a program, or signing, which runs one.
const PULL: Options = Options {
    long: &[
        TRANSFER_LONG,
        SHALLOW_LONG,
        FETCH_LONG,
        &[
            ("jobs", Joined),
            ("rebase", Joined),
            ("no-rebase", Nothing),
            ("stat", Nothing),
            ("no-stat", Nothing),
            ("log", Joined),
            ("no-log", Nothing),
            ("squash", Nothing),
            ("no-squash", Nothing),
            ("commit", Nothing),
            ("no-commit", Nothing),
            ("no-edit", Nothing),
            ("ff", Nothing),
            ("no-ff", Nothing),
            ("ff-only", Nothing),
            ("autostash", Nothing),
            ("no-autostash", Nothing),
            ("allow-unrelated-histories", Nothing),
        ],
    ],
    short: &[
        TRANSFER_SHORT,
        FETCH_SHORT,
        &[('n', Nothing), ('j', Joined), ('r', Joined)],
    ],
};

const CLONE: Options = Options {
    long: &[
        TRANSFER_LONG,
        SHALLOW_LONG,
        &[
            ("no-checkout", Nothing),
            ("bare", Nothing),
            ("mirror", Nothing),
            ("origin", Next),
            ("branch", Next),
            ("single-branch", Nothing),
            ("no-single-branch", Nothing),
            ("no-tags", Nothing),
            ("reject-shallow", Nothing),
            ("no-reject-shallow", Nothing),
            ("sparse", Nothing),
            ("filter", Next),
            ("jobs", Next),
            ("server-option", Next),
        ],
    ],
    short: &[
        TRANSFER_SHORT,
        &[('n', Nothing), ('o', Next), ('b', Next), ('j', Next)],
    ],
};

/// `push` takes no `--repo`, which names a remote outside the operands.
const PUSH: Options = Options {
    long: &[
        TRANSFER_LONG,
        &[
            ("all", Nothing),
            ("branches", Nothing),
            ("mirror", Nothing),
            ("delete", Nothing),
            ("tags", Nothing),
            ("follow-tags", Nothing),
            ("no-follow-tags", Nothing),
            ("dry-run", Nothing),
            ("porcelain", Nothing),
            ("force", Nothing),
            ("force-with-lease", Joined),
            ("no-force-with-lease", Nothing),
            ("force-if-includes", Nothing),
            ("no-force-if-includes", Nothing),
            ("atomic", Nothing),
            ("no-atomic", Nothing),
            ("thin", Nothing),
            ("no-thin", Nothing),
            ("set-upstream", Nothing),
            ("prune", Nothing),
            ("no-verify", Nothing),
            ("push-option", Next),
        ],
    ],
    short: &[
        TRANSFER_SHORT,
        &[
            ('d', Nothing),
            ('n', Nothing),
            ('f', Nothing),
            ('u', Nothing),
            ('o', Next),
        ],
    ],
};

const LS_REMOTE: Options = Options {
    long: &[&[
        ("quiet", Nothing),
        ("tags", Nothing),
        ("branches", Nothing),
        ("heads", Nothing),
        ("refs", Nothing),
        ("get-url", Nothing),
        ("symref", Nothing),
        ("exit-code", Nothing),
        ("sort", Next),
        ("server-option", Next),
    ]],
    short: &[&[('q', Nothing), ('t', Nothing), ('b', Nothing), ('o', Next)]],
};

const NOT_FIRST: &str = "a git command that reaches a remote must name push, fetch, pull, clone, \
     or ls-remote as its first argument, with no option before it";
const REFUSED_OPTION: &str = "a git run with credentials takes only the common options of push, \
     fetch, pull, clone, and ls-remote, spelled in full; abbreviations are refused, and so are \
     options that name a program to run, a template, configuration, another repository, or \
     submodules";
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
    let options = match subcommand {
        "push" => &PUSH,
        "fetch" => &FETCH,
        "pull" => &PULL,
        "clone" => &CLONE,
        _ => &LS_REMOTE,
    };
    let mut rest = text.iter().skip(1);
    let mut options_ended = false;
    let mut first_operand = true;
    while let Some(argument) = rest.next() {
        if !options_ended && *argument == "--" {
            options_ended = true;
            continue;
        }
        if !options_ended && let Some(long) = argument.strip_prefix("--") {
            let (name, joined) = long
                .split_once('=')
                .map_or((long, false), |(name, _)| (name, true));
            match options.long(name) {
                None => return Some(REFUSED_OPTION),
                Some(Nothing) if joined => return Some(REFUSED_OPTION),
                // Git takes the next argument as the value even when it
                // looks like an option or is `--`.
                Some(Next) if !joined => {
                    let _value = rest.next();
                }
                Some(_) => {}
            }
            continue;
        }
        if !options_ended
            && argument.len() > 1
            && let Some(letters) = argument.strip_prefix('-')
        {
            match short_group(options, letters) {
                None => return Some(REFUSED_OPTION),
                Some(true) => {
                    let _value = rest.next();
                }
                Some(false) => {}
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

/// Read a group of short options such as `-qb`, as Git does: letters until
/// one takes a value, whose value is the rest of the group or, when the
/// rest is empty and the value is required, the next argument. Returns
/// whether the next argument is that value, or `None` for a letter the
/// subcommand does not take.
fn short_group(options: &Options, letters: &str) -> Option<bool> {
    for (index, letter) in letters.char_indices() {
        match options.short(letter)? {
            Nothing => {}
            Next => return Some(index + letter.len_utf8() == letters.len()),
            Joined => return Some(false),
        }
    }
    Some(false)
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
