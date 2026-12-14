//! Whether the first-run setup guide is finished (ADR-0152).
//!
//! The `settings` window opens on a setup guide until the operator finishes or
//! skips it. Whether they have is kept in `<data_root>/desktop-v1/setup.json`,
//! beside the chat preferences, not in the settings store's journal: it grants
//! nothing, so it needs no revision and no audit event, and a new journal
//! action would make the journal unreadable to an older build.
//!
//! The file is written once the answer is first needed, so the answer stays
//! the same across launches until the guide is finished:
//!
//! - With no file, setup is finished when the settings store has a revision
//!   above zero, meaning someone already configured this data root through
//!   the CLI or an earlier build. Otherwise it is not. Either answer is then
//!   recorded. The caller decides while it holds the settings store open, and
//!   the store's exclusive lock orders the decision against every other
//!   process that changes the store.
//! - An answer that could not be written is kept in this process and written
//!   again on each read, so a configuration change made meanwhile cannot turn
//!   it into "finished".
//! - A file that exists but cannot be used counts as finished and is left
//!   alone: an uncertain answer never opens the guide on its own. **Setup
//!   guide** in the window still opens it.
//!
//! Reads and writes follow the preferences storage contract: bounded,
//! strictly parsed, and replaced through a synced temporary file.

use std::path::Path;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use super::DesktopService;
use super::error::DesktopError;
use super::preferences::{DIRECTORY, LoadError, read_bounded, write_atomic};
use super::wire::SettingsOverview;

/// The marker's file name under [`DIRECTORY`].
const FILE_NAME: &str = "setup.json";
/// The only file format version this build reads and writes.
const VERSION: u32 = 1;
/// Largest file read. The file holds two short fields.
const MAX_FILE_BYTES: u64 = 4 * 1024;

/// The file's on-disk shape.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SetupFile {
    version: u32,
    finished: bool,
}

/// Read the recorded answer. `Ok(None)` means no file exists.
fn load(data_root: &Path) -> Result<Option<bool>, LoadError> {
    let Some(bytes) = read_bounded(&data_root.join(DIRECTORY).join(FILE_NAME), MAX_FILE_BYTES)?
    else {
        return Ok(None);
    };
    let parsed: SetupFile = serde_json::from_slice(&bytes).map_err(|_| LoadError::Format)?;
    if parsed.version != VERSION {
        return Err(LoadError::Format);
    }
    Ok(Some(parsed.finished))
}

/// Record `finished`, replacing any earlier answer.
fn save(data_root: &Path, finished: bool) -> std::io::Result<()> {
    let bytes = serde_json::to_vec(&SetupFile {
        version: VERSION,
        finished,
    })?;
    write_atomic(&data_root.join(DIRECTORY), FILE_NAME, &bytes)
}

/// Whether setup is finished, recording the answer the first time it is
/// decided. `store_revision` is the revision of the settings store, which the
/// caller must hold open for the whole call: its exclusive lock keeps another
/// process from configuring the store, or deciding, between the read of the
/// marker and its write.
///
/// `unrecorded` holds an answer this process decided but could not write. It
/// is used, and written again, until a write succeeds, so the first answer
/// stands even if the store gains revisions meanwhile. Its mutex also
/// serializes this with [`DesktopService::settings_finish_setup`]. It is held
/// for this file's input and output only and never while the settings store
/// is opened, so it is always taken after the store's lock, never before it.
/// A poisoned mutex counts as finished, as an unusable file does.
pub(super) fn finished_or_decide(
    data_root: &Path,
    unrecorded: &Mutex<Option<bool>>,
    store_revision: u64,
) -> bool {
    let Ok(mut unrecorded) = unrecorded.lock() else {
        return true;
    };
    match load(data_root) {
        Ok(Some(finished)) => {
            *unrecorded = None;
            finished
        }
        Ok(None) => {
            let finished = unrecorded.unwrap_or(store_revision > 0);
            // A failed write is kept here and retried on the next read. It is
            // not reported, because the overview read that runs this has no
            // place for it; `settings_finish_setup` reports its own failure.
            *unrecorded = save(data_root, finished).err().map(|_| finished);
            finished
        }
        Err(_) => true,
    }
}

impl DesktopService {
    /// Whether the first-run setup guide is finished, deciding and recording
    /// it the first time (ADR-0152). The desktop shell asks at launch, before
    /// any window loads, to decide whether to show the `settings` window. It
    /// creates an empty settings store when none exists, as the window's
    /// first read would, so the decision is made under the store's lock.
    ///
    /// # Errors
    ///
    /// `busy` or `control` when the settings store cannot be opened or
    /// created. The caller then leaves the guide closed.
    pub fn setup_finished(&self) -> Result<bool, DesktopError> {
        let store = self.inner.open_or_create_control()?;
        let finished =
            finished_or_decide(&self.inner.data_root, &self.inner.setup, store.revision());
        drop(store);
        Ok(finished)
    }

