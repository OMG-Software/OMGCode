//! The one extended attribute that checkpoint capture and replacement accept:
//! an SELinux label (ADR-0156).
//!
//! On an SELinux host the kernel reports `security.selinux` for every file on
//! a labelled mount, so refusing every extended attribute refused every file.
//! A label is accepted only when it is the file's sole extended attribute. ACLs,
//! capabilities, `user.*`, `trusted.*`, and every other name stay refused,
//! because nothing preserves them. A stage receives the target's exact label
//! bytes, and callers compare those bytes again before and after publication.
//! The label is read from, and written to, an already-open file only.

use std::ffi::CStr;
use std::fs::File;
use std::io;

use rustix::fs::{XattrFlags, fgetxattr, flistxattr, fsetxattr};
use rustix::io::Errno;

/// The extended attribute name that holds an SELinux label.
const LABEL_NAME: &CStr = c"security.selinux";
/// Exact `flistxattr` output when the label is the only extended attribute.
const LABEL_ONLY_LIST: &[u8] = b"security.selinux\0";
/// Name-list buffer: room for the label alone, so a longer list is refused.
const NAME_LIST_BYTES: usize = 64;
/// Longest label read or written. A context string is far shorter in practice.
const MAX_LABEL_BYTES: usize = 4096;

/// The extended attributes an open file carries, as replacement sees them.
#[derive(Debug, Eq, PartialEq)]
enum Names {
    /// No extended attribute.
    None,
    /// Exactly one attribute, `security.selinux`.
    LabelOnly,
    /// Anything else, which replacement cannot preserve.
    Other,
}

/// Classify one complete `flistxattr` result.
fn classify(list: &[u8]) -> Names {
    if list.is_empty() {
        Names::None
    } else if list == LABEL_ONLY_LIST {
        Names::LabelOnly
    } else {
        Names::Other
    }
}

/// Return the file's SELinux label, or `None` when it has no extended
/// attribute.
///
/// # Errors
///
/// `Unsupported` when the file has any other extended attribute, or an empty
/// or over-long label. A failed query is returned as its native error, so
/// publication does not continue on metadata it could not read.
pub(crate) fn supported_label(file: &File) -> io::Result<Option<Vec<u8>>> {
    let mut list = [0_u8; NAME_LIST_BYTES];
    let length = match flistxattr(file, &mut list[..]) {
        Ok(length) => length,
        // Longer than the label alone: some other attribute is present.
        Err(Errno::RANGE) => return Err(other_attributes()),
        Err(error) => return Err(error.into()),
    };
    let listed = list.get(..length).ok_or_else(other_attributes)?;
    match classify(listed) {
        Names::None => Ok(None),
        Names::LabelOnly => read_label(file).map(Some),
        Names::Other => Err(other_attributes()),
    }
}

/// Read the exact label bytes from an open file that lists one.
fn read_label(file: &File) -> io::Result<Vec<u8>> {
    let mut value = vec![0_u8; MAX_LABEL_BYTES];
    let length = match fgetxattr(file, LABEL_NAME, &mut value[..]) {
        Ok(length) => length,
        Err(Errno::RANGE) => {
            return Err(unsupported("the file's SELinux label is too long"));
        }
        Err(error) => return Err(error.into()),
    };
    if length == 0 {
        return Err(unsupported("the file's SELinux label is empty"));
    }
    value.truncate(length);
    Ok(value)
}

/// Give an open stage file the exact label `expected`, then read it back.
///
/// Nothing is written when the stage already carries that label, so a host
/// whose new files already match needs no relabel permission. `None` means
/// the target had no label: a stage that has one cannot drop it, so that is
/// refused rather than published with a label the target lacked.
///
/// # Errors
///
/// `Unsupported` when the label cannot be set (SELinux policy, or a kernel
/// with no SELinux that keeps labels on disk), when the stage has another
/// extended attribute, or when the stored label differs from `expected`.
pub(crate) fn apply_label(stage: &File, expected: Option<&[u8]>) -> io::Result<()> {
    let current = supported_label(stage)?;
    if current.as_deref() == expected {
        return Ok(());
    }
    let Some(label) = expected else {
        return Err(unsupported(
            "the stage has an SELinux label that the target does not",
        ));
    };
    fsetxattr(stage, LABEL_NAME, label, XattrFlags::empty()).map_err(|error| {
        io::Error::new(
            io::ErrorKind::Unsupported,
            format!("the stage cannot carry the target's SELinux label: {error}"),
        )
    })?;
    if supported_label(stage)?.as_deref() != Some(label) {
        return Err(unsupported(
            "the stage's SELinux label differs from the target's after it was set",
        ));
    }
    Ok(())
}

