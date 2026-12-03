//! The GitHub CLI, `gh` (ADR-0138).
//!
//! `gh` is one self-contained program that needs nothing beside it, so the
//! detector adds only the folder that holds it, as both a root and a `PATH`
//! entry; completing the candidate adds the system part, so a `gh` in
//! `/usr/bin` adds no root of its own. On Windows the folders are the
//! installer's `Program Files\GitHub CLI` and any `PATH` entry that holds
//! `gh.exe`, compared ignoring case. On Linux they are `/usr/bin`,
//! `/usr/local/bin`, and any `PATH` entry that holds `gh`. Each is followed
//! to the real folder of the file its `gh` resolves to, on Windows only when
//! `gh.exe` is a link, because the runner resolves the program before it
//! checks its folder against the roots; a link to a file of another name is
//! not proposed. A folder named `shims`,
//! such as Scoop's or asdf's, is skipped on both, before any link is
//! followed: its `gh` only starts a program elsewhere, which the profile
//! would not hold.
//!
//! Nothing is run, so there is no `gh --version` probe, and no installer
//! writes a version file; proposals have no version.
//!
//! Each proposal sets `GH_PROMPT_DISABLED=1` and `GH_NO_UPDATE_NOTIFIER=1`. A
//! confined run has no terminal to answer a prompt, and the update check is a
//! request to GitHub that an offline run cannot make. The profile records no
//! token, and discovery reads none of `gh`'s own configuration or sign-in.
//!
//! No confined acceptance run has been made with `gh`, so every proposal says
//! it is not qualified.

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

use super::{Candidate, DiscoveryHost, ProposalNote, ToolchainFamily, is_file, real_directory};
use crate::run::native_form;

/// The folder the GitHub CLI's Windows installer creates in `Program Files`.
const WINDOWS_FOLDER: &str = "GitHub CLI";

pub(super) fn detect(host: &DiscoveryHost) -> Vec<Candidate> {
    let program = host.exe("gh");
    let standard: Vec<PathBuf> = if host.is_windows() {
        host.program_files
            .iter()
            .map(|program_files| program_files.join(WINDOWS_FOLDER))
            .collect()
    } else {
        vec![host.under_root("usr/bin"), host.under_root("usr/local/bin")]
    };
    let found = standard
        .into_iter()
        .filter(|directory| real_directory(directory) && is_file(&directory.join(&program)))
        .chain(host.search_entries(&program));
    let mut folders: Vec<PathBuf> = Vec::new();
    for directory in found {
        // The folder as named, before a link is followed: a `gh` in a
        // `shims` folder that links elsewhere is still a shim.
        if is_shim_folder(&directory) {
            continue;
        }
        let Some(folder) = real_folder(host, &directory, &program) else {
            continue;
        };
        if is_shim_folder(&folder)
            || folders
                .iter()
                .any(|known| same_folder(host, known, &folder))
        {
            continue;
        }
        folders.push(folder);
    }
    folders.into_iter().map(candidate).collect()
}

/// The folder whose `program` the runner would start: the folder of the file
/// that `directory`'s `program` resolves to, because the runner resolves the
/// program and then requires its folder to lie in a root. A link such as
/// `/usr/local/bin/gh` to `/opt/gh/bin/gh` leads to `/opt/gh/bin`. On Windows
/// only a `program` that is a link is resolved, to its drive-letter form;
/// other folders are kept as found, as every detector keeps them there.
/// `None` when the resolved file has another name, since its folder holds no
/// `program` for the profile's `PATH` to find, or is not on a drive letter.
fn real_folder(host: &DiscoveryHost, directory: &Path, program: &str) -> Option<PathBuf> {
    let file = directory.join(program);
    if host.is_windows()
        && !fs::symlink_metadata(&file).is_ok_and(|metadata| metadata.file_type().is_symlink())
    {
        return Some(directory.to_path_buf());
    }
    let target = native_form(fs::canonicalize(&file).ok()?).ok()?;
    let named = target
        .file_name()
        .and_then(OsStr::to_str)
        .is_some_and(|name| {
            if host.is_windows() {
                name.eq_ignore_ascii_case(program)
            } else {
                name == program
            }
        });
    if !named {
        return None;
    }
    target.parent().map(Path::to_path_buf)
}

/// Whether two found folders are one. Windows paths ignore case, so there
/// the components are compared ignoring ASCII case, and a `PATH` entry typed
/// in another case or with a trailing separator adds no second proposal.
fn same_folder(host: &DiscoveryHost, left: &Path, right: &Path) -> bool {
    if !host.is_windows() {
        return left == right;
    }
    let folded = |path: &Path| -> Vec<String> {
        path.components()
            .map(|component| component.as_os_str().to_string_lossy().to_ascii_lowercase())
            .collect()
    };
    folded(left) == folded(right)
}

/// Whether `directory` is named `shims`, ignoring ASCII case.
fn is_shim_folder(directory: &Path) -> bool {
    directory
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("shims"))
}

/// A `gh` found in `directory`, which is both its root and its `PATH` entry.
fn candidate(directory: PathBuf) -> Candidate {
    let mut candidate = Candidate::new(ToolchainFamily::GithubCli, "gh", "");
    candidate.set_variable("GH_PROMPT_DISABLED", "1");
    candidate.set_variable("GH_NO_UPDATE_NOTIFIER", "1");
    candidate.note(ProposalNote::GithubOffline);
    candidate.roots.push(directory.clone());
    candidate.path_entries.push(directory);
    candidate
}
