use std::ffi::{OsStr, OsString};
use std::fs::{File, Metadata, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use rustix::fs::{
    AtFlags, Dir, Mode, OFlags, ResolveFlags, StatxAttributes, StatxFlags, mkdirat, open, openat2,
    renameat, statat, statx, unlinkat,
};
use rustix::io::Errno;

use crate::{DirectoryIdentity, directory_identity};

mod attributes;
pub(crate) use attributes::LinuxFilesystem;
mod selinux_label;
pub(crate) use selinux_label::{apply_label, supported_label};

/// Check privacy on the opened file before returning its device/inode identity.
/// This never reopens a path or takes ownership from the caller.
pub(super) fn file_identity(file: &File) -> io::Result<super::PrivateFileIdentity> {
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.nlink() != 1 || !private_mode(&metadata, 0o600) {
        return Err(invalid(
            "private file type, links, ownership, or mode is invalid",
        ));
    }
    Ok(super::PrivateFileIdentity {
        volume: metadata.dev(),
        file_id: u128::from(metadata.ino()).to_le_bytes(),
    })
}

/// Validate supported replacement metadata on the same retained file handle.
///
/// An SELinux label is the only extended attribute allowed (ADR-0156). It is
/// not part of [`super::StageMetadata`]; the replacement backend compares the
/// label bytes itself.
pub(super) fn stage_metadata(file: &File) -> io::Result<super::StageMetadata> {
    let metadata = file.metadata()?;
    if !metadata.is_file()
        || metadata.nlink() != 1
        || metadata.uid() != rustix::process::geteuid().as_raw()
        || metadata.mode() & 0o7000 != 0
    {
        return Err(invalid(
            "replacement stage has unsupported type or metadata",
        ));
    }
    match supported_label(file) {
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::Unsupported => {
            return Err(invalid(
                "replacement stage has unsupported type or metadata",
            ));
        }
        Err(error) => return Err(error),
    }
    validate_replacement_attributes(file)?;
    Ok(super::StageMetadata {
        identity: super::PrivateFileIdentity {
            volume: metadata.dev(),
            file_id: u128::from(metadata.ino()).to_le_bytes(),
        },
        security: super::NativeSecurity::Unix {
            owner: metadata.uid(),
            group: metadata.gid(),
            mode: metadata.mode() & 0o777,
        },
    })
}

pub(crate) fn validate_replacement_attributes(file: &File) -> io::Result<()> {
    let status = statx(file, "", AtFlags::EMPTY_PATH, StatxFlags::ALL)?;
    let known = StatxAttributes::COMPRESSED
        | StatxAttributes::IMMUTABLE
        | StatxAttributes::APPEND
        | StatxAttributes::NODUMP
        | StatxAttributes::ENCRYPTED
        | StatxAttributes::AUTOMOUNT
        | StatxAttributes::MOUNT_ROOT
        | StatxAttributes::VERITY
        | StatxAttributes::DAX;
    if !status.stx_attributes.is_empty() || !(status.stx_attributes_mask & !known).is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "file has unsupported statx attributes",
        ));
    }
    attributes::validate_file_attributes(file)
}

/// A retained private directory. Owned handles close on drop.
///
/// The caller must compare the root identity with its trusted registration and
/// own any required writer lock. Same-user hostile mutation is not isolated.
pub struct PrivateDirectory {
    file: File,
}

impl PrivateDirectory {
    /// Open an existing absolute root without traversing any symbolic link.
    /// Mounts are allowed while selecting this trusted root. Children refuse
    /// mount crossings. The root must belong to the effective UID with mode0700.
    pub fn open(path: &Path) -> io::Result<Self> {
        if !path.is_absolute() {
            return Err(invalid("private root must be absolute"));
        }
        let slash = open(
            "/",
            OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
        )?;
        let relative = path
            .strip_prefix("/")
            .map_err(|_| invalid("private root must be absolute"))?;
        let relative = if relative.as_os_str().is_empty() {
            Path::new(".")
        } else {
            relative
        };
        let file = native_open(
            &slash,
            relative,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
            root_flags(),
        )?;
        let directory = Self { file };
        directory.validate()?;
        Ok(directory)
    }

