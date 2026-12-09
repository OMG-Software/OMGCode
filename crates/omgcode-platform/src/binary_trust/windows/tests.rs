use std::path::{Path, PathBuf};

use super::*;

fn system32() -> PathBuf {
    let root = std::env::var_os("SystemRoot").expect("SystemRoot is set");
    PathBuf::from(root).join("System32")
}

#[test]
fn system32_is_protected() {
    let folder = system32();
    assert!(administrator_protected(&folder, ChangeScope::Contents).expect("read System32"));
    assert!(administrator_protected(&folder, ChangeScope::Entry).expect("read System32"));
}

#[test]
fn a_folder_the_user_owns_is_not_protected() {
    let folder = tempfile::tempdir().expect("temporary folder");
    assert!(
        !administrator_protected(folder.path(), ChangeScope::Contents)
            .expect("read the temporary folder")
    );
}

#[test]
fn a_relative_path_is_refused() {
    assert!(administrator_protected(Path::new("Windows"), ChangeScope::Entry).is_err());
}

#[test]
fn an_unsigned_file_has_no_publisher() {
    let folder = tempfile::tempdir().expect("temporary folder");
    let file = folder.path().join("unsigned.exe");
    std::fs::write(&file, b"MZ not a real program").expect("write");
    assert_eq!(authenticode_organization(&file).expect("check"), None);
}

#[test]
fn the_test_program_itself_is_unsigned() {
    let program = std::env::current_exe().expect("test program");
    assert_eq!(authenticode_organization(&program).expect("check"), None);
}

/// Git for Windows, where the machine has it in its usual place: GitHub's
/// Windows runners and the development machine both do. Its launcher is
/// signed by its maintainer and its folder is protected.
#[test]
fn git_for_windows_is_signed_and_protected_where_installed() {
    let Some(program_files) = std::env::var_os("ProgramFiles") else {
        return;
    };
    let launcher = PathBuf::from(program_files).join(r"Git\cmd\git.exe");
    if !launcher.is_file() {
        return;
    }
    assert_eq!(
        authenticode_organization(&launcher)
            .expect("check")
            .as_deref(),
        Some("Johannes Schindelin")
    );
    let folder = launcher.parent().expect("cmd folder");
    assert!(administrator_protected(folder, ChangeScope::Contents).expect("read cmd"));
    for ancestor in folder.ancestors().skip(1) {
        assert!(
            administrator_protected(ancestor, ChangeScope::Entry).expect("read an ancestor"),
            "{} is not protected",
            ancestor.display()
        );
    }
}
