//! The approval journal, `<data-dir>/approvals-v1.jsonl` (ADR-0140).
//!
//! Approval events live here, never in the settings log, so they use no
//! settings capacity. Only a holder of the settings store opens the journal:
//! the lock order is the settings store, then this journal, which also takes
//! its own writer lock. Every line carries the settings store's identifier,
//! and a journal of another store is refused, because a new store's revisions
//! start again at 0.
//!
//! A new request that does not fit rotates the active file into
//! `approvals-v1.<first sequence, 20 digits>.jsonl` and empties it. At most
//! [`Limits::max_archives`] archives are kept. A record can be listed,
//! decided, or consumed only while it is in the active file or the newest
//! archive; older records are unknown, which fails closed. Decisions and
//! consumptions never rotate: each request keeps room for them.
//!
//! Opening validates the newest archive and the active file. It removes a
//! stale temporary file and completes an interrupted rotation whose archive
//! holds the same bytes as the active file. Anything else that is malformed
//! or inconsistent fails without repair. A write or sync failure poisons the
//! writer.

use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use time::format_description::well_known::Rfc3339;
use time::{OffsetDateTime, UtcOffset};
use uuid::Uuid;

use super::{
    ApprovalDecision, ApprovalOperation, ApprovalRecord, ApprovalRequest, MAX_PENDING_APPROVALS,
    pending_at, validate_request,
};
use crate::control::{ControlError, valid_uuid};
use crate::storage::{self, LockedFile, StorageError};

const FILE_NAME: &str = "approvals-v1.jsonl";
const ARCHIVE_PREFIX: &str = "approvals-v1.";
const ARCHIVE_SUFFIX: &str = ".jsonl";
const TEMP_NAME: &str = "approvals-v1.rotating.tmp";
const SCHEMA_VERSION: u32 = 1;
/// Largest encoded line, including its newline.
const MAX_EVENT_BYTES: usize = 4 * 1024;
/// Bytes kept free for each decision or consumption a live record may need.
/// The largest such line is far smaller (`reserve_covers_the_largest_line`).
const RESERVE_EVENT_BYTES: usize = 512;

#[cfg(test)]
thread_local! {
    /// Fail the next recovery's directory sync on this thread. `open` runs
    /// before any journal exists, so the failure cannot be a field.
    static FAIL_RECOVERY_SYNC: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Size bounds of one journal.
#[derive(Clone, Copy, Debug)]
pub(in crate::control) struct Limits {
    /// Most lines in one file, active or archived.
    pub(in crate::control) max_events: usize,
    /// Most bytes in one file, active or archived.
    pub(in crate::control) max_bytes: usize,
    /// Archives kept beside the active file.
    pub(in crate::control) max_archives: usize,
}

/// The bounds every build uses outside tests.
pub(in crate::control) const DEFAULT_LIMITS: Limits = Limits {
    max_events: 2048,
    max_bytes: 1024 * 1024,
    max_archives: 4,
};

/// One approval event.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(
    tag = "type",
    content = "payload",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub(super) enum ApprovalEvent {
    #[serde(rename = "approval_requested")]
    Requested { request: ApprovalRequest },
    #[serde(rename = "approval_decided")]
    Decided {
        approval_id: Uuid,
        decision: ApprovalDecision,
        /// Required on an approved `file_write` decision, refused elsewhere.
        writers_stopped: bool,
    },
    #[serde(rename = "approval_consumed")]
    Consumed { approval_id: Uuid },
}

/// One line of the journal.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct JournalLine {
    schema_version: u32,
    store_id: Uuid,
    sequence: u64,
    time: String,
    event: ApprovalEvent,
}

/// A record in the live window, and whether its request is in the active file.
#[derive(Clone, Debug)]
struct Live {
    record: ApprovalRecord,
    in_active: bool,
}

/// The state change one event makes to the live window.
enum Change {
    Add(ApprovalRecord),
    Replace(usize, ApprovalRecord),
}