    /// `settings` only. Record that the setup guide is finished, from its
    /// **Finish setup** or **Skip setup** (ADR-0152). It grants nothing, so it
    /// takes no revision, opens no dialog, and changes no store revision.
    /// Finishing again is not an error.
    ///
    /// # Errors
    ///
    /// `setup` when the file cannot be written, `internal` for a poisoned
    /// lock, `busy` or `control` when the settings store cannot be opened,
    /// and the errors of
    /// [`settings_overview`](Self::settings_overview).
    pub fn settings_finish_setup(&self) -> Result<SettingsOverview, DesktopError> {
        {
            // The store first, then the marker's mutex, as every decision
            // takes them: the store's exclusive lock keeps another process
            // from deciding between this write and its own, which would put
            // its first answer back over this one.
            let store = self.inner.open_or_create_control()?;
            let mut unrecorded = self
                .inner
                .setup
                .lock()
                .map_err(|_| DesktopError::poisoned())?;
            save(&self.inner.data_root, true).map_err(|_| DesktopError::setup())?;
            *unrecorded = None;
            drop(unrecorded);
            drop(store);
        }
        self.settings_overview()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root() -> tempfile::TempDir {
        tempfile::tempdir().expect("temporary data root")
    }

    #[test]
    fn a_new_data_root_needs_setup_and_keeps_needing_it_once_configured() {
        let data = root();
        let lock = Mutex::new(None);
        assert!(!finished_or_decide(data.path(), &lock, 0));
        // The first answer is recorded, so configuring the store during the
        // guide does not end it.
        assert!(!finished_or_decide(data.path(), &lock, 3));
        assert_eq!(load(data.path()).expect("readable"), Some(false));
    }

    /// The reviewer's case: the first marker write fails, the operator then
    /// configures the store, and setup must still be unfinished.
    #[cfg(unix)]
    #[test]
    fn an_answer_that_could_not_be_written_holds_and_is_written_later() {
        use std::os::unix::fs::PermissionsExt;

        let data = root();
        let directory = data.path().join(DIRECTORY);
        std::fs::create_dir_all(&directory).expect("directory");
        // A directory without write access: the marker is absent, and a new
        // one cannot be created in it.
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o500))
            .expect("read-only directory");
        let unrecorded = Mutex::new(None);
        assert!(!finished_or_decide(data.path(), &unrecorded, 0));
        let refused = load(data.path()).expect("readable").is_none()
            && *unrecorded.lock().expect("unpoisoned") == Some(false);
        // The store gains a revision while the marker still cannot be written.
        let held = !finished_or_decide(data.path(), &unrecorded, 2);
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700))
            .expect("writable directory");
        // A process that may write anywhere (root) records the answer at once;
        // the answer must hold either way.
        assert!(held);
        if refused {
            // Once the write can succeed, the kept answer is what is written.
            assert!(!finished_or_decide(data.path(), &unrecorded, 2));
            assert_eq!(*unrecorded.lock().expect("unpoisoned"), None);
        }
        assert_eq!(load(data.path()).expect("readable"), Some(false));
    }

    #[test]
    fn an_empty_store_needs_setup() {
        let data = root();
        assert!(!finished_or_decide(data.path(), &Mutex::new(None), 0));
    }

    #[test]
    fn a_configured_store_without_a_marker_is_finished_and_recorded() {
        let data = root();
        let lock = Mutex::new(None);
        assert!(finished_or_decide(data.path(), &lock, 1));
        assert_eq!(load(data.path()).expect("readable"), Some(true));
        assert!(finished_or_decide(data.path(), &lock, 0));
    }

    #[test]
    fn finishing_replaces_the_recorded_answer() {
        let data = root();
        let lock = Mutex::new(None);
        assert!(!finished_or_decide(data.path(), &lock, 0));
        save(data.path(), true).expect("saved");
        assert!(finished_or_decide(data.path(), &lock, 0));
    }

    #[test]
    fn an_unusable_file_counts_as_finished_and_is_left_alone() {
        let data = root();
        let directory = data.path().join(DIRECTORY);
        std::fs::create_dir_all(&directory).expect("directory");
        for contents in [
            "not json",
            r#"{"version":2,"finished":false}"#,
            r#"{"version":1,"finished":false,"extra":1}"#,
        ] {
            std::fs::write(directory.join(FILE_NAME), contents).expect("written");
            assert!(finished_or_decide(data.path(), &Mutex::new(None), 0));
            assert_eq!(
                std::fs::read_to_string(directory.join(FILE_NAME)).expect("read"),
                contents
            );
        }
    }

    #[test]
    fn an_oversized_file_counts_as_finished() {
        let data = root();
        let directory = data.path().join(DIRECTORY);
        std::fs::create_dir_all(&directory).expect("directory");
        let padded = format!(
            "{{\"version\":1,\"finished\":false}}{}",
            " ".repeat(5 * 1024)
        );
        std::fs::write(directory.join(FILE_NAME), padded).expect("written");
        assert!(finished_or_decide(data.path(), &Mutex::new(None), 0));
    }

    #[test]
    fn a_poisoned_lock_counts_as_finished() {
        let data = root();
        let lock = Mutex::new(None);
        let poisoned = std::thread::scope(|scope| {
            scope
                .spawn(|| {
                    let _guard = lock.lock().expect("unpoisoned");
                    panic!("poison the lock");
                })
                .join()
        });
        assert!(poisoned.is_err());
        assert!(finished_or_decide(data.path(), &lock, 0));
        assert_eq!(load(data.path()).expect("readable"), None);
    }
}
