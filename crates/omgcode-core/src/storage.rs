//! Shared private persistence primitives for core-owned journals.
//!
//! These helpers validate opened files and provide single-writer locking. They
//! do not authorize paths or contain access to untrusted parent directories.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::ops::{Deref, DerefMut};
use std::path::Path;

use serde::de::{self, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Number, Value};
use thiserror::Error;

/// A failure while creating, opening, or syncing private storage.
#[derive(Debug, Error)]
pub(crate) enum StorageError {
    /// An operating-system operation failed. The original cause is retained.
    #[error("storage I/O failed: {0}")]
    Io(#[from] io::Error),
    /// The opened object does not meet the expected regular-file contract.
    #[error("invalid storage object: {0}")]
    Invalid(&'static str),
    /// Another process or handle owns the exclusive writer lock.
    #[error("storage object is already open for writing")]
    Busy,
}

/// Create missing private directory components. Existing ACLs are not changed.
///
/// Unix requests mode 0700 for each created directory. Windows uses the
/// inherited directory ACL. `path` and all parent directories must be trusted;
/// this helper is not a path authorization or containment boundary.
pub(crate) fn create_private_directories(path: &Path) -> Result<(), StorageError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true).mode(0o700);
        builder.create(path)?;
    }
    #[cfg(not(unix))]
    {
        fs::create_dir_all(path)?;
    }
    Ok(())
}

/// An open file that holds its exclusive advisory lock until it is dropped,
/// and then releases the lock before it closes the file.
///
/// On Unix the lock belongs to the open file description, not to this handle.
/// A child cloned by any thread of this process while the file is open shares
/// that description until its `exec` closes the copy, and a close alone leaves
/// the lock held until then: the next open in this process reports `Busy`
/// although nothing holds the file. Unlocking acts on the description itself,
/// so it releases the lock at once whatever copies remain. On Windows the
/// system releases a closed handle's locks only after a delay, and Microsoft's
/// `LockFileEx` documentation recommends unlocking explicitly.
#[derive(Debug)]
pub(crate) struct LockedFile {
    file: File,
}

impl LockedFile {
    /// Take `file`'s exclusive lock without waiting.
    ///
    /// # Errors
    ///
    /// `WouldBlock` when another description holds a lock on the file, or
    /// the operating system's error. The file is closed on failure.
    pub(crate) fn try_lock(file: File) -> Result<Self, std::fs::TryLockError> {
        file.try_lock()?;
        Ok(Self { file })
    }
}

impl Deref for LockedFile {
    type Target = File;

    fn deref(&self) -> &File {
        &self.file
    }
}

impl DerefMut for LockedFile {
    fn deref_mut(&mut self) -> &mut File {
        &mut self.file
    }
}

impl Drop for LockedFile {
    fn drop(&mut self) {
        // A failed unlock leaves the release to the close that follows, which
        // is what happens without this guard: the lock then lasts until any
        // shared copy of the description closes as well. A destructor cannot
        // report the error, and nothing else can undo the lock.
        let _unlocked = self.file.unlock();
    }
}

/// Open and exclusively lock a regular, single-link file without following
/// links or permitting replacement while the returned handle remains alive.
///
/// `create_new` creates a new file and requests Unix mode 0600. Otherwise the
/// existing file opens read/write. The caller owns the returned handle and must
/// retain it for the required lock lifetime. Parent directories must be trusted;
/// this helper does not authorize paths or prevent parent-directory races.
pub(crate) fn open_locked_file(path: &Path, create_new: bool) -> Result<LockedFile, StorageError> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create_new(create_new);
    configure_open_options(&mut options);
    #[cfg(unix)]
    if create_new {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(path)?;
    validate_open_file(path, &file)?;
    let file = LockedFile::try_lock(file).map_err(map_lock_error)?;
    validate_opened_file(&file)?;
    Ok(file)
}

/// Open an existing regular, single-link file read-only without taking any
/// lock and without following links.
///
/// The returned handle never calls `try_lock`, `lock`, or `lock_shared`, so an
/// observer cannot make a writer in another process report `Busy`. On Windows
/// a writer's mandatory byte-range lock can still make a later read fail; the
/// caller classifies that error. Parent directories must be trusted; this
/// helper does not authorize paths or prevent parent-directory races.
pub(crate) fn open_read_only_file(path: &Path) -> Result<File, StorageError> {
    let mut options = OpenOptions::new();
    options.read(true);
    configure_open_options(&mut options);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let file = options.open(path)?;
    validate_open_file(path, &file)?;
    Ok(file)
}

/// Sync the containing directory entry on Unix. Rust does not provide a
/// qualified safe directory-handle sync contract on Windows, so this is a
/// documented no-op there. The caller chooses the parent directory to sync.
pub(crate) fn sync_parent_directory(directory: &Path) -> Result<(), StorageError> {
    #[cfg(unix)]
    File::open(directory)?.sync_all()?;
    #[cfg(windows)]
    {
        let _ = directory;
    }
    Ok(())
}

