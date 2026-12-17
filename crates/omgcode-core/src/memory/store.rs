//! The memory store's file: `<data_root>/memories-v1/memories.json`.
//!
//! The directory and its files are opened through the private-store
//! primitives, so a link, a non-regular entry, or an entry another account
//! can reach is refused rather than followed. A write holds the exclusive
//! lock on `memories-v1/lock`, reads the current file, applies one change,
//! writes it to a fresh `stage` file, syncs it, renames it over the store,
//! and syncs the directory. Readers take the same lock, because a file a
//! reader holds open blocks the rename on Windows, and on Linux a replaced
//! file no longer passes the private-file checks a reader makes.
//!
//! The replacement needs an existing target, so the first write stages the
//! store and syncs it, then creates a synced `first-write` marker and an empty
//! store file, renames the stage over it, and removes the marker once the
//! rename is synced. The marker is the first write's commit point: once it
//! exists beside a stage, and the store file is absent or empty, the stage
//! is the store. A read returns it, and the next write first finishes that
//! rename, so a committed first write is never lost or replaced. A stage
//! without the marker is a write that did not commit, and a marker beside a
//! store that holds data is left from a first write stopped after its rename,
//! so a write removes it before staging anything. Any other empty store file,
//! beside a stale stage or a stale marker, is damage and is kept.

use std::ffi::OsStr;
use std::io::{self, Read, Write};
use std::path::Path;
use std::time::{Duration, Instant};

use omgcode_platform::private_store::PrivateDirectory;
use serde::{Deserialize, Serialize};

use super::{MAX_MEMORIES, MemoryError, MemoryRecord, MemorySettings, MemorySnapshot, check_text};
use crate::storage::{self, LockedFile};

const DIRECTORY: &str = "memories-v1";
const STORE_FILE: &str = "memories.json";
const LOCK_FILE: &str = "lock";
const STAGE_FILE: &str = "stage";
/// Present only while the first write that created the store file runs.
const FIRST_WRITE_FILE: &str = "first-write";
/// The only file format version this build reads and writes.
const VERSION: u32 = 1;
/// Largest store file read. 500 records of 2 KiB text whose every byte JSON
/// doubles, with their fields, stay well below it.
const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;
/// How long a writer waits for another writer's lock.
const BUSY_WAIT: Duration = Duration::from_secs(2);
const BUSY_POLL: Duration = Duration::from_millis(20);

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct StoreFile {
    version: u32,
    revision: u64,
    settings: MemorySettings,
    records: Vec<MemoryRecord>,
}

/// Read the store under its lock; see [`super::load`].
pub(super) fn load(data_root: &Path) -> Result<MemorySnapshot, MemoryError> {
    let Some(directory) = open_directory(data_root, false)? else {
        return Ok(MemorySnapshot::default());
    };
    let _lock = lock(&directory)?;
    read(&directory)
}

/// Apply `change` to the current store under the lock and save the result.
/// Nothing is written when `change` fails. The store revision grows by one.
pub(super) fn update<T>(
    data_root: &Path,
    change: impl FnOnce(&mut MemorySnapshot) -> Result<T, MemoryError>,
) -> Result<T, MemoryError> {
    let directory = open_directory(data_root, true)?.ok_or(MemoryError::Damaged(
        "the memory directory could not be created",
    ))?;
    let _lock = lock(&directory)?;
    let mut snapshot = read(&directory)?;
    let result = change(&mut snapshot)?;
    snapshot.revision = snapshot
        .revision
        .checked_add(1)
        .ok_or(MemoryError::Damaged("revision overflow"))?;
    write(&directory, &snapshot)?;
    Ok(result)
}

fn io(operation: &'static str) -> impl Fn(io::Error) -> MemoryError {
    move |source| MemoryError::Io { operation, source }
}

/// Open `memories-v1` below the private data root, creating it when `create`
/// is set. `None` when it does not exist and `create` is not set.
fn open_directory(data_root: &Path, create: bool) -> Result<Option<PrivateDirectory>, MemoryError> {
    let root = PrivateDirectory::open(data_root).map_err(io("opened"))?;
    let name = OsStr::new(DIRECTORY);
    if root.exists(name).map_err(io("inspected"))? {
        return root.open_dir(name).map(Some).map_err(io("opened"));
    }
    if !create {
        return Ok(None);
    }
    match root.create_dir(name) {
        Ok(created) => {
            root.sync().map_err(io("synced"))?;
            Ok(Some(created))
        }
        // Another first use created it between the check and the creation;
        // the lock taken next orders the two.
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            root.open_dir(name).map(Some).map_err(io("opened"))
        }
        Err(error) => Err(io("created")(error)),
    }
}

