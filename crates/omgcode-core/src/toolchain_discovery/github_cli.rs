//! The GitHub CLI, `gh` (ADR-0138).
//!
//! `gh` is one self-contained program that needs nothing beside it, so a
//! proposal roots only the folder that holds it and puts that folder on
//! `PATH`. On Windows the folders are the installer's `Program Files\GitHub
//! CLI` and any `PATH` entry that holds `gh.exe`. On Linux they are
//! `/usr/bin`, `/usr/local/bin`, and the real folder of a `gh` on the
//! operator's `PATH`. A folder named `shims`, such as Scoop's or asdf's, is
//! skipped on both: its `gh` only starts a program elsewhere, which the
//! profile would not hold.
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

use std::path::{Path, PathBuf};

use super::{Candidate, DiscoveryHost, ProposalNote, ToolchainFamily, program_directories};

/// The folder the GitHub CLI's Windows installer creates in `Program Files`.
const WINDOWS_FOLDER: &str = "GitHub CLI";

pub(super) fn detect(host: &DiscoveryHost) -> Vec<Candidate> {
    let standard: Vec<PathBuf> = if host.is_windows() {
        host.program_files
            .iter()
            .map(|program_files| program_files.join(WINDOWS_FOLDER))
            .collect()
    } else {
        vec![host.under_root("usr/bin"), host.under_root("usr/local/bin")]
    };
    program_directories(host, standard, &host.exe("gh"))
        .into_iter()
        .filter(|directory| !is_shim_folder(directory))
        .map(candidate)
        .collect()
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