/// The open approval journal. See the module documentation.
pub(in crate::control) struct ApprovalJournal {
    directory: PathBuf,
    store_id: Uuid,
    limits: Limits,
    /// The locked active file, or `None` until the first event is recorded.
    file: Option<LockedFile>,
    next_sequence: u64,
    /// Lines in the active file.
    events: usize,
    /// Bytes in the active file.
    bytes: usize,
    /// First sequence of each archive, oldest first.
    archives: Vec<u64>,
    /// The newest archive's records, then the active file's, oldest first.
    records: Vec<Live>,
    poisoned: bool,
    /// Whether this writer has made the active file's directory entry
    /// durable. A file left by an earlier writer whose directory sync failed
    /// may not be, so the first write of each open syncs the directory.
    directory_durable: bool,
    #[cfg(test)]
    fail_next_write: bool,
    #[cfg(test)]
    fail_after_rename: bool,
}

impl ApprovalJournal {
    /// Open the journal in `directory`, which the caller has checked is the
    /// settings store's data folder, for the store `store_id`.
    ///
    /// The caller holds the settings store. An absent journal opens empty and
    /// is created by the first event; an absent active file beside archives is
    /// refused.
    pub(super) fn open(
        directory: &Path,
        store_id: Uuid,
        limits: Limits,
    ) -> Result<Self, ControlError> {
        let path = directory.join(FILE_NAME);
        let mut file = match storage::open_locked_file(&path, false) {
            Ok(file) => Some(file),
            Err(StorageError::Io(error)) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };
        // A temporary left by a crash is an incomplete copy of content still
        // in the active file. Every user holds the settings store, so no
        // rotation is running.
        match fs::remove_file(directory.join(TEMP_NAME)) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        let archives = archive_names(directory)?;
        let newest = match archives.last() {
            Some(&first_sequence) => {
                Some(read_archive(directory, first_sequence, store_id, limits)?)
            }
            None => None,
        };
        let (mut active_bytes, mut active_lines) = match file.as_mut() {
            Some(file) => {
                let bytes = read_bounded(file, limits.max_bytes)?;
                let lines = parse_lines(&bytes, store_id, limits)?;
                (bytes, lines)
            }
            None if newest.is_some() => {
                return Err(ControlError::ApprovalJournal(
                    "the active file is missing beside its archives",
                ));
            }
            None => (Vec::new(), Vec::new()),
        };
        let mut completes_rotation = false;
        if let (Some(newest), Some(first)) = (&newest, active_lines.first())
            && first.sequence <= newest.last_sequence
        {
            if active_bytes != newest.bytes {
                return Err(ControlError::ApprovalJournal(
                    "the active file overlaps an archive but differs from it",
                ));
            }
            // The archive holds the same bytes: the rotation is finished below,
            // once its records have been checked.
            completes_rotation = true;
            active_bytes.clear();
            active_lines.clear();
        }
        let after_archive = newest
            .as_ref()
            .map_or(Some(1), |newest| newest.last_sequence.checked_add(1));
        if let Some(first) = active_lines.first()
            && Some(first.sequence) != after_archive
        {
            return Err(ControlError::ApprovalJournal(
                "the active file does not continue the newest archive",
            ));
        }
        let mut records = Vec::new();
        if let Some(newest) = &newest {
            for line in &newest.lines {
                replay(&mut records, &line.event, false)?;
            }
        }
        for line in &active_lines {
            replay(&mut records, &line.event, true)?;
        }
        let next_sequence = match active_lines.last() {
            Some(last) => last.sequence.checked_add(1),
            None => after_archive,
        }
        .ok_or(ControlError::ApprovalJournal("the sequence is exhausted"))?;
        let mut directory_durable = false;
        if completes_rotation && let Some(file) = file.as_mut() {
            // Nothing is changed until the records have passed replay. The
            // archive's name is made durable before its only other copy is
            // emptied, so a crash cannot lose both.
            #[cfg(test)]
            if FAIL_RECOVERY_SYNC.with(|fail| fail.replace(false)) {
                return Err(ControlError::Io(io::Error::other(
                    "injected failure of the recovery's directory sync",
                )));
            }
            storage::sync_parent_directory(directory)?;
            directory_durable = true;
            file.set_len(0)?;
            file.sync_all()?;
        }
        let mut journal = Self {
            directory: directory.to_path_buf(),
            store_id,
            limits,
            file,
            next_sequence,
            events: active_lines.len(),
            bytes: active_bytes.len(),
            archives,
            records,
            poisoned: false,
            directory_durable,
            #[cfg(test)]
            fail_next_write: false,
            #[cfg(test)]
            fail_after_rename: false,
        };
        if journal.prune().is_err() {
            // Retention only: the next rotation retries and refuses to make
            // another archive while this one remains.
        }
        Ok(journal)
    }

