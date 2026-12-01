//! Resolve a path to its final form without the Windows mount manager.
//!
//! `std::fs::canonicalize` on Windows asks `GetFinalPathNameByHandleW` for a
//! drive-letter path, which queries the mount manager. Inside an AppContainer
//! on Windows Server 2025 that query fails, so a confined process cannot
//! canonicalize even a folder it was granted (ADR-0133).

use std::io;
use std::path::{Path, PathBuf};

/// Resolve `path` to an absolute path that names the same object with every
/// link followed and, on Windows, with long names in their stored letter case.
///
/// On Unix this is `std::fs::canonicalize`. On Windows the path must start
/// with a drive letter; the result is the verbatim `\\?\X:` form that
/// `canonicalize` returns, built from the opened object's normalized name
/// below its volume root and the drive letter of `path`. The result is opened
/// again and must have the same volume and file identity, so a path whose
/// links lead to another volume fails rather than naming another object.
///
/// # Errors
///
/// The I/O error of a failed open or query, or [`io::ErrorKind::Unsupported`]
/// for a Windows path without a drive letter, and
/// [`io::ErrorKind::InvalidData`] when the result names another object.
pub fn resolve_path(path: &Path) -> io::Result<PathBuf> {
    resolve_path_impl(path)
}

#[cfg(not(windows))]
fn resolve_path_impl(path: &Path) -> io::Result<PathBuf> {
    std::fs::canonicalize(path)
}

#[cfg(windows)]
fn resolve_path_impl(path: &Path) -> io::Result<PathBuf> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use std::path::{Component, Prefix};

    use crate::broker::windows::query_identity;
    use crate::broker::windows::replacement::normalized_name;

    let absolute = std::path::absolute(path)?;
    let letter = match absolute.components().next() {
        Some(Component::Prefix(prefix)) => match prefix.kind() {
            Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => letter,
            _ => return Err(no_drive_letter()),
        },
        _ => return Err(no_drive_letter()),
    };
    let target = open_followed(&absolute)?;
    let name = normalized_name(&target)?;
    if name.first() != Some(&u16::from(b'\\')) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "the normalized name does not start at the volume root",
        ));
    }
    let mut text = OsString::from(format!(r"\\?\{}:", char::from(letter.to_ascii_uppercase())));
    text.push(OsString::from_wide(&name));
    let resolved = PathBuf::from(text);
    let expected = query_identity(&target)?;
    let found = query_identity(&open_followed(&resolved)?)?;
    if found.VolumeSerialNumber != expected.VolumeSerialNumber
        || found.FileId.Identifier != expected.FileId.Identifier
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "the path resolves to another volume",
        ));
    }
    Ok(resolved)
}

/// Open a file or folder with no access rights, following links, as
/// `canonicalize` does.
#[cfg(windows)]
fn open_followed(path: &Path) -> io::Result<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };

    std::fs::OpenOptions::new()
        .access_mode(0)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
}

#[cfg(windows)]
fn no_drive_letter() -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        "only a path with a drive letter can be resolved",
    )
}

#[cfg(test)]
mod tests {
    use super::resolve_path;
    use std::fs;

    /// The result matches `canonicalize` where that works, for a folder, a
    /// file, and a path with a parent component.
    #[test]
    fn resolution_matches_canonicalize() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let folder = directory.path().join("Folder");
        fs::create_dir(&folder).expect("folder");
        let file = folder.join("File.txt");
        fs::write(&file, b"x").expect("file");
        for path in [
            directory.path().to_path_buf(),
            folder.clone(),
            file.clone(),
            folder.join("..").join("Folder").join("File.txt"),
        ] {
            assert_eq!(
                resolve_path(&path).expect("resolve"),
                fs::canonicalize(&path).expect("canonicalize"),
                "{}",
                path.display()
            );
        }
    }

    /// A missing path fails as `canonicalize` does.
    #[test]
    fn a_missing_path_is_not_found() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let error = resolve_path(&directory.path().join("missing")).expect_err("missing");
        assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
    }

    /// On Windows, letter case and a link in the path are resolved: a
    /// junction resolves to its target.
    #[cfg(windows)]
    #[test]
    fn case_and_a_junction_are_resolved() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let target = directory.path().join("Target");
        fs::create_dir(&target).expect("target");
        let upper = directory
            .path()
            .join("TARGET")
            .to_string_lossy()
            .into_owned();
        assert_eq!(
            resolve_path(std::path::Path::new(&upper)).expect("resolve"),
            fs::canonicalize(&target).expect("canonicalize")
        );
        let link = directory.path().join("link");
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&target)
            .output()
            .expect("mklink");
        assert!(status.status.success(), "{status:?}");
        assert_eq!(
            resolve_path(&link).expect("resolve"),
            fs::canonicalize(&target).expect("canonicalize")
        );
    }
}