/// Parse exactly one JSON value and reject duplicate object keys at every depth.
pub(crate) fn parse_strict_json(bytes: &[u8]) -> Result<Value, serde_json::Error> {
    let mut deserializer = serde_json::Deserializer::from_slice(bytes);
    let value = StrictValue::deserialize(&mut deserializer)?;
    deserializer.end()?;
    Ok(value.0)
}

/// One JSON value whose objects have no duplicate keys at any depth.
pub(crate) struct StrictValue(pub(crate) Value);

impl<'de> Deserialize<'de> for StrictValue {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct StrictVisitor;
        impl<'de> Visitor<'de> for StrictVisitor {
            type Value = StrictValue;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a JSON value without duplicate object keys")
            }

            fn visit_bool<E>(self, value: bool) -> Result<Self::Value, E> {
                Ok(StrictValue(Value::Bool(value)))
            }

            fn visit_i64<E>(self, value: i64) -> Result<Self::Value, E> {
                Ok(StrictValue(Value::Number(Number::from(value))))
            }

            fn visit_u64<E>(self, value: u64) -> Result<Self::Value, E> {
                Ok(StrictValue(Value::Number(Number::from(value))))
            }

            fn visit_f64<E>(self, value: f64) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                Number::from_f64(value)
                    .map(|number| StrictValue(Value::Number(number)))
                    .ok_or_else(|| E::custom("non-finite number"))
            }

            fn visit_str<E>(self, value: &str) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                Ok(StrictValue(Value::String(value.to_owned())))
            }

            fn visit_string<E>(self, value: String) -> Result<Self::Value, E> {
                Ok(StrictValue(Value::String(value)))
            }

            fn visit_none<E>(self) -> Result<Self::Value, E> {
                Ok(StrictValue(Value::Null))
            }

            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(StrictValue(Value::Null))
            }

            /// Keep duplicate-key checks active inside nested array elements.
            fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error>
            where
                A: SeqAccess<'de>,
            {
                let mut values = Vec::new();
                while let Some(value) = seq.next_element::<StrictValue>()? {
                    values.push(value.0);
                }
                Ok(StrictValue(Value::Array(values)))
            }

            /// Detect repeated keys before converting an object to a JSON map.
            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: MapAccess<'de>,
            {
                let mut values = Map::new();
                while let Some((key, value)) = map.next_entry::<String, StrictValue>()? {
                    if values.contains_key(&key) {
                        return Err(de::Error::custom("duplicate JSON object key"));
                    }
                    values.insert(key, value.0);
                }
                Ok(StrictValue(Value::Object(values)))
            }
        }
        deserializer.deserialize_any(StrictVisitor)
    }
}

/// Configure handle sharing on Windows so a live journal cannot be replaced.
fn configure_open_options(options: &mut OpenOptions) {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ_AND_WRITE: u32 = 0x0000_0003;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options
            .share_mode(FILE_SHARE_READ_AND_WRITE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    #[cfg(not(windows))]
    {
        let _ = options;
    }
}

/// Validate the handle and confirm Unix path identity before acquiring its lock.
fn validate_open_file(path: &Path, file: &File) -> Result<(), StorageError> {
    validate_opened_file(file)?;
    let path_metadata = fs::symlink_metadata(path)?;
    if path_metadata.file_type().is_symlink() || !path_metadata.is_file() {
        return Err(StorageError::Invalid(
            "file path is a link or not a regular file",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let opened = file.metadata()?;
        if opened.dev() != path_metadata.dev() || opened.ino() != path_metadata.ino() {
            return Err(StorageError::Invalid("file path changed during open"));
        }
    }
    Ok(())
}

/// Recheck the opened object after locking, when link changes can be detected.
fn validate_opened_file(file: &File) -> Result<(), StorageError> {
    let opened = file.metadata()?;
    if !opened.is_file() {
        return Err(StorageError::Invalid("file handle is not a regular file"));
    }
    match omgcode_platform::validate_journal_handle(file) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::InvalidInput => {
            return Err(StorageError::Invalid(
                "file handle is linked or not a regular file",
            ));
        }
        Err(error) => return Err(StorageError::Io(error)),
    }
    Ok(())
}

/// Whether an open failed because another handle's access or sharing
/// conflicts with ours (Windows `ERROR_SHARING_VIOLATION`). The handles this
/// module opens share reading and writing but not deletion, so a handle that
/// is deleting or renaming the file causes it. It is never reported elsewhere.
pub(crate) fn is_sharing_violation(error: &io::Error) -> bool {
    #[cfg(windows)]
    {
        const ERROR_SHARING_VIOLATION: i32 = 32;
        error.raw_os_error() == Some(ERROR_SHARING_VIOLATION)
    }
    #[cfg(not(windows))]
    {
        let _ = error;
        false
    }
}

/// Distinguish an occupied lock from a lock-facility error.
fn map_lock_error(error: std::fs::TryLockError) -> StorageError {
    match error {
        std::fs::TryLockError::WouldBlock => StorageError::Busy,
        std::fs::TryLockError::Error(error) => StorageError::Io(error),
    }
}