    /// Exclusively create `name` as a new private root inside `parent`.
    ///
    /// `parent` is opened without traversing a symbolic link and must have
    /// `parent_identity`. The child is created with mode 0700, must belong to
    /// the effective UID, and must stay on the parent's mount. The parent is
    /// synced. An existing entry fails with `AlreadyExists`; nothing is
    /// replaced, retried, or removed.
    pub fn create_in(
        parent: &Path,
        parent_identity: DirectoryIdentity,
        name: &OsStr,
    ) -> io::Result<Self> {
        validate_name(name)?;
        let parent = Self::open_unchecked(parent)?;
        if directory_identity(&parent)? != parent_identity {
            return Err(invalid("parent directory differs from its registration"));
        }
        mkdirat(&parent, name, Mode::RUSR | Mode::WUSR | Mode::XUSR)?;
        let file = native_open(
            &parent,
            Path::new(name),
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
            child_flags(),
        )?;
        let directory = Self { file };
        if directory.validate()?.dev() != parent.metadata()?.dev() {
            return Err(invalid("private directory changed filesystem"));
        }
        parent.sync_all()?;
        Ok(directory)
    }

    /// Open an absolute directory like [`Self::open`] without the privacy
    /// check, for a parent that is not itself private.
    fn open_unchecked(path: &Path) -> io::Result<File> {
        let relative = path
            .strip_prefix("/")
            .map_err(|_| invalid("private root must be absolute"))?;
        let relative = if relative.as_os_str().is_empty() {
            Path::new(".")
        } else {
            relative
        };
        let slash = open(
            "/",
            OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
        )?;
        native_open(
            &slash,
            relative,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
            root_flags(),
        )
    }

    /// Require the effective-user owner and exact mode 0700 that
    /// [`Self::create_in`] applies. Every open already checks this on Linux.
    pub fn require_owner_only(&self) -> io::Result<()> {
        self.validate().map(|_| ())
    }

    /// Return the opened directory identity after rechecking privacy.
    pub fn identity(&self) -> io::Result<DirectoryIdentity> {
        self.validate()?;
        directory_identity(&self.file)
    }
    /// Return native creation time. Unavailable metadata is an error.
    pub fn created(&self) -> io::Result<SystemTime> {
        self.validate()?.created()
    }

    /// Open one existing private child directory. No ambient reopen is used.
    pub fn open_dir(&self, name: &OsStr) -> io::Result<Self> {
        validate_name(name)?;
        let parent = self.validate()?;
        let file = native_open(
            &self.file,
            Path::new(name),
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
            child_flags(),
        )?;
        let directory = Self { file };
        if directory.validate()?.dev() != parent.dev() {
            return Err(invalid("private directory changed filesystem"));
        }
        Ok(directory)
    }

    /// Exclusively create one private directory and sync its parent entry.
    /// Any error may leave an entry. Nothing is retried or deleted.
    pub fn create_dir(&self, name: &OsStr) -> io::Result<Self> {
        validate_name(name)?;
        self.validate()?;
        mkdirat(&self.file, name, Mode::RUSR | Mode::WUSR | Mode::XUSR)?;
        let directory = self.open_dir(name)?;
        self.sync()?;
        Ok(directory)
    }

    /// Open a pinned regular single-link private file. Ownership and mode0600
    /// are checked before procfs reopens its exact inode. The caller owns the
    /// returned file and must bound reads/writes and retain any required lock.
    pub fn open_file(&self, name: &OsStr, writable: bool) -> io::Result<File> {
        self.open_file_with(name, writable, || Ok(()))
    }

    /// Pin and validate before the test hook, then reopen that inode through procfs.
    /// A substituted pathname cannot select the data source after pinning.
    fn open_file_with(
        &self,
        name: &OsStr,
        writable: bool,
        after_pin: impl FnOnce() -> io::Result<()>,
    ) -> io::Result<File> {
        validate_name(name)?;
        let parent = self.validate()?;
        let pinned = native_open(
            &self.file,
            Path::new(name),
            OFlags::PATH | OFlags::CLOEXEC,
            Mode::empty(),
            child_flags(),
        )?;
        let initial = validate_file(&pinned, parent.dev())?;
        after_pin()?;
        // Only this retained descriptor supplies the generated procfs path.
        // The process feature supplies a safe effective-UID check, not execution.
        let descriptor_path = PathBuf::from(format!("/proc/self/fd/{}", pinned.as_raw_fd()));
        let reopened = OpenOptions::new()
            .read(true)
            .write(writable)
            .open(descriptor_path)?;
        let checked = validate_file(&reopened, parent.dev())?;
        if initial.dev() != checked.dev() || initial.ino() != checked.ino() {
            return Err(invalid("private file identity changed during reopen"));
        }
        Ok(reopened)
    }