/// The threads that found the lock held and waited, so a test can show that
/// two writers really contended.
#[cfg(test)]
pub(super) static CONTENDED: std::sync::Mutex<Vec<std::thread::ThreadId>> =
    std::sync::Mutex::new(Vec::new());

/// Record that this thread found the lock held.
fn note_contention() {
    #[cfg(test)]
    CONTENDED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push(std::thread::current().id());
}

/// Take the store's lock, waiting up to [`BUSY_WAIT`].
fn lock(directory: &PrivateDirectory) -> Result<LockedFile, MemoryError> {
    let name = OsStr::new(LOCK_FILE);
    let started = Instant::now();
    loop {
        let file = if directory.exists(name).map_err(io("inspected"))? {
            match directory.open_file(name, true) {
                Ok(file) => file,
                // On Windows another holder's handle shares reading only, so
                // opening the lock file fails while it is held: wait for it.
                Err(error) if storage::is_sharing_violation(&error) => {
                    if started.elapsed() >= BUSY_WAIT {
                        return Err(MemoryError::Busy);
                    }
                    note_contention();
                    std::thread::sleep(BUSY_POLL);
                    continue;
                }
                Err(error) => return Err(io("locked")(error)),
            }
        } else {
            match directory.create_file(name) {
                Ok(file) => file,
                // Another writer created it first; open that one.
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(io("locked")(error)),
            }
        };
        match LockedFile::try_lock(file) {
            Ok(locked) => return Ok(locked),
            Err(std::fs::TryLockError::WouldBlock) if started.elapsed() < BUSY_WAIT => {
                note_contention();
                std::thread::sleep(BUSY_POLL);
            }
            Err(std::fs::TryLockError::WouldBlock) => return Err(MemoryError::Busy),
            Err(std::fs::TryLockError::Error(error)) => return Err(io("locked")(error)),
        }
    }
}

fn read(directory: &PrivateDirectory) -> Result<MemorySnapshot, MemoryError> {
    // A committed first write whose rename has not happened: its stage is the
    // store. A stage that fails the checks is damage, as the store would be.
    if first_write_pending(directory)? {
        return parse(&read_bounded(directory, STAGE_FILE)?);
    }
    let name = OsStr::new(STORE_FILE);
    if !directory.exists(name).map_err(io("inspected"))? {
        return Ok(MemorySnapshot::default());
    }
    let bytes = read_bounded(directory, STORE_FILE)?;
    // An empty file outside a pending first write is a store that lost its
    // contents, and nothing replaces it.
    if bytes.is_empty() {
        return Err(MemoryError::Damaged("the file is empty"));
    }
    parse(&bytes)
}

