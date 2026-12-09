//! Checks that decide whether a program may be handed a credential
//! (ADR-0149).
//!
//! A credential is passed only to a program whose files nobody but an
//! administrator can change. On Windows that means an owner of `SYSTEM`,
//! `Administrators`, or `TrustedInstaller` and no access-control entry that
//! lets any other account, group, or package change the object. A file may
//! also be checked for an Authenticode signature from a pinned publisher. On
//! Linux it means an owner of `root` and no write permission for anyone else,
//! with no POSIX ACL. These checks read metadata only and run nothing.
//!
//! The answers describe the object when it was read. Because only an
//! administrator can change a protected object, a later change needs one.

use std::io;
use std::path::Path;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(windows)]
mod windows;

/// Which changes to an object would let someone swap the code a program runs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChangeScope {
    /// The object holds code that is loaded: a program, a library, or a folder
    /// that holds them. Writing it, adding an entry to it, deleting it, or
    /// changing its security would change that code.
    Contents,
    /// The object only leads to such code: a folder above it. Deleting or
    /// renaming the folder, deleting an entry in it, or changing its security
    /// would let someone put another folder in its place. Adding a new entry
    /// beside it would not, so that is allowed.
    Entry,
}

/// Whether only an administrator can change the object at `path` in the
/// ways `scope` names. `path` must be absolute and must not be, or pass
/// through, a link or reparse point; callers canonicalize first.
///
/// # Errors
///
/// Returns an error for a relative path, an object that cannot be opened or
/// whose security cannot be read, a reparse point or symbolic link, or a
/// platform without this check.
pub fn administrator_protected(path: &Path, scope: ChangeScope) -> io::Result<bool> {
    #[cfg(windows)]
    {
        windows::administrator_protected(path, scope)
    }
    #[cfg(target_os = "linux")]
    {
        linux::administrator_protected(path, scope)
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = (path, scope);
        Err(unsupported())
    }
}

/// The organization (`O=`) of the certificate that signed the file at `path`
/// with Authenticode, when the signature is valid and chains to a root this
/// machine trusts. `Ok(None)` means the file is unsigned or its signature is
/// not valid. Revocation is not checked, because that needs the network.
///
/// # Errors
///
/// Returns an error for a file that cannot be opened, a name that cannot be
/// read, or outside Windows.
pub fn authenticode_organization(path: &Path) -> io::Result<Option<String>> {
    #[cfg(windows)]
    {
        windows::authenticode_organization(path)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Err(unsupported())
    }
}

#[cfg(not(windows))]
fn unsupported() -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        "Authenticode signatures exist only on Windows",
    )
}
