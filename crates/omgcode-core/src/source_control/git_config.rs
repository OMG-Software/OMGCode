//! The repository configuration a credentialed run refuses (ADR-0149, item
//! 10).
//!
//! A repository's own configuration can name programs Git starts, rewrite
//! remote addresses, add HTTP headers, or set a proxy, and a URL-specific
//! `http` key in it outranks the less specific command-scope keys the run
//! sets. Git has no switch to ignore it, so before a credentialed run the
//! repository's `config` and `config.worktree` (and the common folder's
//! `config` for a linked worktree) are read without includes, and the run is
//! refused if any key is outside an allowlist of keys that start no program
//! and change no transport. A file that does not parse refuses the run.
//!
//! Every folder Git could take as the run's Git folder is checked, from the
//! run's working folder upwards to the workspace, where the run's
//! `GIT_CEILING_DIRECTORIES` makes Git stop (ADR-0158). Git takes the first
//! of these it accepts, and the runner cannot tell in advance which one that
//! is: a `.git` folder that is not a valid Git folder is skipped, and a
//! folder that is itself a repository is taken as a bare one. So the runner
//! checks each `.git` folder whether or not Git would accept it, the folder a
//! `.git` file names (where Git's search ends), and each folder that could
//! be a bare repository: one holding `HEAD` and any of `objects`, `refs`, or
//! `commondir`, which Git requires of a Git folder. Each Git folder must lie
//! inside the workspace or a granted folder, so a `.git` file cannot make the
//! runner read another file.

use std::fs;
use std::path::{Path, PathBuf};

/// The largest configuration file read. A larger one refuses the run.
const MAX_CONFIG_BYTES: u64 = 256 * 1024;

/// Keys allowed in their section: `section.key`, or `section.*.key` for a
/// key in any subsection. Compared without regard to case.
const ALLOWED_KEYS: &[&str] = &[
    "core.repositoryformatversion",
    "core.filemode",
    "core.bare",
    "core.logallrefupdates",
    "core.ignorecase",
    "core.precomposeunicode",
    "core.symlinks",
    "core.autocrlf",
    "core.eol",
    "core.safecrlf",
    "core.longpaths",
    "core.worktree",
    "core.sparsecheckout",
    "core.sparsecheckoutcone",
    "core.untrackedcache",
    "core.splitindex",
    "core.commitgraph",
    "core.multipackindex",
    "core.abbrev",
    "core.quotepath",
    "core.checkstat",
    "core.trustctime",
    "core.compression",
    "core.loosecompression",
    "core.hidedotfiles",
    "core.fscache",
    "remote.*.url",
    "remote.*.pushurl",
    "remote.*.fetch",
    "remote.*.push",
    "remote.*.tagopt",
    "remote.*.prune",
    "remote.*.prunetags",
    "remote.*.mirror",
    "remote.*.skipdefaultupdate",
    "remote.*.skipfetchall",
    "remote.*.promisor",
    "remote.*.partialclonefilter",
    "branch.*.remote",
    "branch.*.merge",
    "branch.*.rebase",
    "branch.*.pushremote",
    "branch.*.description",
    // Notes that editors and `gh` keep for themselves (ADR-0181). Git reads
    // none of them, and none names a program, a host, or a transport.
    "branch.*.github-pr-owner-number",
    "branch.*.github-pr-base-branch",
    "branch.*.vscode-merge-base",
    "branch.*.gh-merge-base",
    "remote.*.github-pr-remote",
    "user.name",
    "user.email",
    "user.useconfigonly",
    "init.defaultbranch",
    "push.default",
    "push.autosetupremote",
    "push.followtags",
    "pull.rebase",
    "pull.ff",
    "fetch.prune",
    "fetch.prunetags",
    "fetch.writecommitgraph",
    "fetch.recursesubmodules",
    "fetch.fsckobjects",
    "fetch.parallel",
    "submodule.*.url",
    "submodule.*.active",
    "maintenance.auto",
    "maintenance.strategy",
    "lfs.repositoryformatversion",
    "index.version",
];

/// Keys allowed for a credentialed `git` run only (ADR-0181). Git reads none
/// of them, but `gh` takes the repository it contacts from this one.
const GIT_ONLY_KEYS: &[&str] = &["remote.*.gh-resolved"];

/// Sections whose every key is allowed: they set display or repository
/// format only.
const ALLOWED_SECTIONS: [&str; 5] = ["extensions", "color", "advice", "gui", "feature"];

/// Why a repository's configuration refuses a credentialed run. The text
/// reaches a model; it names a configuration key, never a path or value.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
#[error("{0}")]
pub struct ConfigRefusal(String);

