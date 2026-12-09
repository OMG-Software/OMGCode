//! Linux owner, mode, and ACL checks.

use std::ffi::CString;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use super::ChangeScope;

/// The extended attribute that holds a POSIX access ACL.
const ACCESS_ACL: &[u8] = b"system.posix_acl_access\0";

pub(super) fn administrator_protected(path: &Path, _scope: ChangeScope) -> io::Result<bool> {
    if !path.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a trusted program path must be absolute",
        ));
    }
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a trusted program path must not pass through a symbolic link",
        ));
    }
    // The same rule serves both scopes: anyone else who can write a folder
    // can rename or replace the entries in it, unless the folder is sticky,
    // and a sticky folder that others can write is refused as well.
    let mode = metadata.mode();
    let others_write = mode & 0o002 != 0;
    let group_write = mode & 0o020 != 0 && metadata.gid() != 0;
    Ok(metadata.uid() == 0 && !others_write && !group_write && !has_access_acl(path)?)
}

/// Whether the object carries a POSIX access ACL, which could grant another
/// user write access that the mode bits do not show.
#[allow(unsafe_code)]
fn has_access_acl(path: &Path) -> io::Result<bool> {
    let native = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path holds a NUL byte"))?;
    // SAFETY: both strings are NUL-terminated and outlive the call; a null
    // buffer with a size of 0 asks only for the attribute's length.
    let size = unsafe {
        libc::lgetxattr(
            native.as_ptr(),
            ACCESS_ACL.as_ptr().cast(),
            std::ptr::null_mut(),
            0,
        )
    };
    if size >= 0 {
        return Ok(true);
    }
    let error = io::Error::last_os_error();
    match error.raw_os_error() {
        Some(libc::ENODATA | libc::ENOTSUP) => Ok(false),
        _ => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_owned_system_folders_are_protected() {
        assert!(
            administrator_protected(Path::new("/usr"), ChangeScope::Contents).expect("read /usr")
        );
    }

    #[test]
    fn a_folder_the_user_owns_is_not_protected() {
        let folder = tempfile::tempdir().expect("temporary folder");
        let protected = administrator_protected(folder.path(), ChangeScope::Contents)
            .expect("read the temporary folder");
        // A test run as root owns the folder too; it is still refused only
        // when another user could write it, which a fresh folder prevents.
        if running_as_root() {
            return;
        }
        assert!(!protected);
    }

    #[test]
    fn world_writable_folders_are_not_protected() {
        assert!(
            !administrator_protected(Path::new("/tmp"), ChangeScope::Entry).expect("read /tmp")
        );
    }

    #[test]
    fn a_link_is_refused() {
        let folder = tempfile::tempdir().expect("temporary folder");
        let link = folder.path().join("link");
        std::os::unix::fs::symlink("/usr", &link).expect("link");
        assert!(administrator_protected(&link, ChangeScope::Entry).is_err());
    }

    #[test]
    fn a_relative_path_is_refused() {
        assert!(administrator_protected(Path::new("usr"), ChangeScope::Entry).is_err());
    }

    #[allow(unsafe_code)]
    fn running_as_root() -> bool {
        // SAFETY: `geteuid` has no preconditions.
        unsafe { libc::geteuid() == 0 }
    }
}