    /// The record with this identifier in the live window.
    pub(super) fn record(&self, approval_id: Uuid) -> Option<&ApprovalRecord> {
        self.records
            .iter()
            .map(|live| &live.record)
            .find(|record| record.request.id == approval_id)
    }

    /// Every record in the live window, oldest first.
    pub(super) fn records(&self) -> impl Iterator<Item = &ApprovalRecord> {
        self.records.iter().map(|live| &live.record)
    }

    /// Durably append one event after validating it against the live window.
    ///
    /// A request that does not fit with the reserve rotates the journal
    /// first. A decision or consumption never rotates and uses the room the
    /// requests kept for it.
    pub(super) fn append(
        &mut self,
        event: ApprovalEvent,
        now_unix: u64,
    ) -> Result<(), ControlError> {
        if self.poisoned {
            return Err(ControlError::ApprovalJournal("the writer is poisoned"));
        }
        let rotates = matches!(event, ApprovalEvent::Requested { .. });
        let mut change = plan(&self.records, &event, true)?;
        let line = JournalLine {
            schema_version: SCHEMA_VERSION,
            store_id: self.store_id,
            sequence: self.next_sequence,
            time: OffsetDateTime::now_utc()
                .format(&Rfc3339)
                .map_err(|_| ControlError::Invalid("clock cannot be encoded"))?,
            event,
        };
        let encoded = encode_line(&line)?;
        if !self.fits(
            encoded.len(),
            reserve(&self.records, change.as_ref(), now_unix),
        ) {
            if !rotates || self.events == 0 {
                return Err(ControlError::ApprovalJournal("the journal has no room"));
            }
            self.rotate()?;
            change = plan(&self.records, &line.event, true)?;
            if !self.fits(
                encoded.len(),
                reserve(&self.records, change.as_ref(), now_unix),
            ) {
                return Err(ControlError::ApprovalJournal("the journal has no room"));
            }
        }
        let next_sequence = self
            .next_sequence
            .checked_add(1)
            .ok_or(ControlError::ApprovalJournal("the sequence is exhausted"))?;
        if let Err(error) = self.write_and_sync(&encoded) {
            self.poisoned = true;
            return Err(error);
        }
        self.bytes += encoded.len();
        self.events += 1;
        self.next_sequence = next_sequence;
        if let Some(change) = change {
            commit(&mut self.records, change, true);
        }
        Ok(())
    }

    /// Whether one more line of `encoded` bytes fits with `reserve` kept free.
    fn fits(&self, encoded: usize, reserve: usize) -> bool {
        let events = self
            .events
            .checked_add(1)
            .and_then(|total| total.checked_add(reserve));
        let bytes = reserve
            .checked_mul(RESERVE_EVENT_BYTES)
            .and_then(|reserved| reserved.checked_add(encoded))
            .and_then(|total| total.checked_add(self.bytes));
        matches!((events, bytes), (Some(events), Some(bytes))
            if events <= self.limits.max_events && bytes <= self.limits.max_bytes)
    }

    fn write_and_sync(&mut self, encoded: &[u8]) -> Result<(), ControlError> {
        if self.file.is_none() {
            let file = storage::open_locked_file(&self.directory.join(FILE_NAME), true)?;
            self.file = Some(file);
        }
        let Some(file) = self.file.as_mut() else {
            return Err(ControlError::ApprovalJournal("the active file is not open"));
        };
        file.seek(SeekFrom::End(0))?;
        #[cfg(test)]
        if self.fail_next_write {
            self.fail_next_write = false;
            return Err(ControlError::Io(io::Error::other(
                "injected approval journal write failure",
            )));
        }
        file.write_all(encoded)?;
        file.sync_all()?;
        if !self.directory_durable {
            storage::sync_parent_directory(&self.directory)?;
            self.directory_durable = true;
        }
        Ok(())
    }

