//! The GitHub CLI, `gh` (ADR-0138).
//!
//! `gh` is one self-contained program that needs nothing beside it, so the
//! detector adds only the folder that holds it, as both a root and a `PATH`
//! entry; completing the candidate adds the system part, so a `gh` in
//! `/usr/bin` adds no root of its own. On Windows the folders are the
//! installer's `Program Files\GitHub CLI` and any `PATH` entry that holds
//! `gh.exe`. On Linux they are `/usr/bin`, `/usr/local/bin`, and the real
//! folder of a `gh` on the operator's `PATH`; a linked `gh` in a standard
//! folder is followed to its target's folder too, because the runner resolves
//! the program before it checks its folder against the roots. A folder named
//! `shims`, such as Scoop's or asdf's, is skipped on both: its `gh` only
//! starts a program elsewhere, which the profile would not hold.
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

use std::fs;
use std::path::{Path, PathBuf};

use super::{
    Candidate, DiscoveryHost, ProposalNote, ToolchainFamily, program_directories, push_unique,
};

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
    let mut folders = Vec::new();
    for directory in program_directories(host, standard, &program) {
        if let Some(folder) = real_folder(host, directory, &program)
            && !is_shim_folder(&folder)
        {
            push_unique(&mut folders, folder);
        }
    }
    folders.into_iter().map(candidate).collect()
}

/// The folder that holds the file `directory`'s `program` is. On Linux a
/// `program` that is a link, such as `/usr/local/bin/gh` to
/// `/opt/gh/bin/gh`, leads to its target's folder, because the runner
/// resolves the program and then requires its folder to lie in a root.
/// `None` when the target has another name, since its folder would hold no
/// `program` for the profile's `PATH` to find. `PATH` folders arrive resolved
/// already, and Windows folders are kept as found, as `PATH` folders are there.
fn real_folder(host: &DiscoveryHost, directory: PathBuf, program: &str) -> Option<PathBuf> {
    let file = directory.join(program);
    let linked =
        fs::symlink_metadata(&file).is_ok_and(|metadata| metadata.file_type().is_symlink());
    if host.is_windows() || !linked {
        return Some(directory);
    }
    let target = fs::canonicalize(&file).ok()?;
    if !target.file_name().is_some_and(|name| name == program) {
        return None;
    }
    target.parent().map(Path::to_path_buf)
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