    /// Exclusively create a private regular file and sync its parent entry.
    /// The returned file is empty; the caller must write and sync its contents.
    /// Any error may leave an entry. There is no retry or cleanup.
    pub fn create_file(&self, name: &OsStr) -> io::Result<File> {
        validate_name(name)?;
        let parent = self.validate()?;
        let file = native_open(
            &self.file,
            Path::new(name),
            OFlags::RDWR | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
            child_flags(),
        )?;
        validate_file(&file, parent.dev())?;
        self.sync()?;
        Ok(file)
    }

    /// Observe whether one name exists without following its final link.
    /// This observation does not validate or authorize a later open.
    pub fn exists(&self, name: &OsStr) -> io::Result<bool> {
        validate_name(name)?;
        self.validate()?;
        match statat(&self.file, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(_) => Ok(true),
            Err(Errno::NOENT) => Ok(false),
            Err(error) => Err(error.into()),
        }
    }

    /// Enumerate at most limit (1..=128) native names. Overflow is an error,
    /// never a successful truncated inventory. No child object is followed.
    pub fn names(&self, limit: usize) -> io::Result<Vec<OsString>> {
        if !(1..=128).contains(&limit) {
            return Err(invalid("invalid private inventory bound"));
        }
        self.validate()?;
        let mut iterator = Dir::read_from(&self.file)?;
        let mut names = Vec::new();
        while let Some(entry) = iterator.read() {
            let entry = entry?;
            let bytes = entry.file_name().to_bytes();
            if bytes == b"." || bytes == b".." {
                continue;
            }
            if names.len() == limit || bytes.len() > 255 {
                return Err(invalid("private inventory exceeds bound"));
            }
            names.push(OsStr::from_bytes(bytes).to_os_string());
        }
        Ok(names)
    }

    /// Synchronize this actual directory. Unsupported sync is an error.
    pub fn sync(&self) -> io::Result<()> {
        self.validate()?;
        self.file.sync_all()
    }

    /// Open the fixed replacement-stage name without creating or following it.
    pub fn open_stage(&self) -> io::Result<File> {
        let parent = self.validate()?;
        let pinned = native_open(
            &self.file,
            Path::new("stage"),
            OFlags::PATH | OFlags::CLOEXEC,
            Mode::empty(),
            child_flags(),
        )?;
        let initial = pinned.metadata()?;
        if !initial.is_file() || initial.nlink() != 1 || initial.dev() != parent.dev() {
            return Err(invalid(
                "replacement stage is not a local regular single-link file",
            ));
        }
        let descriptor_path = PathBuf::from(format!("/proc/self/fd/{}", pinned.as_raw_fd()));
        let reopened = OpenOptions::new().read(true).open(descriptor_path)?;
        let before = file_identity_snapshot(&pinned)?;
        let after = file_identity_snapshot(&reopened)?;
        if before != after {
            return Err(invalid("replacement stage changed during reopen"));
        }
        super::stage_metadata(&reopened)?;
        Ok(reopened)
    }

    /// Remove one regular single-link file in this directory without following
    /// a link. The caller syncs this directory afterwards.
    ///
    /// The name is pinned and checked before `unlinkat`, then the pinned inode
    /// must have no remaining link. A same-user substitution between the check
    /// and the unlink is reported as an error, not prevented. Nothing is retried.
    pub fn remove_file(&self, name: &OsStr) -> io::Result<()> {
        validate_name(name)?;
        let parent = self.validate()?;
        let pinned = native_open(
            &self.file,
            Path::new(name),
            OFlags::PATH | OFlags::CLOEXEC,
            Mode::empty(),
            child_flags(),
        )?;
        let metadata = pinned.metadata()?;
        if !metadata.is_file() || metadata.nlink() != 1 || metadata.dev() != parent.dev() {
            return Err(invalid(
                "private entry to remove is not a local regular single-link file",
            ));
        }
        unlinkat(&self.file, name, AtFlags::empty())?;
        if pinned.metadata()?.nlink() != 0 {
            return Err(invalid("removed name did not refer to the checked file"));
        }
        Ok(())
    }

