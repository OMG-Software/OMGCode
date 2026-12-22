//! Configuration-time records for workspace directory identity.
//!
//! These records describe a selected directory. They are not access grants and
//! do not prove containment at the time a file is opened.

#[cfg(any(unix, windows))]
use std::fs::OpenOptions;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use omgcode_platform::process::CheckedFolder;
use serde::{Deserialize, Serialize};

use crate::session::NativePath;

const MAX_NATIVE_PATH_UNITS: usize = 32_768;
const MAX_ANCESTOR_DEPTH: usize = 256;

/// Persisted metadata for one selected workspace directory.
///
/// The path and identity are descriptive configuration. Callers must recheck
/// live identity at use time; this record does not authorize filesystem access.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DirectoryRecord {
    /// Canonical path encoded in native units for the current host.
    pub(crate) path: NativePath,
    /// Volume or filesystem identifier returned by the platform layer: the
    /// device number (`st_dev`) on Linux, the volume serial number on Windows.
    pub(crate) volume: u64,
    /// The filesystem identifier that survives a remount, where the platform
    /// reports one ([`omgcode_platform::stable_volume_key`]): Linux `f_fsid`.
    /// It lets a record outlive a reboot that changes a btrfs subvolume's
    /// device number (ADR-0170). Records written before 0.108.1 have none
    /// and are matched by `volume` alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) volume_key: Option<u64>,
    /// Stable 128-bit file identifier returned by the platform layer.
    pub(crate) file_id: [u8; 16],
    /// Whether the creation timestamp is before the Unix epoch.
    pub(crate) creation_pre_epoch: bool,
    /// Absolute creation-time seconds from the Unix epoch.
    pub(crate) creation_seconds: u64,
    /// Sub-second creation-time nanoseconds.
    pub(crate) creation_nanos: u32,
}

impl DirectoryRecord {
    /// The recorded path as display text: lossy, with control, invisible, and
    /// bidirectional formatting characters replaced by visible escapes (see
    /// [`crate::turn::display_safe_line`]). For people to read only; never an
    /// authorization key and never a path to reopen.
    pub(crate) fn display(&self) -> String {
        self.path.to_path_buf().map_or_else(
            |_| String::from("(path not representable on this system)"),
            |path| crate::turn::display_safe_line(&path.to_string_lossy()),
        )
    }