/// One file of the store directory, bounded to [`MAX_FILE_BYTES`].
fn read_bounded(directory: &PrivateDirectory, name: &str) -> Result<Vec<u8>, MemoryError> {
    let file = directory
        .open_file(OsStr::new(name), false)
        .map_err(io("read"))?;
    let mut bytes = Vec::new();
    // One byte more than the bound shows a file over it.
    file.take(MAX_FILE_BYTES.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(io("read"))?;
    if u64::try_from(bytes.len()).map_or(true, |length| length > MAX_FILE_BYTES) {
        return Err(MemoryError::Damaged("the file is larger than 4 MiB"));
    }
    Ok(bytes)
}

/// A store file's contents, checked.
fn parse(bytes: &[u8]) -> Result<MemorySnapshot, MemoryError> {
    let parsed: StoreFile =
        serde_json::from_slice(bytes).map_err(|_| MemoryError::Damaged("the file is not valid"))?;
    if parsed.version != VERSION {
        return Err(MemoryError::Damaged("the file has an unknown version"));
    }
    validate(&parsed.records)?;
    Ok(MemorySnapshot {
        revision: parsed.revision,
        settings: parsed.settings,
        records: parsed.records,
    })
}

/// Check what a file holds by the rules a save applies, so a hand-edited file
/// can never put more into a request than the window could.
fn validate(records: &[MemoryRecord]) -> Result<(), MemoryError> {
    if records.len() > MAX_MEMORIES {
        return Err(MemoryError::Damaged("the file holds too many memories"));
    }
    let mut ids = std::collections::HashSet::new();
    for record in records {
        if !ids.insert(record.id) {
            return Err(MemoryError::Damaged("two memories share an identifier"));
        }
        if record.revision == 0 {
            return Err(MemoryError::Damaged("a memory has revision 0"));
        }
        match check_text(&record.text) {
            Ok(text) if text == record.text => {}
            _ => return Err(MemoryError::Damaged("a memory's text is not valid")),
        }
    }
    Ok(())
}

/// Whether a first write has committed but not renamed: its marker and its
/// stage are present, and the store file is absent or the empty one it
/// creates for the rename.
fn first_write_pending(directory: &PrivateDirectory) -> Result<bool, MemoryError> {
    let exists = |name: &str| directory.exists(OsStr::new(name)).map_err(io("inspected"));
    if !exists(FIRST_WRITE_FILE)? || !exists(STAGE_FILE)? {
        return Ok(false);
    }
    Ok(!exists(STORE_FILE)? || store_is_empty(directory)?)
}

/// Rename a pending first write's stage over the store, then remove its
/// marker. Every stop on the way leaves a state that reads the same store.
fn finish_first_write(directory: &PrivateDirectory) -> Result<(), MemoryError> {
    let target = OsStr::new(STORE_FILE);
    if !directory.exists(target).map_err(io("inspected"))? {
        let empty = directory.create_file(target).map_err(io("written"))?;
        empty.sync_all().map_err(io("written"))?;
    }
    directory
        .replace_file(OsStr::new(STAGE_FILE), target)
        .map_err(io("written"))?;
    directory.sync().map_err(io("synced"))?;
    remove_marker(directory)
}

/// Remove the first write's marker, when present, and sync the directory.
fn remove_marker(directory: &PrivateDirectory) -> Result<(), MemoryError> {
    let marker = OsStr::new(FIRST_WRITE_FILE);
    if directory.exists(marker).map_err(io("inspected"))? {
        directory.remove_file(marker).map_err(io("written"))?;
        directory.sync().map_err(io("synced"))?;
    }
    Ok(())
}

/// Whether the store file holds no bytes.
fn store_is_empty(directory: &PrivateDirectory) -> Result<bool, MemoryError> {
    let file = directory
        .open_file(OsStr::new(STORE_FILE), false)
        .map_err(io("read"))?;
    Ok(file.metadata().map_err(io("read"))?.len() == 0)
}

fn write(directory: &PrivateDirectory, snapshot: &MemorySnapshot) -> Result<(), MemoryError> {
    let bytes = serde_json::to_vec_pretty(&StoreFile {
        version: VERSION,
        revision: snapshot.revision,
        settings: snapshot.settings,
        records: snapshot.records.clone(),
    })
    .map_err(|_| MemoryError::Damaged("the store cannot be encoded"))?;
    if u64::try_from(bytes.len()).map_or(true, |length| length > MAX_FILE_BYTES) {
        return Err(MemoryError::Damaged("the store would be larger than 4 MiB"));
    }
    let stage = OsStr::new(STAGE_FILE);
    let target = OsStr::new(STORE_FILE);
    let marker = OsStr::new(FIRST_WRITE_FILE);
    // The marker is settled before anything is staged: a pending first
    // write, which `read` returned, is finished first, and a marker left
    // beside a store that holds data is removed.
    if first_write_pending(directory)? {
        finish_first_write(directory)?;
    } else {
        remove_marker(directory)?;
    }
    // A stage left by an interrupted write holds nothing the store relies on.
    if directory.exists(stage).map_err(io("inspected"))? {
        directory.remove_file(stage).map_err(io("written"))?;
    }
    let mut file = directory.create_file(stage).map_err(io("written"))?;
    file.write_all(&bytes).map_err(io("written"))?;
    file.sync_all().map_err(io("written"))?;
    drop(file);
    // From here a read may show the change: the first write's marker commits
    // it, and a later write's rename publishes it. A failure is reported as
    // unconfirmed, never as nothing saved, so no caller repeats an add that
    // may already be in the store.
    publish(directory, stage, target, marker).map_err(|error| match error {
        MemoryError::Io { operation, source } => MemoryError::Unconfirmed { operation, source },
        other => other,
    })
}

/// Make a synced stage the store: through a first write's marker and empty
/// target when the store has no file, then by renaming over it.
fn publish(
    directory: &PrivateDirectory,
    stage: &OsStr,
    target: &OsStr,
    marker: &OsStr,
) -> Result<(), MemoryError> {
    // The replacement needs an existing target. The first write creates an
    // empty one after its synced marker, the first write's commit point.
    if !directory.exists(target).map_err(io("inspected"))? {
        if !directory.exists(marker).map_err(io("inspected"))? {
            let created = directory.create_file(marker).map_err(io("written"))?;
            created.sync_all().map_err(io("written"))?;
            drop(created);
            directory.sync().map_err(io("synced"))?;
        }
        let empty = directory.create_file(target).map_err(io("written"))?;
        empty.sync_all().map_err(io("written"))?;
    }
    directory
        .replace_file(stage, target)
        .map_err(io("written"))?;
    directory.sync().map_err(io("synced"))?;
    // The store now holds a whole file, so this first write's marker goes.
    remove_marker(directory)
}