impl ConfigRefusal {
    /// The refusal text.
    pub fn text(&self) -> &str {
        &self.0
    }
}

/// What a credentialed run is about to do, for the parts of the check that
/// differ: a `gh` run also refuses remotes on another host than
/// `github.com`, because `gh` picks the host it sends `GH_TOKEN` to from
/// them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Purpose {
    /// A credentialed `git` run.
    Git,
    /// A credentialed `gh` run.
    Gh,
}

/// Check the configuration of every repository Git could use for a run in
/// `working_directory` (see the module documentation). `roots` are the
/// folders a Git folder may lie in: the workspace and every granted folder.
/// A working folder in no repository passes.
///
/// # Errors
///
/// [`ConfigRefusal`] naming the first refused key, or why a file could not
/// be checked.
pub fn check_repository(
    working_directory: &Path,
    workspace: &Path,
    roots: &[PathBuf],
    purpose: Purpose,
) -> Result<(), ConfigRefusal> {
    let inside = |path: &Path| roots.iter().any(|root| path.starts_with(root));
    for git_folder in git_folders(working_directory, workspace)? {
        if !inside(&git_folder) {
            return Err(refusal(
                "the repository's Git folder lies outside the workspace and its granted folders",
            ));
        }
        let mut files = vec![
            git_folder.join("config"),
            git_folder.join("config.worktree"),
        ];
        if let Some(common) = common_folder(&git_folder)? {
            if !inside(&common) {
                return Err(refusal(
                    "the repository's common Git folder lies outside the workspace and its granted folders",
                ));
            }
            files.push(common.join("config"));
        }
        for file in files {
            check_file(&file, purpose)?;
        }
    }
    Ok(())
}

fn refusal(text: impl Into<String>) -> ConfigRefusal {
    ConfigRefusal(text.into())
}

/// Every folder Git could take as the Git folder of a run in `start`,
/// searching upwards and stopping at `workspace`: each `.git` folder, valid
/// or not, and each folder that could be a bare repository, up to a `.git`
/// file, which ends Git's search and is followed to the folder it names.
fn git_folders(start: &Path, workspace: &Path) -> Result<Vec<PathBuf>, ConfigRefusal> {
    let mut folders = Vec::new();
    for folder in start.ancestors() {
        if !folder.starts_with(workspace) {
            break;
        }
        let candidate = folder.join(".git");
        if let Ok(metadata) = fs::symlink_metadata(&candidate) {
            if metadata.file_type().is_symlink() {
                return Err(refusal("the repository's .git is a link"));
            }
            if !metadata.is_dir() {
                // Git uses the folder a `.git` file names, or stops with an
                // error; it never looks further up.
                folders.push(git_file_target(folder, &candidate)?);
                return Ok(folders);
            }
            // Git skips a `.git` folder it does not accept, so check this
            // one and keep looking.
            folders.push(canonical(&candidate)?);
        }
        if may_be_git_folder(folder) {
            folders.push(canonical(folder)?);
        }
    }
    Ok(folders)
}

/// The folder a `.git` file in `folder` names.
fn git_file_target(folder: &Path, file: &Path) -> Result<PathBuf, ConfigRefusal> {
    let text = read_small(file)?;
    let named = text
        .lines()
        .next()
        .and_then(|line| line.strip_prefix("gitdir:"))
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .ok_or_else(|| refusal("the repository's .git file does not name a Git folder"))?;
    canonical(&folder.join(named))
}

/// Whether Git could accept `folder` itself as a Git folder. Git requires a
/// valid `HEAD`, and `objects` and `refs` either there or in the folder that
/// `commondir` names; a folder holding `HEAD` and any of the three may be
/// one. Erring towards "may be" only adds a file to check.
fn may_be_git_folder(folder: &Path) -> bool {
    let present = |name: &str| fs::symlink_metadata(folder.join(name)).is_ok();
    present("HEAD") && (present("objects") || present("refs") || present("commondir"))
}

/// The common folder a linked worktree's Git folder names, if any.
fn common_folder(git_folder: &Path) -> Result<Option<PathBuf>, ConfigRefusal> {
    let file = git_folder.join("commondir");
    if fs::symlink_metadata(&file).is_err() {
        return Ok(None);
    }
    let text = read_small(&file)?;
    let named = text.lines().next().map(str::trim).unwrap_or_default();
    if named.is_empty() {
        return Err(refusal("the repository's commondir file is empty"));
    }
    canonical(&git_folder.join(named)).map(Some)
}

