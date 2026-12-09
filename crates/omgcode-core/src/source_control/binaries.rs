//! Which `git`, `gh`, and Git Credential Manager programs may handle a
//! source control token (ADR-0149, item 8).
//!
//! A program gets a token only when an administrator must have put it where
//! it is: every file that handles the token, its folder, and every folder
//! above it must be ones only administrators can change, and so must every
//! folder on the run's `PATH`. On Windows each program must also carry a valid
//! Authenticode signature from its pinned publisher. Many of Git for Windows'
//! DLLs are unsigned, so the folder check is what protects them. A `git` that
//! passes must then report version [`OLDEST_GIT`] or later.
//!
//! The refusal text reaches a model, so it names the program's role and the
//! publisher found, never a path.

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use omgcode_platform::binary_trust::{ChangeScope, administrator_protected};

/// Git for Windows' publisher.
pub const GIT_PUBLISHER: &str = "Johannes Schindelin";
/// The folders beside `cmd` where Git for Windows keeps its programs: `ucrt64`
/// on x64 since 2.56, `mingw64` on x64 before it, and `clangarm64` on Arm64.
pub const WINDOWS_GIT_TREES: [&str; 3] = ["ucrt64", "mingw64", "clangarm64"];
/// The GitHub CLI's publisher.
pub const GH_PUBLISHER: &str = "GitHub, Inc.";
/// The oldest Git that reads the command-scope configuration in
/// `GIT_CONFIG_COUNT`, which carries a credentialed run's hardening. An older
/// Git ignores those variables without a word, and would then run the
/// repository's hooks with the token in its environment.
pub const OLDEST_GIT: (u32, u32) = (2, 31);
/// How long `git --version` may take.
const VERSION_DEADLINE: Duration = Duration::from_secs(10);
/// The most of `git --version`'s output that is read.
const MAX_VERSION_BYTES: u64 = 256;
/// Git Credential Manager's publishers: GitHub, and Microsoft, which its
/// 2.7.0 release notes made responsible for its releases.
pub const GCM_PUBLISHERS: [&str; 2] = ["GitHub", "Microsoft Corporation"];

/// Why a program may not handle a token. The text names the program's role
/// and, for a signature, the publisher found; never a path.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
#[error("{0}")]
pub struct Untrusted(String);

impl Untrusted {
    fn new(text: impl Into<String>) -> Self {
        Self(text.into())
    }

    /// The refusal text.
    pub fn text(&self) -> &str {
        &self.0
    }
}

/// One file to check, with the role a refusal names and, on Windows, the
/// publishers one of which its signature must name.
struct Checked {
    path: PathBuf,
    role: &'static str,
    #[cfg_attr(not(windows), allow(dead_code))]
    publishers: &'static [&'static str],
}

/// Check the resolved `git` of a credentialed run: on Windows Git for
/// Windows' `cmd\git.exe` launcher, the `git.exe` it starts, and the HTTPS
/// transport that sends the token; on Linux `git` and its HTTPS transport.
/// Every folder on `path_entries` is checked too, and then Git's version.
///
/// # Errors
///
/// [`Untrusted`] naming the first check that failed.
pub fn check_git(program: &Path, path_entries: &[PathBuf]) -> Result<(), Untrusted> {
    for file in git_files(program)? {
        check_file(&file)?;
    }
    check_path_entries(path_entries)?;
    check_version(&canonical(program, "git")?)
}

/// Check the resolved `gh` of a credentialed run and every folder on
/// `path_entries`. `git` is the `git` that `gh` would find on that `PATH`,
/// which `gh` starts with the token in its environment, so it is checked as
/// [`check_git`] checks it.
///
/// # Errors
///
/// [`Untrusted`] naming the first check that failed.
pub fn check_gh(
    program: &Path,
    path_entries: &[PathBuf],
    git: Option<&Path>,
) -> Result<(), Untrusted> {
    let gh = canonical(program, "gh")?;
    check_file(&Checked {
        path: gh,
        role: "gh",
        publishers: &[GH_PUBLISHER],
    })?;
    if let Some(git) = git {
        for file in git_files(git)? {
            check_file(&file)?;
        }
    }
    check_path_entries(path_entries)?;
    match git {
        Some(git) => check_version(&canonical(git, "git")?),
        None => Ok(()),
    }
}