    /// The identity a handle opened now must have to be this directory, for
    /// the native checks that compare an opened handle with a record.
    ///
    /// That is the recorded identity, except that a record with a
    /// [`Self::volume_key`] whose directory is still at its recorded path on
    /// a filesystem with the same key, file identifier, and creation time,
    /// but under another device number, gets the live device number
    /// (ADR-0170). The caller's check of the opened handle still requires
    /// that device number and the recorded file identifier together, so a
    /// directory replaced after this call is refused there as before.
    ///
    /// A capture that fails, or a directory that is otherwise not the same,
    /// gives the recorded identity, so the caller's check behaves as it did
    /// before ADR-0170 and reports its own error: that identity can only be
    /// matched under the recorded device number.
    ///
    /// # Errors
    ///
    /// [`io::ErrorKind::InvalidData`] when the record has a key and the
    /// folder now at its path reports another one, whatever its device
    /// number: equal device numbers alone must not accept a folder that
    /// [`Self::is_current`] refuses.
    pub(crate) fn live_identity(&self) -> io::Result<omgcode_platform::DirectoryIdentity> {
        let recorded = omgcode_platform::DirectoryIdentity {
            volume: self.volume,
            file_id: self.file_id,
        };
        let Some(key) = self.volume_key else {
            return Ok(recorded);
        };
        let Ok(current) = self.live_path().and_then(|path| Self::capture(&path)) else {
            return Ok(recorded);
        };
        if current.volume_key.is_some_and(|live| live != key) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "the folder's filesystem changed since it was recorded",
            ));
        }
        Ok(
            if current.volume != self.volume && self.same_directory(&current) {
                omgcode_platform::DirectoryIdentity {
                    volume: current.volume,
                    file_id: self.file_id,
                }
            } else {
                recorded
            },
        )
    }

    /// Compare native creation time without relying on mutable child timestamps.
    pub(crate) fn matches_created(&self, created: SystemTime) -> bool {
        encode_system_time(created)
            == (
                self.creation_pre_epoch,
                self.creation_seconds,
                self.creation_nanos,
            )
    }

    /// The recorded creation time as a `SystemTime`, or an error when the
    /// record holds a value the host cannot represent.
    fn created(&self) -> io::Result<SystemTime> {
        let duration = Duration::new(self.creation_seconds, self.creation_nanos);
        let time = if self.creation_pre_epoch {
            UNIX_EPOCH.checked_sub(duration)
        } else {
            UNIX_EPOCH.checked_add(duration)
        };
        time.ok_or_else(|| invalid_input("recorded creation time is out of range"))
    }

    /// A sandbox entry that binds `path` to this record's identity and
    /// creation time, so a folder moved or recreated into the position
    /// since is refused (ADR-0135).
    pub(crate) fn checked_folder(&self, path: PathBuf) -> io::Result<CheckedFolder> {
        Ok(CheckedFolder {
            path,
            identity: self.live_identity()?,
            created: self.created()?,
        })
    }

    /// Capture canonical path, live directory identity, and creation time.
    ///
    /// This is for a trusted configuration selection. The result is not an
    /// access grant and must not replace checks on the object later opened.
    pub(crate) fn capture(path: &Path) -> io::Result<Self> {
        Self::capture_with_created(path, |metadata| metadata.created())
    }

    /// Capture a directory and preserve the original creation-time error.
    ///
    /// The reader is injected so tests can verify that unsupported creation
    /// metadata fails closed. This function has no modification-time fallback.
    fn capture_with_created(
        path: &Path,
        created: impl FnOnce(&fs::Metadata) -> io::Result<SystemTime>,
    ) -> io::Result<Self> {
        let canonical_path = fs::canonicalize(path)?;
        if !canonical_path.is_absolute() {
            return Err(invalid_input("canonical workspace path is not absolute"));
        }
        let file = open_directory(&canonical_path)?;
        let metadata = file.metadata()?;
        validate_directory_metadata(&metadata)?;
        let identity = omgcode_platform::directory_identity(&file)?;
        let volume_key = omgcode_platform::stable_volume_key(&file)?;
        let (creation_pre_epoch, creation_seconds, creation_nanos) =
            encode_system_time(created(&metadata)?);
        let path = NativePath::from_path(&canonical_path)
            .map_err(|_| invalid_input("workspace path cannot be encoded natively"))?;
        let record = Self {
            path,
            volume: identity.volume,
            volume_key,
            file_id: identity.file_id,
            creation_pre_epoch,
            creation_seconds,
            creation_nanos,
        };
        if !record.validate_shape() {
            return Err(invalid_input("workspace directory record is invalid"));
        }
        Ok(record)
    }

    /// Check persisted fields without touching the filesystem.
    ///
    /// Foreign native encodings are structurally valid for portable replay, but
    /// only the current host can convert one into a live path.
    pub(crate) fn validate_shape(&self) -> bool {
        if self.creation_nanos >= 1_000_000_000 {
            return false;
        }
        let units_valid = match &self.path {
            NativePath::UnixBytes(units) => {
                !units.is_empty() && units.len() <= MAX_NATIVE_PATH_UNITS && !units.contains(&0)
            }
            NativePath::WindowsUtf16(units) => {
                !units.is_empty() && units.len() <= MAX_NATIVE_PATH_UNITS && !units.contains(&0)
            }
        };
        if !units_valid {
            return false;
        }

        #[cfg(unix)]
        if let NativePath::UnixBytes(units) = &self.path {
            return units.first() == Some(&b'/');
        }
        #[cfg(windows)]
        if let NativePath::WindowsUtf16(units) = &self.path {
            use std::os::windows::ffi::OsStringExt;
            return PathBuf::from(std::ffi::OsString::from_wide(units)).is_absolute();
        }
        true
    }

    /// Decode a native path for this host and require an absolute path.
    pub(crate) fn live_path(&self) -> io::Result<PathBuf> {
        if !self.validate_shape() {
            return Err(invalid_input("workspace directory record is invalid"));
        }
        let path = self
            .path
            .to_path_buf()
            .map_err(|_| invalid_input("workspace path encoding does not match this host"))?;
        if !path.is_absolute() {
            return Err(invalid_input("workspace path is not absolute"));
        }
        Ok(path)
    }

    /// Re-capture the recorded path and compare its live identity and creation time.
    pub(crate) fn is_current(&self) -> io::Result<bool> {
        let path = self.live_path()?;
        match Self::capture(&path) {
            Ok(current) => Ok(self.same_directory(&current)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// Check whether `other` is this directory or one of its descendants.
    ///
    /// The method walks live directory handles by identity. It uses no string
    /// prefix check. The result is a configuration-time observation, not proof
    /// that later file access will remain contained.
    pub(crate) fn contains(&self, other: &Self) -> io::Result<bool> {
        if !self.is_current()? {
            return Ok(false);
        }
        self.is_above(other)
    }

    /// As [`Self::contains`], also when this directory is no longer at its
    /// recorded path: the walk up from `other` finds a moved directory by its
    /// identity, and never finds a deleted one.
    ///
    /// # Errors
    ///
    /// A directory on the way that cannot be opened or checked.
    pub(crate) fn is_above(&self, other: &Self) -> io::Result<bool> {
        if !other.is_current()? {
            return Ok(false);
        }
        let live = self.live_identity()?;
        let self_identity = (live.volume, live.file_id);
        let mut ancestor = other.live_path()?;

        for _ in 0..MAX_ANCESTOR_DEPTH {
            let file = open_directory(&ancestor)?;
            let metadata = file.metadata()?;
            validate_directory_metadata(&metadata)?;
            let identity = omgcode_platform::directory_identity(&file)?;
            if (identity.volume, identity.file_id) == self_identity {
                return Ok(true);
            }
            let Some(parent) = ancestor.parent() else {
                return Ok(false);
            };
            if parent == ancestor {
                return Ok(false);
            }
            ancestor = parent.to_path_buf();
        }
        Err(invalid_input("directory ancestor depth limit exceeded"))
    }

    /// Compare directory identity and creation time, not mutable child metadata.
    ///
    /// The volumes are the same when the device numbers are equal, unless
    /// both records carry a [`Self::volume_key`] and the keys differ. When
    /// both carry equal keys, the device numbers may differ if the recorded
    /// paths are equal too: a btrfs subvolume can come back from a reboot
    /// under another device number (ADR-0170), while two filesystems that
    /// report the same key, such as a cloned image, stay apart at different
    /// paths.
    pub(crate) fn same_directory(&self, other: &Self) -> bool {
        self.same_volume(other)
            && self.file_id == other.file_id
            && self.creation_pre_epoch == other.creation_pre_epoch
            && self.creation_seconds == other.creation_seconds
            && self.creation_nanos == other.creation_nanos
    }

    /// Whether two records lie on the same volume, by the rule
    /// [`Self::same_directory`] describes. Also used for a folder that must
    /// be on its parent's volume.
    ///
    /// Equal keys with equal device numbers need no equal path: at any one
    /// time a device number names one mounted filesystem, so a cloned image
    /// mounted beside its original has another one. Two paths with the same
    /// device, key, and file identifier are one folder reached twice, by a
    /// bind mount or a linked ancestor, and the overlap and duplicate checks
    /// rely on finding them equal.
    pub(crate) fn same_volume(&self, other: &Self) -> bool {
        match (self.volume_key, other.volume_key) {
            (Some(own), Some(theirs)) => {
                own == theirs && (self.volume == other.volume || self.path == other.path)
            }
            _ => self.volume == other.volume,
        }
    }
}

/// Store a time as a before-epoch flag plus the exact duration magnitude.
///
/// This preserves the `SystemTime` value reported by the host metadata API.
fn encode_system_time(value: SystemTime) -> (bool, u64, u32) {
    match value.duration_since(UNIX_EPOCH) {
        Ok(duration) => (false, duration.as_secs(), duration.subsec_nanos()),
        Err(error) => {
            let duration = error.duration();
            (true, duration.as_secs(), duration.subsec_nanos())
        }
    }
}

/// Open a directory without following its final link or blocking on special files.
pub(crate) fn open_directory(path: &Path) -> io::Result<File> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;

        OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(path)
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;

        // Win32 FILE_FLAG_BACKUP_SEMANTICS permits directory handles. Opening
        // the final reparse point itself lets the metadata check reject it.
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "directory handles are unsupported on this platform",
        ))
    }
}