    /// Move the active file's content to a durable archive, then empty it.
    ///
    /// Archives beyond the retention bound are removed first; while one cannot
    /// be removed, no new archive is made, so at most `max_archives + 1` ever
    /// exist. A failure before the rename leaves the active file untouched
    /// and the writer usable. From the rename on, a failure poisons the
    /// writer, because the archive may already be in place. Reopening
    /// completes the rotation when it is; otherwise the active file is
    /// unchanged and a later request rotates again. Pruning after the
    /// rotation is not fatal.
    fn rotate(&mut self) -> Result<(), ControlError> {
        self.prune()?;
        let events = u64::try_from(self.events)
            .map_err(|_| ControlError::ApprovalJournal("the event count is too large"))?;
        let first_sequence =
            self.next_sequence
                .checked_sub(events)
                .ok_or(ControlError::ApprovalJournal(
                    "the event count exceeds the sequence",
                ))?;
        let Some(file) = self.file.as_mut() else {
            return Err(ControlError::ApprovalJournal("the active file is not open"));
        };
        file.seek(SeekFrom::Start(0))?;
        let bytes = read_bounded(file, self.limits.max_bytes)?;
        let temp = self.directory.join(TEMP_NAME);
        #[cfg(test)]
        let fail_after_rename = std::mem::take(&mut self.fail_after_rename);
        if let Err(error) = stage_archive(&temp, &bytes) {
            if fs::remove_file(&temp).is_err() {
                // The next open removes a stale temporary.
            }
            return Err(error);
        }
        let directory = &self.directory;
        let renamed = omgcode_platform::journal::rename_noreplace(
            &temp,
            &archive_path(directory, first_sequence),
        )
        .map_err(ControlError::from)
        .and_then(|()| {
            #[cfg(test)]
            if fail_after_rename {
                return Err(ControlError::Io(io::Error::other(
                    "injected failure of the directory sync after the archive rename",
                )));
            }
            storage::sync_parent_directory(directory)?;
            file.set_len(0)?;
            file.sync_all()?;
            Ok(())
        });
        if let Err(error) = renamed {
            self.poisoned = true;
            return Err(error);
        }
        self.archives.push(first_sequence);
        // The active file is now the newest archive, and the previous newest
        // archive leaves the live window.
        self.records.retain(|live| live.in_active);
        for live in &mut self.records {
            live.in_active = false;
        }
        self.events = 0;
        self.bytes = 0;
        if self.prune().is_err() {
            // Retention only: one archive over the bound remains, and the next
            // rotation refuses to make another until it is removed.
        }
        Ok(())
    }

    /// Remove archives beyond the retention bound, oldest first.
    fn prune(&mut self) -> Result<(), ControlError> {
        while self.archives.len() > self.limits.max_archives {
            let Some(&oldest) = self.archives.first() else {
                break;
            };
            match fs::remove_file(archive_path(&self.directory, oldest)) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
            self.archives.remove(0);
            storage::sync_parent_directory(&self.directory)?;
        }
        Ok(())
    }

    /// Inject one write failure to exercise poisoning.
    #[cfg(test)]
    fn fail_next_write_for_test(&mut self) {
        self.fail_next_write = true;
    }

    /// Inject one failure of the next rotation's directory sync, just after
    /// its rename.
    #[cfg(test)]
    fn fail_after_rename_for_test(&mut self) {
        self.fail_after_rename = true;
    }
}