/// Refuse a Git older than [`OLDEST_GIT`]. Only a program that passed the
/// file checks reaches this, and it runs `program --version`, which reads
/// no repository, with an empty environment in the program's own folder.
fn check_version(program: &Path) -> Result<(), Untrusted> {
    let unread = || Untrusted::new("Git's version could not be read");
    let output = version_output(program).ok_or_else(unread)?;
    match git_version(&output) {
        Some(version) if version >= OLDEST_GIT => Ok(()),
        Some((major, minor)) => Err(Untrusted::new(format!(
            "Git {major}.{minor} is older than {}.{}, the first Git that reads the configuration \
             a credentialed run sets",
            OLDEST_GIT.0, OLDEST_GIT.1
        ))),
        None => Err(unread()),
    }
}

/// What `program --version` prints, or `None` when it fails, its output is
/// not text, or it runs past [`VERSION_DEADLINE`].
fn version_output(program: &Path) -> Option<String> {
    let mut command = Command::new(program);
    command
        .arg("--version")
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if let Some(folder) = program.parent() {
        command.current_dir(folder);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
        // Windows' own folder, which its system libraries expect.
        if let Some(root) = std::env::var_os("SystemRoot") {
            command.env("SystemRoot", root);
        }
    }
    let mut child = command.spawn().ok()?;
    let until = Instant::now() + VERSION_DEADLINE;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                // A child that already exited cannot be killed; waiting
                // reaps it.
                let _killed = child.kill();
                let _reaped = child.wait();
                return None;
            }
        }
    };
    let mut output = String::new();
    child
        .stdout
        .take()?
        .take(MAX_VERSION_BYTES)
        .read_to_string(&mut output)
        .ok()?;
    status.success().then_some(output)
}

/// The major and minor version in the first line Git prints, such as
/// `git version 2.52.0.windows.1`.
fn git_version(output: &str) -> Option<(u32, u32)> {
    let version = output.lines().next()?.trim().strip_prefix("git version ")?;
    let mut parts = version
        .split('.')
        .map(|part| part.split(|c: char| !c.is_ascii_digit()).next());
    let major = parts.next()??.parse().ok()?;
    let minor = parts.next()??.parse().ok()?;
    Some((major, minor))
}

/// Check a Git Credential Manager program before it is started.
///
/// # Errors
///
/// [`Untrusted`] naming the first check that failed.
pub fn check_credential_manager(program: &Path) -> Result<PathBuf, Untrusted> {
    let resolved = canonical(program, "Git Credential Manager")?;
    check_file(&Checked {
        path: resolved.clone(),
        role: "Git Credential Manager",
        publishers: &GCM_PUBLISHERS,
    })?;
    Ok(resolved)
}

/// The files of the Git installation that `program` starts.
#[cfg(windows)]
fn git_files(program: &Path) -> Result<Vec<Checked>, Untrusted> {
    let launcher = canonical(program, "git")?;
    let named = |path: &Path, name: &str| {
        path.file_name()
            .and_then(std::ffi::OsStr::to_str)
            .is_some_and(|file| file.eq_ignore_ascii_case(name))
    };
    let cmd = launcher.parent().filter(|folder| named(folder, "cmd"));
    let root = cmd.and_then(Path::parent);
    let (true, Some(root)) = (named(&launcher, "git.exe"), root) else {
        return Err(Untrusted::new(
            "a credentialed git run must start the git.exe in Git for Windows' cmd folder",
        ));
    };
    let mut files = vec![Checked {
        path: launcher.clone(),
        role: "Git's launcher",
        publishers: &[GIT_PUBLISHER],
    }];
    // Git for Windows on x64 keeps its programs in `ucrt64` since 2.56 and in
    // `mingw64` before, and on Arm64 in `clangarm64`. Every tree that holds a
    // `git.exe` is checked, so whichever the launcher starts was checked.
    for tree in WINDOWS_GIT_TREES {
        let tree = root.join(tree);
        let git = tree.join("bin").join("git.exe");
        if !git.is_file() {
            continue;
        }
        files.push(Checked {
            path: git,
            role: "Git",
            publishers: &[GIT_PUBLISHER],
        });
        files.push(Checked {
            path: tree
                .join("libexec")
                .join("git-core")
                .join("git-remote-https.exe"),
            role: "Git's HTTPS transport",
            publishers: &[GIT_PUBLISHER],
        });
    }
    if files.len() == 1 {
        return Err(Untrusted::new(
            "Git for Windows' program folder was not found beside its cmd folder",
        ));
    }
    Ok(files)
}