fn canonical(path: &Path) -> Result<PathBuf, ConfigRefusal> {
    let resolved = fs::canonicalize(path)
        .map_err(|_| refusal("the repository's Git folder could not be resolved"))?;
    crate::run::native_form(resolved)
        .map_err(|_| refusal("the repository's Git folder is not on a local drive"))
}

/// Read a small text file the repository controls.
fn read_small(path: &Path) -> Result<String, ConfigRefusal> {
    let bytes =
        read_bounded(path)?.ok_or_else(|| refusal("a repository file could not be read"))?;
    String::from_utf8(bytes).map_err(|_| refusal("a repository file is not UTF-8 text"))
}

/// The bytes of `path`, `None` when it does not exist.
fn read_bounded(path: &Path) -> Result<Option<Vec<u8>>, ConfigRefusal> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(refusal("the repository's configuration could not be read")),
    };
    if !metadata.is_file() {
        return Err(refusal(
            "the repository's configuration is not a regular file",
        ));
    }
    if metadata.len() > MAX_CONFIG_BYTES {
        return Err(refusal(
            "the repository's configuration is too large to check",
        ));
    }
    fs::read(path)
        .map(Some)
        .map_err(|_| refusal("the repository's configuration could not be read"))
}

/// Check one configuration file, if it exists.
fn check_file(path: &Path, purpose: Purpose) -> Result<(), ConfigRefusal> {
    let Some(bytes) = read_bounded(path)? else {
        return Ok(());
    };
    check_text(&bytes, purpose)
}

/// Check the bytes of one configuration file.
pub fn check_text(bytes: &[u8], purpose: Purpose) -> Result<(), ConfigRefusal> {
    let file = gix::config::File::from_bytes_no_includes(
        bytes,
        gix::config::file::Metadata::api(),
        gix::config::file::init::Options::default(),
    )
    .map_err(|_| refusal("the repository's configuration does not parse"))?;
    for section in file.sections() {
        let header = section.header();
        let name = header.name().to_string().to_ascii_lowercase();
        let subsection = header.subsection_name().map(ToString::to_string);
        for key in section.body().value_names() {
            let key = key.to_ascii_lowercase();
            if !allowed(&name, subsection.is_some(), &key, purpose) {
                return Err(refusal(format!(
                    "the repository's configuration sets {}, which a credentialed run does not allow",
                    shown(&name, &key)
                )));
            }
            if purpose == Purpose::Gh && name == "remote" && (key == "url" || key == "pushurl") {
                for value in section.body().values(&key) {
                    if !on_github(&value.to_string()) {
                        return Err(refusal(
                            "a remote of the repository is not on github.com, which a credentialed gh run reaches only",
                        ));
                    }
                }
            }
        }
    }
    Ok(())
}

/// Whether `section` (with or without a subsection) allows `key` for a run
/// of `purpose`.
fn allowed(section: &str, has_subsection: bool, key: &str, purpose: Purpose) -> bool {
    if ALLOWED_SECTIONS.contains(&section) {
        return true;
    }
    let git_only = match purpose {
        Purpose::Git => GIT_ONLY_KEYS,
        Purpose::Gh => &[],
    };
    ALLOWED_KEYS.iter().chain(git_only).any(|allowed| {
        let mut parts = allowed.split('.');
        let (Some(first), Some(second)) = (parts.next(), parts.next()) else {
            return false;
        };
        match parts.next() {
            Some(last) => has_subsection && first == section && second == "*" && last == key,
            None => !has_subsection && first == section && second == key,
        }
    })
}

/// A key as a refusal names it: the section and key name, which Git limits
/// to letters, digits, and `-`, never a subsection, which may hold a URL.
fn shown(section: &str, key: &str) -> String {
    let clean = |text: &str| -> String {
        text.chars()
            .filter(|character| character.is_ascii_alphanumeric() || *character == '-')
            .take(40)
            .collect()
    };
    format!("{}.{}", clean(section), clean(key))
}

/// Whether a remote address reaches `github.com`: an `https://`, `ssh://`,
/// or `git@github.com:` address on that host. A local path or anything else
/// does not.
fn on_github(address: &str) -> bool {
    let lower = address.trim().to_ascii_lowercase();
    if let Some(rest) = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("ssh://"))
    {
        let authority = rest.split('/').next().unwrap_or_default();
        let host = authority.rsplit('@').next().unwrap_or_default();
        return host == "github.com" || host == "github.com:443" || host == "github.com:22";
    }
    lower
        .split_once(':')
        .is_some_and(|(before, _)| before.rsplit('@').next() == Some("github.com"))
}

#[cfg(test)]
mod tests;