/// Validate one event against the live window and return its change. In the
/// newest archive (`strict` false) a decision or consumption whose request is
/// in an older archive is ignored and returns `None`.
fn plan(
    records: &[Live],
    event: &ApprovalEvent,
    strict: bool,
) -> Result<Option<Change>, ControlError> {
    let find = |approval_id: &Uuid| {
        records
            .iter()
            .position(|live| live.record.request.id == *approval_id)
    };
    match event {
        ApprovalEvent::Requested { request } => {
            validate_request(request)
                .map_err(|_| ControlError::ApprovalJournal("invalid approval request"))?;
            let pending = records
                .iter()
                .filter(|live| pending_at(&live.record, request.created_unix))
                .count();
            if find(&request.id).is_some() || pending >= MAX_PENDING_APPROVALS {
                return Err(ControlError::ApprovalJournal(
                    "duplicate or excessive approval request",
                ));
            }
            Ok(Some(Change::Add(ApprovalRecord {
                request: request.clone(),
                decision: None,
                writers_stopped: false,
                consumed: false,
            })))
        }
        ApprovalEvent::Decided {
            approval_id,
            decision,
            writers_stopped,
        } => {
            let Some(index) = find(approval_id) else {
                return unknown(strict, "decision for an unknown approval");
            };
            let record = &records[index].record;
            let file_write_approval = *decision == ApprovalDecision::Approved
                && record.request.operation == ApprovalOperation::FileWrite;
            if record.decision.is_some() || *writers_stopped != file_write_approval {
                return Err(ControlError::ApprovalJournal(
                    "duplicate decision, or a writers-stopped acknowledgement that does not fit it",
                ));
            }
            let mut record = record.clone();
            record.decision = Some(*decision);
            record.writers_stopped = *writers_stopped;
            Ok(Some(Change::Replace(index, record)))
        }
        ApprovalEvent::Consumed { approval_id } => {
            let Some(index) = find(approval_id) else {
                return unknown(strict, "consumption of an unknown approval");
            };
            let record = &records[index].record;
            if record.decision != Some(ApprovalDecision::Approved) || record.consumed {
                return Err(ControlError::ApprovalJournal(
                    "consumption requires an unused approved record",
                ));
            }
            let mut record = record.clone();
            record.consumed = true;
            Ok(Some(Change::Replace(index, record)))
        }
    }
}

fn unknown(strict: bool, reason: &'static str) -> Result<Option<Change>, ControlError> {
    if strict {
        Err(ControlError::ApprovalJournal(reason))
    } else {
        Ok(None)
    }
}

fn commit(records: &mut Vec<Live>, change: Change, in_active: bool) {
    match change {
        Change::Add(record) => records.push(Live { record, in_active }),
        Change::Replace(index, record) => {
            if let Some(live) = records.get_mut(index) {
                live.record = record;
            }
        }
    }
}

/// Replay one line of the newest archive (`in_active` false) or the active file.
fn replay(
    records: &mut Vec<Live>,
    event: &ApprovalEvent,
    in_active: bool,
) -> Result<(), ControlError> {
    if let Some(change) = plan(records, event, in_active)? {
        commit(records, change, in_active);
    }
    Ok(())
}

/// Lines the live window may still need once `change` is applied: two for a
/// pending, unexpired record and one for an approved, unconsumed, unexpired one.
fn reserve(records: &[Live], change: Option<&Change>, now_unix: u64) -> usize {
    let need = |record: &ApprovalRecord| {
        if record.request.expires_unix <= now_unix || record.consumed {
            0
        } else {
            match record.decision {
                None => 2,
                Some(ApprovalDecision::Approved) => 1,
                Some(ApprovalDecision::Denied) => 0,
            }
        }
    };
    let mut total: usize = records
        .iter()
        .enumerate()
        .map(|(index, live)| match change {
            Some(Change::Replace(changed, record)) if *changed == index => need(record),
            _ => need(&live.record),
        })
        .sum();
    if let Some(Change::Add(record)) = change {
        total += need(record);
    }
    total
}

fn encode_line(line: &JournalLine) -> Result<Vec<u8>, ControlError> {
    let mut encoded = serde_json::to_vec(line)
        .map_err(|_| ControlError::ApprovalJournal("an event cannot be encoded"))?;
    encoded.push(b'\n');
    if encoded.len() > MAX_EVENT_BYTES {
        return Err(ControlError::ApprovalJournal(
            "an event exceeds its size bound",
        ));
    }
    Ok(encoded)
}

/// The newest archive's bytes, lines, and last sequence.
struct Archive {
    last_sequence: u64,
    bytes: Vec<u8>,
    lines: Vec<JournalLine>,
}

fn archive_path(directory: &Path, first_sequence: u64) -> PathBuf {
    directory.join(format!(
        "{ARCHIVE_PREFIX}{first_sequence:020}{ARCHIVE_SUFFIX}"
    ))
}