    /// Atomically replace one existing private file with another in this
    /// directory without following a link.
    ///
    /// Both names are pinned and must be private regular single-link files on
    /// this filesystem. One `renameat` replaces `target`. Afterwards `target`
    /// must name the pinned source inode and the pinned old target must have
    /// no link. A same-user substitution between the checks and the rename is
    /// reported as an error, not prevented. Nothing is retried; the caller
    /// syncs this directory afterwards.
    pub fn replace_file(&self, source: &OsStr, target: &OsStr) -> io::Result<()> {
        validate_name(source)?;
        validate_name(target)?;
        if source == target {
            return Err(invalid("replacement needs two different names"));
        }
        let parent = self.validate()?;
        let pinned_source = self.pin(source)?;
        let expected = validate_file(&pinned_source, parent.dev())?;
        let pinned_target = self.pin(target)?;
        validate_file(&pinned_target, parent.dev())?;
        renameat(&self.file, source, &self.file, target)?;
        let published = self.pin(target)?.metadata()?;
        if published.dev() != expected.dev()
            || published.ino() != expected.ino()
            || pinned_target.metadata()?.nlink() != 0
        {
            return Err(invalid("replaced name does not refer to the source"));
        }
        Ok(())
    }

    /// Pin one child name with `O_PATH` without following a link or mount.
    fn pin(&self, name: &OsStr) -> io::Result<File> {
        native_open(
            &self.file,
            Path::new(name),
            OFlags::PATH | OFlags::CLOEXEC,
            Mode::empty(),
            child_flags(),
        )
    }

    /// Remove one empty private child directory. A nonempty directory fails;
    /// this never removes contents. The caller syncs this directory afterwards.
    pub fn remove_dir(&self, name: &OsStr) -> io::Result<()> {
        validate_name(name)?;
        self.validate()?;
        let child = self.open_dir(name)?;
        unlinkat(&self.file, name, AtFlags::REMOVEDIR)?;
        if child.file.metadata()?.nlink() != 0 {
            return Err(invalid(
                "removed name did not refer to the checked directory",
            ));
        }
        Ok(())
    }

    /// Borrow the retained native directory handle inside the platform crate.
    pub(crate) fn native_file(&self) -> &File {
        &self.file
    }

    /// Recheck this retained directory's type and effective-user-only mode.
    fn validate(&self) -> io::Result<Metadata> {
        let metadata = self.file.metadata()?;
        if !metadata.is_dir() || !private_mode(&metadata, 0o700) {
            return Err(invalid("private directory ownership or mode is invalid"));
        }
        Ok(metadata)
    }
}

fn file_identity_snapshot(file: &File) -> io::Result<(u64, u64, u64)> {
    let metadata = file.metadata()?;
    Ok((metadata.dev(), metadata.ino(), metadata.nlink()))
}

/// Exact permission and ownership checks also reject special mode bits.
fn private_mode(metadata: &Metadata, mode: u32) -> bool {
    // Safe rustix process metadata is used only to read the current effective UID.
    metadata.uid() == rustix::process::geteuid().as_raw() && metadata.mode() & 0o7777 == mode
}

/// Refuse nonregular, linked, foreign-device, or nonprivate opened files.
fn validate_file(file: &File, device: u64) -> io::Result<Metadata> {
    let metadata = file.metadata()?;
    if !metadata.is_file()
        || metadata.nlink() != 1
        || metadata.dev() != device
        || !private_mode(&metadata, 0o600)
    {
        return Err(invalid(
            "private file type, links, ownership, mode, or filesystem is invalid",
        ));
    }
    Ok(metadata)
}

/// Accept exactly one bounded native child name, without traversal or NUL.
fn validate_name(name: &OsStr) -> io::Result<()> {
    let bytes = name.as_bytes();
    if bytes.is_empty()
        || bytes.len() > 255
        || bytes == b"."
        || bytes == b".."
        || bytes.contains(&b'/')
        || bytes.contains(&0)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "private operation requires one native entry name",
        ));
    }
    Ok(())
}