fn other_attributes() -> io::Error {
    unsupported("the file has extended attributes other than an SELinux label")
}

fn unsupported(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};

    #[test]
    fn only_an_empty_list_or_the_label_alone_is_accepted() {
        assert_eq!(classify(b""), Names::None);
        assert_eq!(classify(b"security.selinux\0"), Names::LabelOnly);
        assert_eq!(classify(b"user.test\0"), Names::Other);
        assert_eq!(classify(b"security.selinux\0user.test\0"), Names::Other);
        assert_eq!(classify(b"user.test\0security.selinux\0"), Names::Other);
        assert_eq!(
            classify(b"security.selinux\0system.posix_acl_access\0"),
            Names::Other
        );
        assert_eq!(classify(b"security.capability\0"), Names::Other);
        assert_eq!(classify(b"security.selinux"), Names::Other);
        assert_eq!(classify(b"security.selinuxx\0"), Names::Other);
    }

    #[test]
    fn a_user_attribute_is_refused_beside_any_label() {
        let directory = tempfile::tempdir().expect("directory");
        let path = directory.path().join("file");
        fs::write(&path, b"bytes").expect("file");
        rustix::fs::setxattr(&path, "user.test", b"x", XattrFlags::empty())
            .expect("user attribute fixture");
        let error = supported_label(&File::open(&path).expect("open")).expect_err("refused");
        assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    }

    /// A POSIX access ACL with one named-user entry for UID 0 (version 2,
    /// then little-endian tag, permission, and ID fields per entry).
    fn named_user_acl() -> Vec<u8> {
        let mut acl = Vec::from(2_u32.to_le_bytes());
        for (tag, permission, id) in [
            (0x01_u16, 6_u16, u32::MAX),
            (0x02, 4, 0),
            (0x04, 4, u32::MAX),
            (0x10, 4, u32::MAX),
            (0x20, 0, u32::MAX),
        ] {
            acl.extend_from_slice(&tag.to_le_bytes());
            acl.extend_from_slice(&permission.to_le_bytes());
            acl.extend_from_slice(&id.to_le_bytes());
        }
        acl
    }

    /// A file carrying `acl` in a fresh directory under `parent`, or `None`
    /// when that filesystem has no POSIX ACLs (a ZFS dataset with
    /// `acltype=off`) or the directory cannot be created there.
    fn acl_fixture(parent: &Path, acl: &[u8]) -> Option<(tempfile::TempDir, PathBuf)> {
        let directory = tempfile::Builder::new()
            .prefix("omgcode-acl-")
            .tempdir_in(parent)
            .ok()?;
        let path = directory.path().join("file");
        fs::write(&path, b"bytes").expect("file");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).expect("mode");
        match rustix::fs::setxattr(&path, "system.posix_acl_access", acl, XattrFlags::empty()) {
            Ok(()) => Some((directory, path)),
            Err(Errno::OPNOTSUPP) => None,
            Err(error) => panic!("access ACL fixture on {}: {error}", parent.display()),
        }
    }

    #[test]
    fn an_access_acl_is_refused_beside_any_label() {
        let acl = named_user_acl();
        // The temporary directory first. The CI ZFS cell's dataset has POSIX
        // ACLs off, so try tmpfs there instead.
        let fixture = acl_fixture(&std::env::temp_dir(), &acl)
            .or_else(|| acl_fixture(Path::new("/dev/shm"), &acl));
        let Some((_directory, path)) = fixture else {
            // The name-list classification test still covers this case.
            eprintln!("skipped: neither the temporary directory nor /dev/shm accepts an ACL");
            return;
        };
        let error = supported_label(&File::open(&path).expect("open")).expect_err("refused");
        assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    }
}