/// Require an ordinary directory and reject a Windows reparse-point handle.
///
/// The check describes the opened object. It does not secure its parent path.
pub(crate) fn validate_directory_metadata(metadata: &fs::Metadata) -> io::Result<()> {
    if !metadata.is_dir() {
        return Err(invalid_input("workspace path is not a directory"));
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(invalid_input("workspace directory is a reparse point"));
        }
    }
    Ok(())
}

/// Build a consistent error for invalid directory metadata or path shape.
fn invalid_input(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn capture(path: &Path) -> DirectoryRecord {
        DirectoryRecord::capture(path).expect("directory record captured")
    }

    #[test]
    fn captured_record_round_trips_through_json() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let record = capture(directory.path());
        let encoded = serde_json::to_vec(&record).expect("record serializes");
        let decoded: DirectoryRecord =
            serde_json::from_slice(&encoded).expect("record deserializes");

        assert_eq!(decoded, record);
        assert!(decoded.validate_shape());
        assert_eq!(
            decoded.live_path().expect("native path decodes"),
            record.live_path().expect("path decodes")
        );
    }

    #[test]
    fn regular_files_are_rejected_as_workspace_directories() {
        let file = tempfile::NamedTempFile::new().expect("temporary file");

        let error = DirectoryRecord::capture(file.path()).expect_err("file is not a directory");

        assert!(matches!(
            error.kind(),
            io::ErrorKind::InvalidInput | io::ErrorKind::NotADirectory
        ));
    }

    #[test]
    fn unavailable_creation_time_propagates_without_fallback() {
        let directory = tempfile::tempdir().expect("temporary directory");

        let error = DirectoryRecord::capture_with_created(directory.path(), |_| {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "directory creation time unavailable",
            ))
        })
        .expect_err("capture must fail when creation time is unavailable");

        assert_eq!(error.kind(), io::ErrorKind::Unsupported);
        assert_eq!(error.to_string(), "directory creation time unavailable");
    }

    #[test]
    fn child_writes_do_not_change_directory_identity() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let record = capture(directory.path());

        fs::write(directory.path().join("child.txt"), b"content").expect("write child file");

        assert!(record.is_current().expect("identity check succeeds"));
    }

    #[test]
    fn containment_accepts_descendants_and_rejects_siblings() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let root = directory.path().join("root");
        let child = root.join("child");
        let sibling = directory.path().join("sibling");
        fs::create_dir_all(&child).expect("create child directory");
        fs::create_dir(&sibling).expect("create sibling directory");
        let root_record = capture(&root);
        let child_record = capture(&child);
        let sibling_record = capture(&sibling);

        assert!(
            root_record
                .contains(&child_record)
                .expect("containment walk succeeds")
        );
        assert!(
            !root_record
                .contains(&sibling_record)
                .expect("sibling walk succeeds")
        );
        assert!(
            root_record
                .contains(&root_record)
                .expect("self contains itself")
        );
    }

    #[test]
    fn replacement_at_the_same_path_is_not_current() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let selected = directory.path().join("workspace");
        let moved = directory.path().join("workspace-old");
        fs::create_dir(&selected).expect("create selected directory");
        let record = capture(&selected);
        fs::rename(&selected, &moved).expect("move original directory");
        fs::create_dir(&selected).expect("replace original path");

        assert!(
            !record
                .is_current()
                .expect("replacement identity check succeeds")
        );
    }

    /// A record of `path` whose device number differs from the live one, as
    /// after a reboot gives a btrfs subvolume another anonymous device.
    #[cfg(target_os = "linux")]
    fn captured_before_a_device_change(path: &Path) -> DirectoryRecord {
        let mut record = capture(path);
        record.volume = record.volume.wrapping_add(1);
        record
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_changed_device_number_on_the_same_filesystem_is_current() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let record = captured_before_a_device_change(directory.path());

        assert!(record.is_current().expect("identity check succeeds"));
        assert!(record.same_directory(&capture(directory.path())));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_changed_device_number_still_contains_its_descendants() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let child = directory.path().join("child");
        fs::create_dir(&child).expect("create child directory");
        let root = captured_before_a_device_change(directory.path());

        assert!(root.contains(&capture(&child)).expect("walk succeeds"));
        assert!(
            captured_before_a_device_change(&child)
                .contains(&capture(&child))
                .expect("walk succeeds")
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_changed_device_number_gives_the_live_device_to_native_checks() {
        use std::os::unix::fs::MetadataExt;

        let directory = tempfile::tempdir().expect("temporary directory");
        let record = captured_before_a_device_change(directory.path());
        let live = fs::metadata(directory.path()).expect("metadata").dev();

        let checked = record
            .checked_folder(directory.path().to_path_buf())
            .expect("checked folder");

        assert_eq!(checked.identity.volume, live);
        assert_eq!(checked.identity.file_id, record.file_id);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_linux_capture_records_the_filesystem_key() {
        use std::os::unix::fs::MetadataExt;

        let directory = tempfile::tempdir().expect("temporary directory");
        let record = capture(directory.path());

        assert!(
            record.volume_key.is_some(),
            "the test temporary folder's filesystem reports no f_fsid"
        );
        assert_eq!(
            record.volume,
            fs::metadata(directory.path()).expect("metadata").dev()
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_changed_device_number_under_another_filesystem_key_is_not_current() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let mut record = captured_before_a_device_change(directory.path());
        record.volume_key = record.volume_key.map(|key| key ^ 1);

        assert!(!record.is_current().expect("identity check succeeds"));
        let error = record.live_identity().expect_err("key changed");
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_changed_filesystem_key_under_the_same_device_number_is_refused() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let mut record = capture(directory.path());
        record.volume_key = record.volume_key.map(|key| key ^ 1);

        assert!(!record.is_current().expect("identity check succeeds"));
        let error = record.live_identity().expect_err("key changed");
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(
            record
                .checked_folder(directory.path().to_path_buf())
                .is_err()
        );
    }

    #[test]
    fn equal_filesystem_keys_need_the_same_path_when_device_numbers_differ() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let first = directory.path().join("first");
        let second = directory.path().join("second");
        fs::create_dir(&first).expect("first");
        fs::create_dir(&second).expect("second");
        let mut record = capture(&first);
        record.volume_key = Some(7);
        let mut clone = capture(&second);
        clone.volume_key = Some(7);
        clone.volume = record.volume.wrapping_add(1);
        clone.file_id = record.file_id;
        clone.creation_pre_epoch = record.creation_pre_epoch;
        clone.creation_seconds = record.creation_seconds;
        clone.creation_nanos = record.creation_nanos;

        assert!(!record.same_directory(&clone));
        clone.path = record.path.clone();
        assert!(record.same_directory(&clone));
    }

    #[test]
    fn different_filesystem_keys_differ_under_the_same_device_number() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let mut record = capture(directory.path());
        record.volume_key = Some(1);
        let mut other = record.clone();
        other.volume_key = Some(2);

        assert!(!record.same_directory(&other));
        other.volume_key = None;
        assert!(record.same_directory(&other));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_record_without_a_filesystem_key_still_needs_its_device_number() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let mut record = captured_before_a_device_change(directory.path());
        record.volume_key = None;

        assert!(!record.is_current().expect("identity check succeeds"));
        assert!(!record.same_directory(&capture(directory.path())));
        let identity = record.live_identity().expect("live identity");
        assert_eq!(identity.volume, record.volume);
    }

    #[test]
    fn a_record_written_before_filesystem_keys_still_reads() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let mut record = capture(directory.path());
        record.volume_key = None;
        let mut encoded = serde_json::to_value(&record).expect("record serializes");
        assert!(encoded.get("volume_key").is_none());

        let decoded: DirectoryRecord =
            serde_json::from_value(encoded.clone()).expect("record deserializes");
        assert_eq!(decoded, record);
        assert!(decoded.is_current().expect("identity check succeeds"));

        encoded["volume_key"] = serde_json::json!(7_u64);
        let keyed: DirectoryRecord = serde_json::from_value(encoded).expect("keyed record");
        assert_eq!(keyed.volume_key, Some(7));
    }

    #[cfg(unix)]
    #[test]
    fn symlink_alias_captures_the_canonical_directory() {
        use std::os::unix::fs::symlink;

        let directory = tempfile::tempdir().expect("temporary directory");
        let target = directory.path().join("target");
        let alias = directory.path().join("alias");
        fs::create_dir(&target).expect("create target");
        symlink(&target, &alias).expect("create symlink alias");

        let target_record = capture(&target);
        let alias_record = capture(&alias);
        assert!(target_record.same_directory(&alias_record));
        assert_eq!(
            alias_record.live_path().expect("canonical path"),
            target_record.live_path().expect("target path")
        );
    }

    #[cfg(unix)]
    #[test]
    fn non_unicode_unix_path_round_trips_losslessly() {
        use std::os::unix::ffi::OsStringExt;

        let directory = tempfile::tempdir().expect("temporary directory");
        let native_name = std::ffi::OsString::from_vec(vec![b'w', b's', 0xff]);
        let path = directory.path().join(native_name);
        fs::create_dir(&path).expect("create directory with non-Unicode name");
        let record = capture(&path);

        assert!(matches!(record.path, NativePath::UnixBytes(_)));
        assert_eq!(
            record.live_path().expect("native path preserved"),
            fs::canonicalize(path).expect("canonical path")
        );
    }

    #[cfg(windows)]
    #[test]
    fn non_unicode_windows_path_round_trips_losslessly() {
        use std::os::windows::ffi::OsStrExt;

        let directory = tempfile::tempdir().expect("temporary directory");
        let mut units: Vec<u16> = directory.path().as_os_str().encode_wide().collect();
        units.extend([u16::from(b'\\'), 0xd800]);
        let native = NativePath::WindowsUtf16(units.clone());
        let decoded = native.to_path_buf().expect("UTF-16 path decodes");

        assert!(decoded.is_absolute());
        assert_eq!(decoded.as_os_str().encode_wide().collect::<Vec<_>>(), units);
        assert!(
            DirectoryRecord {
                path: native,
                volume: 1,
                volume_key: None,
                file_id: [1; 16],
                creation_pre_epoch: false,
                creation_seconds: 0,
                creation_nanos: 0,
            }
            .validate_shape()
        );
    }
    #[test]
    fn validate_shape_rejects_invalid_time_and_unbounded_paths() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let mut record = capture(directory.path());
        record.creation_nanos = 1_000_000_000;
        assert!(!record.validate_shape());

        let mut record = capture(directory.path());
        #[cfg(unix)]
        {
            record.path = NativePath::UnixBytes(vec![b'/'; MAX_NATIVE_PATH_UNITS + 1]);
        }
        #[cfg(windows)]
        {
            let mut units = vec![u16::from(b'C'), u16::from(b':'), u16::from(b'\\')];
            units.resize(MAX_NATIVE_PATH_UNITS + 1, u16::from(b'x'));
            record.path = NativePath::WindowsUtf16(units);
        }
        assert!(!record.validate_shape());
    }

    #[test]
    fn creation_time_codec_preserves_pre_epoch_and_nanoseconds() {
        let value = UNIX_EPOCH - Duration::new(17, 123_456_700);

        let (pre_epoch, seconds, nanos) = encode_system_time(value);

        assert!(pre_epoch);
        assert_eq!(seconds, 17);
        assert_eq!(nanos, 123_456_700);
    }
}