fn root_flags() -> ResolveFlags {
    ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_MAGICLINKS
}
fn child_flags() -> ResolveFlags {
    root_flags() | ResolveFlags::NO_XDEV
}
/// Require the requested openat2 controls. Unsupported kernels or flags return
/// an explicit error; no weaker open is attempted.
fn native_open(
    parent: &impl rustix::fd::AsFd,
    path: &Path,
    flags: OFlags,
    mode: Mode,
    resolve: ResolveFlags,
) -> io::Result<File> {
    match openat2(parent, path, flags, mode, resolve) {
        Ok(descriptor) => Ok(File::from(descriptor)),
        Err(Errno::NOSYS | Errno::INVAL) => Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "private storage requires Linux openat2",
        )),
        Err(error) => Err(error.into()),
    }
}
fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::{Read, Write};
    use std::os::unix::fs::{PermissionsExt, symlink};

    fn private_root() -> tempfile::TempDir {
        let root = tempfile::Builder::new()
            .prefix("private-store-test-")
            .tempdir()
            .expect("fixture");
        fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700))
            .expect("private fixture root");
        root
    }

    fn private_file(path: &Path, contents: &[u8]) {
        fs::write(path, contents).expect("fixture file");
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).expect("private fixture");
    }

    #[test]
    fn private_entries_round_trip_with_exclusive_creation_and_real_sync() {
        let root = private_root();
        let directory = PrivateDirectory::open(root.path()).expect("private root");
        assert_eq!(
            directory.identity().expect("identity"),
            directory_identity(&File::open(root.path()).expect("root handle"))
                .expect("expected identity")
        );
        directory.created().expect("native creation metadata");
        assert!(!directory.exists(OsStr::new("entry")).expect("absence"));
        let child = directory
            .create_dir(OsStr::new("entry"))
            .expect("exclusive directory");
        let mut file = child
            .create_file(OsStr::new("original"))
            .expect("exclusive file");
        file.write_all(b"exact checkpoint bytes").expect("payload");
        file.sync_all().expect("payload sync");
        child.sync().expect("parent sync");
        assert!(child.create_file(OsStr::new("original")).is_err());
        assert!(directory.create_dir(OsStr::new("entry")).is_err());
        let mut bytes = Vec::new();
        child
            .open_file(OsStr::new("original"), false)
            .expect("private reopen")
            .read_to_end(&mut bytes)
            .expect("read");
        assert_eq!(bytes, b"exact checkpoint bytes");
        assert_eq!(
            directory.names(1).expect("one name"),
            vec![OsString::from("entry")]
        );
        assert_eq!(
            fs::metadata(root.path().join("entry"))
                .expect("directory mode")
                .mode()
                & 0o7777,
            0o700
        );
        assert_eq!(
            fs::metadata(root.path().join("entry/original"))
                .expect("file mode")
                .mode()
                & 0o7777,
            0o600
        );
    }

    #[test]
    fn non_private_modes_and_symlinked_roots_or_children_are_refused() {
        let parent = private_root();
        let root = parent.path().join("private");
        fs::create_dir(&root).expect("directory");
        fs::set_permissions(&root, fs::Permissions::from_mode(0o755)).expect("broad mode");
        assert!(PrivateDirectory::open(&root).is_err());
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).expect("private mode");
        let directory = PrivateDirectory::open(&root).expect("private root");
        let alias = parent.path().join("alias");
        symlink(&root, &alias).expect("root symlink");
        assert!(PrivateDirectory::open(&alias).is_err());
        symlink(parent.path(), root.join("escape")).expect("child symlink");
        assert!(directory.open_dir(OsStr::new("escape")).is_err());
        assert!(directory.open_file(OsStr::new("escape"), false).is_err());
        private_file(&root.join("file"), b"private");
        fs::set_permissions(root.join("file"), fs::Permissions::from_mode(0o644))
            .expect("broad file mode");
        assert!(directory.open_file(OsStr::new("file"), false).is_err());
        fs::set_permissions(&root, fs::Permissions::from_mode(0o755)).expect("widen retained root");
        assert!(
            directory
                .create_file(OsStr::new("must-not-create"))
                .is_err()
        );
        assert!(!root.join("must-not-create").exists());
    }

    #[test]
    fn linked_and_special_files_never_supply_data() {
        let root = private_root();
        let directory = PrivateDirectory::open(root.path()).expect("private root");
        private_file(&root.path().join("file"), b"private");
        fs::hard_link(root.path().join("file"), root.path().join("hard")).expect("hard link");
        assert!(directory.open_file(OsStr::new("file"), false).is_err());
        symlink("file", root.path().join("link")).expect("symlink");
        assert!(directory.open_file(OsStr::new("link"), false).is_err());
        rustix::fs::mkfifoat(&directory.file, "fifo", Mode::RUSR | Mode::WUSR).expect("FIFO");
        assert!(directory.open_file(OsStr::new("fifo"), false).is_err());
        assert!(
            directory
                .exists(OsStr::new("link"))
                .expect("nofollow existence observation")
        );
    }

    #[test]
    fn removal_is_single_entry_nonrecursive_and_refuses_links() {
        let root = private_root();
        let directory = PrivateDirectory::open(root.path()).expect("private root");
        let child = directory.create_dir(OsStr::new("entry")).expect("entry");
        private_file(&root.path().join("entry/original"), b"payload");
        // A stage keeps its source mode, so removal does not require mode 0600.
        fs::write(root.path().join("entry/stage"), b"stage").expect("stage fixture");
        fs::set_permissions(
            root.path().join("entry/stage"),
            fs::Permissions::from_mode(0o444),
        )
        .expect("read-only stage mode");

        let error = directory
            .remove_dir(OsStr::new("entry"))
            .expect_err("nonempty directory");
        assert_eq!(error.raw_os_error(), Some(Errno::NOTEMPTY.raw_os_error()));
        assert!(root.path().join("entry/original").exists());
        assert!(directory.remove_file(OsStr::new("entry")).is_err());

        child
            .remove_file(OsStr::new("stage"))
            .expect("remove stage");
        child
            .remove_file(OsStr::new("original"))
            .expect("remove payload");
        assert_eq!(
            child
                .remove_file(OsStr::new("original"))
                .expect_err("already removed")
                .kind(),
            io::ErrorKind::NotFound
        );
        drop(child);
        directory
            .remove_dir(OsStr::new("entry"))
            .expect("remove empty entry");
        assert!(!root.path().join("entry").exists());

        private_file(&root.path().join("file"), b"linked");
        fs::hard_link(root.path().join("file"), root.path().join("hard")).expect("hard link");
        assert!(directory.remove_file(OsStr::new("file")).is_err());
        assert!(root.path().join("file").exists());
        symlink("hard", root.path().join("link")).expect("symlink");
        assert!(directory.remove_file(OsStr::new("link")).is_err());
        assert!(fs::symlink_metadata(root.path().join("link")).is_ok());
        assert!(directory.remove_file(OsStr::new("../escape")).is_err());
    }

    #[test]
    fn replacement_swaps_one_private_file_and_refuses_links() {
        let root = private_root();
        let directory = PrivateDirectory::open(root.path()).expect("private root");
        private_file(&root.path().join("ledger"), b"old");
        private_file(&root.path().join("candidate"), b"new");
        let source = fs::symlink_metadata(root.path().join("candidate")).expect("source");
        let held = directory
            .open_file(OsStr::new("ledger"), true)
            .expect("held target");

        directory
            .replace_file(OsStr::new("candidate"), OsStr::new("ledger"))
            .expect("replace");
        assert_eq!(fs::read(root.path().join("ledger")).expect("new"), b"new");
        assert!(!root.path().join("candidate").exists());
        assert_eq!(
            fs::symlink_metadata(root.path().join("ledger"))
                .expect("published")
                .ino(),
            source.ino()
        );
        // A retained handle keeps the replaced inode, now with no link.
        assert_eq!(held.metadata().expect("held").nlink(), 0);

        for (source, target) in [("missing", "ledger"), ("ledger", "missing")] {
            assert_eq!(
                directory
                    .replace_file(OsStr::new(source), OsStr::new(target))
                    .expect_err("missing name")
                    .kind(),
                io::ErrorKind::NotFound
            );
        }
        assert!(
            directory
                .replace_file(OsStr::new("ledger"), OsStr::new("ledger"))
                .is_err()
        );
        private_file(&root.path().join("linked"), b"linked");
        fs::hard_link(root.path().join("linked"), root.path().join("alias")).expect("hard link");
        assert!(
            directory
                .replace_file(OsStr::new("linked"), OsStr::new("ledger"))
                .is_err()
        );
        symlink("ledger", root.path().join("link")).expect("symlink");
        assert!(
            directory
                .replace_file(OsStr::new("link"), OsStr::new("ledger"))
                .is_err()
        );
        assert!(
            directory
                .replace_file(OsStr::new("ledger"), OsStr::new("link"))
                .is_err()
        );
        private_file(&root.path().join("shared"), b"shared");
        fs::set_permissions(
            root.path().join("shared"),
            fs::Permissions::from_mode(0o644),
        )
        .expect("shared mode");
        assert!(
            directory
                .replace_file(OsStr::new("shared"), OsStr::new("ledger"))
                .is_err()
        );
        assert!(
            directory
                .replace_file(OsStr::new("../escape"), OsStr::new("ledger"))
                .is_err()
        );
        assert_eq!(fs::read(root.path().join("ledger")).expect("kept"), b"new");
        assert!(fs::symlink_metadata(root.path().join("link")).is_ok());
        assert!(root.path().join("linked").exists());
    }

    #[test]
    fn pinned_reopen_does_not_read_a_substituted_path() {
        let root = private_root();
        let directory = PrivateDirectory::open(root.path()).expect("private root");
        private_file(&root.path().join("file"), b"captured");
        let mut file = directory
            .open_file_with(OsStr::new("file"), false, || {
                fs::rename(root.path().join("file"), root.path().join("saved"))?;
                private_file(&root.path().join("file"), b"substitution");
                Ok(())
            })
            .expect("pinned inode");
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).expect("read pinned");
        assert_eq!(bytes, b"captured");
        assert_eq!(
            fs::read(root.path().join("file")).expect("replacement"),
            b"substitution"
        );
    }

    #[test]
    fn private_file_identity_uses_the_same_handle_and_distinguishes_files() {
        let root = private_root();
        let directory = PrivateDirectory::open(root.path()).expect("private root");
        let first = directory
            .create_file(OsStr::new("first"))
            .expect("first file");
        let second = directory
            .create_file(OsStr::new("second"))
            .expect("second file");
        let identity = super::file_identity(&first).expect("first identity");
        assert_eq!(
            identity,
            super::file_identity(&first).expect("stable identity")
        );
        assert_ne!(
            identity,
            super::file_identity(&second).expect("distinct identity")
        );
        assert_eq!(
            identity.volume,
            first.metadata().expect("same handle metadata").dev()
        );
        assert_eq!(
            identity.file_id,
            u128::from(first.metadata().expect("same handle metadata").ino()).to_le_bytes()
        );
        assert!(super::file_identity(&directory.file).is_err());
        fs::hard_link(root.path().join("first"), root.path().join("alias")).expect("hard link");
        assert!(super::file_identity(&first).is_err());
    }

    #[test]
    fn invalid_names_and_inventory_overflow_fail_instead_of_truncating() {
        let root = private_root();
        let directory = PrivateDirectory::open(root.path()).expect("private root");
        for name in [
            "",
            ".",
            "..",
            "../escape",
            "nested/name",
            "/absolute",
            "nul\0",
        ] {
            assert!(directory.create_file(OsStr::new(name)).is_err(), "{name:?}");
            assert!(directory.open_dir(OsStr::new(name)).is_err());
        }
        directory.create_file(OsStr::new("one")).expect("first");
        directory.create_file(OsStr::new("two")).expect("second");
        assert!(directory.names(1).is_err());
        assert!(directory.names(0).is_err());
        assert!(directory.names(129).is_err());
        assert_eq!(
            directory
                .names(2)
                .expect("complete bounded inventory")
                .len(),
            2
        );
    }
    #[test]
    fn given_an_ordinary_parent_when_creating_in_it_then_the_folder_is_private_and_exclusive() {
        let temporary = tempfile::tempdir().expect("ordinary parent");
        let parent = temporary.path();
        fs::set_permissions(parent, fs::Permissions::from_mode(0o755)).expect("ordinary mode");
        let identity = directory_identity(&File::open(parent).expect("parent")).expect("identity");
        let name = OsStr::new(".OMGCode");

        let created = PrivateDirectory::create_in(parent, identity, name).expect("create folder");
        let metadata = fs::metadata(parent.join(name)).expect("folder metadata");
        assert_eq!(metadata.permissions().mode() & 0o7777, 0o700);
        assert_eq!(
            created.identity().expect("created identity"),
            directory_identity(&File::open(parent.join(name)).expect("reopen"))
                .expect("reopened identity")
        );
        drop(created);
        PrivateDirectory::open(&parent.join(name)).expect("reopen as a private root");

        let error = PrivateDirectory::create_in(parent, identity, name)
            .err()
            .expect("an existing folder is never replaced");
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);

        let other = parent.join("other");
        fs::create_dir(&other).expect("other parent");
        let error = PrivateDirectory::create_in(&other, identity, name)
            .err()
            .expect("a different parent is refused");
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(!other.join(name).exists());
    }
}
