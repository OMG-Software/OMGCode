use super::*;

/// A program in a folder the operator owns is refused, whatever its name,
/// because anyone running as the operator could replace it.
#[test]
fn a_program_in_a_folder_the_user_owns_is_refused() {
    let root = tempfile::tempdir().expect("root");
    let cmd = root.path().join("Git").join("cmd");
    std::fs::create_dir_all(&cmd).expect("cmd");
    let launcher = cmd.join(if cfg!(windows) { "git.exe" } else { "git" });
    std::fs::write(&launcher, b"not git").expect("launcher");
    assert!(check_git(&launcher, &[]).is_err());
    let gh = root
        .path()
        .join(if cfg!(windows) { "gh.exe" } else { "gh" });
    std::fs::write(&gh, b"not gh").expect("gh");
    let refused = check_gh(&gh, &[], None).expect_err("refused");
    assert!(!refused.text().contains(&*root.path().to_string_lossy()));
    assert!(check_credential_manager(&gh).is_err());
}

/// A stand-in `git` that prints `line` for `--version`.
fn reporting(directory: &Path, name: &str, line: &str) -> PathBuf {
    #[cfg(windows)]
    let path = {
        let path = directory.join(format!("{name}.cmd"));
        std::fs::write(&path, format!("@echo off\r\necho {line}\r\n")).expect("script");
        path
    };
    #[cfg(unix)]
    let path = {
        use std::os::unix::fs::PermissionsExt;
        let path = directory.join(name);
        std::fs::write(&path, format!("#!/bin/sh\necho '{line}'\n")).expect("script");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
            .expect("executable");
        path
    };
    path
}

/// A Git older than 2.31 ignores the `GIT_CONFIG_COUNT` hardening, so it is
/// refused, with a text that names the version and no path.
#[test]
fn a_git_older_than_2_31_is_refused() {
    let root = tempfile::tempdir().expect("root");
    let old = reporting(root.path(), "old", "git version 2.25.1");
    let refused = check_version(&old).expect_err("old");
    assert!(
        refused.text().contains("Git 2.25 is older than 2.31"),
        "{refused}"
    );
    assert!(!refused.text().contains(&*root.path().to_string_lossy()));
    for (name, line) in [
        ("oldest", "git version 2.31.0"),
        ("windows", "git version 2.56.1.windows.1"),
        ("next", "git version 3.0.0"),
    ] {
        let program = reporting(root.path(), name, line);
        assert_eq!(check_version(&program), Ok(()), "{line}");
    }
    let other = reporting(root.path(), "other", "not git");
    assert!(check_version(&other).is_err());
    assert!(check_version(&root.path().join("missing")).is_err());
}

#[test]
fn the_version_is_read_from_gits_first_line() {
    assert_eq!(git_version("git version 2.52.0.windows.1\n"), Some((2, 52)));
    assert_eq!(
        git_version("git version 2.39.5 (Apple Git-154)"),
        Some((2, 39))
    );
    assert_eq!(git_version("git version 2.53.0-rc1"), Some((2, 53)));
    assert_eq!(git_version("git version 2.30.9\nmore"), Some((2, 30)));
    assert_eq!(git_version("version 2.52"), None);
    assert_eq!(git_version("git version x.y"), None);
    assert_eq!(git_version("git version 2"), None);
    assert!((2, 30) < OLDEST_GIT && OLDEST_GIT <= (2, 31) && OLDEST_GIT < (3, 0));
}

#[test]
fn a_missing_program_is_refused() {
    let root = tempfile::tempdir().expect("root");
    assert!(check_git(&root.path().join("missing"), &[]).is_err());
}

/// A `PATH` folder the operator can change refuses the run, even with a
/// genuine program.
#[test]
fn a_writable_path_folder_is_refused() {
    let root = tempfile::tempdir().expect("root");
    let refused = check_path_entries(&[root.path().to_path_buf()]).expect_err("refused");
    assert!(refused.text().contains("PATH"), "{}", refused.text());
}

/// The real Git for Windows, `gh`, and GCM on this machine pass, when they
/// are installed in Program Files.
#[cfg(windows)]
#[test]
fn installed_git_gh_and_credential_manager_pass_where_present() {
    let program_files = std::env::var_os("ProgramFiles").map(PathBuf::from);
    let Some(program_files) = program_files else {
        return;
    };
    let git = program_files.join("Git").join("cmd").join("git.exe");
    if git.is_file() {
        let cmd = git.parent().expect("cmd").to_path_buf();
        assert_eq!(check_git(&git, std::slice::from_ref(&cmd)), Ok(()));
        let manager = WINDOWS_GIT_TREES
            .iter()
            .map(|tree| {
                program_files
                    .join("Git")
                    .join(tree)
                    .join("bin")
                    .join("git-credential-manager.exe")
            })
            .find(|manager| manager.is_file());
        if let Some(manager) = manager {
            // The refusal names the check and any publisher found.
            assert_eq!(check_credential_manager(&manager).map(drop), Ok(()));
            // GCM is not Git, so Git's publisher check refuses it.
            assert!(
                check_file(&Checked {
                    path: manager,
                    role: "test",
                    publishers: &[GIT_PUBLISHER],
                })
                .is_err()
            );
        }
    }
    let gh = program_files.join("GitHub CLI").join("gh.exe");
    if gh.is_file() {
        let folder = gh.parent().expect("folder").to_path_buf();
        let git = git.is_file().then_some(git.as_path());
        assert_eq!(check_gh(&gh, std::slice::from_ref(&folder), git), Ok(()));
    }
}

/// On Linux the distribution's `git` passes where its HTTPS transport is
/// installed beside it.
#[cfg(target_os = "linux")]
#[test]
fn the_distribution_git_passes_where_present() {
    let git = Path::new("/usr/bin/git");
    let transport = [
        "/usr/lib/git-core/git-remote-https",
        "/usr/libexec/git-core/git-remote-https",
    ]
    .iter()
    .any(|path| Path::new(path).is_file());
    if git.is_file() && transport {
        assert_eq!(check_git(git, &[PathBuf::from("/usr/bin")]), Ok(()));
    }
}