/// The files of the Git installation that `program` starts.
#[cfg(not(windows))]
fn git_files(program: &Path) -> Result<Vec<Checked>, Untrusted> {
    const TRANSPORT: &str = "Git's HTTPS transport";
    let git = canonical(program, "git")?;
    if git.file_name().and_then(std::ffi::OsStr::to_str) != Some("git") {
        return Err(Untrusted::new(
            "a credentialed git run must start a program named git",
        ));
    }
    let prefix = git
        .parent()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .ok_or_else(|| Untrusted::new("git's installation folder was not found"))?;
    let mut files = vec![Checked {
        path: git,
        role: "Git",
        publishers: &[GIT_PUBLISHER],
    }];
    // Debian keeps Git's helpers in `lib/git-core`, Fedora in `libexec`.
    // Debian's `git-remote-https` is a link to `git-remote-http`, so the file
    // that runs is checked, and so is the folder that holds the link, where
    // the link could otherwise be replaced.
    for folder in ["lib", "libexec"] {
        let holder = prefix.join(folder).join("git-core");
        let link = holder.join("git-remote-https");
        if !link.is_file() {
            continue;
        }
        check_folder(&canonical(&holder, TRANSPORT)?, TRANSPORT)?;
        files.push(Checked {
            path: canonical(&link, TRANSPORT)?,
            role: TRANSPORT,
            publishers: &[GIT_PUBLISHER],
        });
    }
    if files.len() == 1 {
        return Err(Untrusted::new(
            "Git's HTTPS transport was not found beside git",
        ));
    }
    Ok(files)
}

/// The absolute, link-free form of `program`, as the platform checks need
/// it: on Windows without the `\\?\` prefix that canonicalization adds.
fn canonical(program: &Path, role: &str) -> Result<PathBuf, Untrusted> {
    let resolved = std::fs::canonicalize(program)
        .map_err(|_| Untrusted::new(format!("{role} could not be resolved")))?;
    crate::run::native_form(resolved)
        .map_err(|_| Untrusted::new(format!("{role} is not on a local drive")))
}

/// Check one file: its signature on Windows, then the file, its folder, and
/// every folder above it.
fn check_file(file: &Checked) -> Result<(), Untrusted> {
    #[cfg(windows)]
    check_signature(file)?;
    protected(&file.path, ChangeScope::Contents, file.role)?;
    let folder = file
        .path
        .parent()
        .ok_or_else(|| Untrusted::new(format!("{} has no folder", file.role)))?;
    check_folder(folder, file.role)
}

/// Check a folder that holds code a run loads, and every folder above it.
fn check_folder(folder: &Path, role: &str) -> Result<(), Untrusted> {
    protected(folder, ChangeScope::Contents, role)?;
    for ancestor in folder.ancestors().skip(1) {
        protected(ancestor, ChangeScope::Entry, role)?;
    }
    Ok(())
}

#[cfg(windows)]
fn check_signature(file: &Checked) -> Result<(), Untrusted> {
    match omgcode_platform::binary_trust::authenticode_organization(&file.path) {
        Ok(Some(publisher)) if file.publishers.contains(&publisher.as_str()) => Ok(()),
        Ok(Some(publisher)) => Err(Untrusted::new(format!(
            "{} is signed by {}, not {}",
            file.role,
            bounded(&publisher),
            file.publishers.join(" or ")
        ))),
        Ok(None) => Err(Untrusted::new(format!(
            "{} has no valid signature from {}",
            file.role,
            file.publishers.join(" or ")
        ))),
        Err(_) => Err(Untrusted::new(format!(
            "the signature of {} could not be checked",
            file.role
        ))),
    }
}

/// A publisher name from a certificate, shortened and stripped of control
/// characters before it reaches a model.
#[cfg(windows)]
fn bounded(text: &str) -> String {
    text.chars()
        .filter(|character| !character.is_control())
        .take(64)
        .collect()
}

/// Check every folder on a credentialed run's `PATH`: a program the run
/// starts by name is found there.
fn check_path_entries(path_entries: &[PathBuf]) -> Result<(), Untrusted> {
    const ROLE: &str = "a folder on the run's PATH";
    for entry in path_entries {
        check_folder(&canonical(entry, ROLE)?, ROLE)?;
    }
    Ok(())
}

fn protected(path: &Path, scope: ChangeScope, role: &str) -> Result<(), Untrusted> {
    match administrator_protected(path, scope) {
        Ok(true) => Ok(()),
        Ok(false) => Err(Untrusted::new(format!(
            "{role} is in a folder that accounts other than administrators can change"
        ))),
        Err(_) => Err(Untrusted::new(format!(
            "the permissions of {role} or a folder above it could not be read"
        ))),
    }
}

#[cfg(test)]
mod tests;
