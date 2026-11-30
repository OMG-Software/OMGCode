//! Git installations (ADR-0122).
//!
//! On Windows an installation is a folder whose `cmd\git.exe` is Git's
//! launcher: Git for Windows in `Program Files\Git` or the per-user
//! `AppData\Local\Programs\Git`, and any other folder of that layout that a
//! `PATH` entry leads to, such as the `cmd`, `bin`, or `mingw64\bin` folder of
//! a Scoop install, MinGit, or the Git inside GitHub Desktop. The proposal
//! roots the whole installation, because `git.exe` finds its helpers, its
//! templates, and its `etc\gitconfig` relative to itself, and puts only `cmd`
//! on `PATH`, as Git's own installer does by default.
//!
//! On Linux an installation is the parent of the folder that holds `git`:
//! `/usr`, `/usr/local`, and the real folder of a `git` on the operator's
//! `PATH`. The proposal puts the folder where `git` was found on `PATH`, which
//! need not be called `bin`, and roots its parent.
//!
//! The version, on Windows only, is the first `Git for Windows vX.Y.Z`
//! heading in the installer's `ReleaseNotes.html`, read as a bounded text
//! file. Nothing is run, so there is no `git --version` probe.
//!
//! Each proposal sets `GIT_TERMINAL_PROMPT=0`. A confined run has no terminal,
//! so Git's own prompt for a credential on a terminal could only wait for an
//! answer that nothing can give. The variable turns off that prompt and no more:
//! a credential helper or an askpass program that Git is configured with still
//! runs.
//!
//! No confined acceptance run has been made with Git, so every proposal says
//! it is not qualified.

use std::path::{Component, Path, PathBuf};

use super::{
    Candidate, DiscoveryHost, ProposalNote, ToolchainFamily, install_of, is_file, push_unique,
    read_text, real_directory,
};

/// The heading in `ReleaseNotes.html` that names the installed release.
const RELEASE_HEADING: &str = "Git for Windows v";

pub(super) fn detect(host: &DiscoveryHost) -> Vec<Candidate> {
    if host.is_windows() {
        windows(host)
    } else {
        linux(host)
    }
}

fn windows(host: &DiscoveryHost) -> Vec<Candidate> {
    let mut homes: Vec<PathBuf> = Vec::new();
    for program_files in &host.program_files {
        push_unique(&mut homes, program_files.join("Git"));
    }
    if let Some(local) = &host.local_app_data {
        push_unique(&mut homes, local.join("Programs").join("Git"));
    }
    for directory in host.search_directories("git.exe") {
        if let Some(home) = windows_home(&directory) {
            push_unique(&mut homes, home);
        }
    }
    homes
        .iter()
        .filter_map(|home| windows_candidate(home))
        .collect()
}

/// The installation a `PATH` directory that holds `git.exe` belongs to: the
/// directory itself or one of its two nearest ancestors, whichever holds
/// `cmd\git.exe` first. That covers `cmd`, `bin`, and `mingw64\bin`.
fn windows_home(directory: &Path) -> Option<PathBuf> {
    directory
        .ancestors()
        .take(3)
        .find(|home| {
            is_file(&home.join("cmd").join("git.exe"))
                && !home
                    .components()
                    .any(|component| matches!(component, Component::ParentDir))
        })
        .map(Path::to_path_buf)
}

fn windows_candidate(home: &Path) -> Option<Candidate> {
    let cmd = home.join("cmd");
    if !real_directory(home) || !is_file(&cmd.join("git.exe")) {
        return None;
    }
    let version = read_text(&home.join("ReleaseNotes.html"))
        .as_deref()
        .and_then(release_version);
    Some(candidate(version, home, cmd))
}

fn linux(host: &DiscoveryHost) -> Vec<Candidate> {
    let mut bins = vec![host.under_root("usr/bin"), host.under_root("usr/local/bin")];
    bins.extend(host.search_directories("git"));
    // Each installation is its prefix and the folder that holds `git`, kept
    // together: the folder is not always `<prefix>/bin`.
    let mut installs: Vec<(PathBuf, PathBuf)> = Vec::new();
    for bin in bins {
        if is_file(&bin.join("git"))
            && let Some(home) = install_of(&bin)
            && !installs.iter().any(|(_, known)| known == &bin)
        {
            installs.push((home, bin));
        }
    }
    installs
        .into_iter()
        .map(|(home, bin)| candidate(None, &home, bin))
        .collect()
}

/// A Git installation rooted at `home`, whose `git` is found in `path_entry`.
fn candidate(version: Option<String>, home: &Path, path_entry: PathBuf) -> Candidate {
    let mut candidate = Candidate::new(
        ToolchainFamily::Git,
        "git",
        version.clone().unwrap_or_default(),
    );
    candidate.version = version;
    candidate.set_variable("GIT_TERMINAL_PROMPT", "0");
    candidate.note(ProposalNote::GitRemotes);
    candidate.roots.push(home.to_path_buf());
    candidate.path_entries.push(path_entry);
    candidate
}

/// The version after the first [`RELEASE_HEADING`] in `text`: digits and dots
/// only, at most 32 characters, starting with a digit. It is display text from
/// a file on disk, so nothing else is taken from it.
fn release_version(text: &str) -> Option<String> {
    let start = text
        .find(RELEASE_HEADING)?
        .checked_add(RELEASE_HEADING.len())?;
    let version: String = text
        .get(start..)?
        .chars()
        .take_while(|character| character.is_ascii_digit() || *character == '.')
        .take(32)
        .collect();
    let version = version.trim_end_matches('.');
    version
        .starts_with(|character: char| character.is_ascii_digit())
        .then(|| version.to_owned())
}

#[cfg(test)]
mod tests {
    use super::release_version;

    #[test]
    fn the_version_is_the_digits_after_the_first_release_heading() {
        assert_eq!(
            release_version("<h1>Git for Windows v2.52.0 Release Notes</h1>"),
            Some("2.52.0".to_owned())
        );
        // A later heading, or a heading with a trailing dot, changes nothing.
        assert_eq!(
            release_version("Git for Windows v2.52.0.windows.1 and Git for Windows v2.50.0"),
            Some("2.52.0".to_owned())
        );
        assert_eq!(
            release_version("Git for Windows v2.52. is odd"),
            Some("2.52".to_owned())
        );
    }

    #[test]
    fn text_without_a_usable_heading_has_no_version() {
        for text in [
            "",
            "Git for Windows 2.48.1 introduced a regression",
            "Git for Windows v",
            "Git for Windows vNext",
            "Git for Windows v.5",
        ] {
            assert_eq!(release_version(text), None, "{text:?}");
        }
    }

    #[test]
    fn a_long_run_of_digits_is_cut() {
        let text = format!("Git for Windows v{}", "1".repeat(200));
        assert_eq!(
            release_version(&text).map(|version| version.len()),
            Some(32)
        );
    }
}