/// Parse `approvals-v1.<20 digits>.jsonl`. Other names are not archives.
fn parse_archive_name(name: &str) -> Option<u64> {
    let digits = name
        .strip_prefix(ARCHIVE_PREFIX)?
        .strip_suffix(ARCHIVE_SUFFIX)?;
    if digits.len() != 20 || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// First sequences of every archive, oldest first.
fn archive_names(directory: &Path) -> Result<Vec<u64>, ControlError> {
    let mut names = Vec::new();
    for entry in fs::read_dir(directory)? {
        if let Some(first) = entry?.file_name().to_str().and_then(parse_archive_name) {
            names.push(first);
        }
    }
    names.sort_unstable();
    Ok(names)
}

fn read_archive(
    directory: &Path,
    first_sequence: u64,
    store_id: Uuid,
    limits: Limits,
) -> Result<Archive, ControlError> {
    let mut file = storage::open_read_only_file(&archive_path(directory, first_sequence))?;
    let bytes = read_bounded(&mut file, limits.max_bytes)?;
    let lines = parse_lines(&bytes, store_id, limits)?;
    let (Some(first), Some(last)) = (lines.first(), lines.last()) else {
        return Err(ControlError::ApprovalJournal("an archive is empty"));
    };
    if first.sequence != first_sequence {
        return Err(ControlError::ApprovalJournal(
            "an archive name does not match its first sequence",
        ));
    }
    let last_sequence = last.sequence;
    Ok(Archive {
        last_sequence,
        bytes,
        lines,
    })
}

/// Read a file of at most `limit` bytes, and one more to detect a larger one.
fn read_bounded(file: &mut File, limit: usize) -> Result<Vec<u8>, ControlError> {
    let bound = u64::try_from(limit.saturating_add(1))
        .map_err(|_| ControlError::ApprovalJournal("the size bound is too large"))?;
    let mut bytes = Vec::new();
    Read::by_ref(file).take(bound).read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(ControlError::ApprovalJournal(
            "a file exceeds its size bound",
        ));
    }
    Ok(bytes)
}

/// Strictly parse one file. Sequences must be consecutive within it.
fn parse_lines(
    bytes: &[u8],
    store_id: Uuid,
    limits: Limits,
) -> Result<Vec<JournalLine>, ControlError> {
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    let complete = bytes
        .strip_suffix(b"\n")
        .ok_or(ControlError::ApprovalJournal(
            "the final line is incomplete",
        ))?;
    let mut lines: Vec<JournalLine> = Vec::new();
    for raw in complete.split(|byte| *byte == b'\n') {
        if raw.is_empty() || raw.len() >= MAX_EVENT_BYTES || lines.len() >= limits.max_events {
            return Err(ControlError::ApprovalJournal("invalid line size or count"));
        }
        let value = storage::parse_strict_json(raw)
            .map_err(|_| ControlError::ApprovalJournal("invalid or duplicate JSON keys"))?;
        let line: JournalLine = serde_json::from_value(value)
            .map_err(|_| ControlError::ApprovalJournal("unsupported line shape"))?;
        let time = OffsetDateTime::parse(&line.time, &Rfc3339)
            .map_err(|_| ControlError::ApprovalJournal("invalid time"))?;
        if line.schema_version != SCHEMA_VERSION
            || !valid_uuid(line.store_id)
            || time.offset() != UtcOffset::UTC
            || line.sequence == 0
            || lines
                .last()
                .is_some_and(|previous| previous.sequence.checked_add(1) != Some(line.sequence))
        {
            return Err(ControlError::ApprovalJournal(
                "invalid envelope or sequence",
            ));
        }
        if line.store_id != store_id {
            return Err(ControlError::ApprovalJournal(
                "the journal belongs to another settings store",
            ));
        }
        lines.push(line);
    }
    Ok(lines)
}

/// Write and sync the archive's bytes to the temporary file. Nothing else is
/// changed, so a failure here leaves the journal as it was.
fn stage_archive(temp: &Path, bytes: &[u8]) -> Result<(), ControlError> {
    let mut staged = storage::open_locked_file(temp, true)?;
    staged.write_all(bytes)?;
    staged.sync_all()?;
    // Windows denies renaming a file with an open handle; `staged` is closed
    // when this function returns, before the rename.
    Ok(())
}

#[cfg(test)]
mod tests;
