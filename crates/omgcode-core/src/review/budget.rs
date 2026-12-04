//! The room the manifest and `pr/files.txt` have, kept while the fetch builds them.
//!
//! `review.json` and `pr/files.txt` each pass through the file broker's 1 MiB
//! limit, and a changed file's record holds two host paths and up to two
//! notes. A thousand such records can pass 1 MiB, and the fetch would then
//! fail after every download. The fetch asks this budget before it downloads a
//! file whether the file's worst record still fits, and, after the download,
//! drops the notes of a record that no longer fits. A file that cannot fit
//! even without notes ends the list, which the manifest then marks partial.

use super::adapter::RawFile;
use super::fetch::files_line;
use super::model::{
    ChangedFile, DiffRecord, MAX_MANIFEST_BYTES, Outcome, ReportedPaths, VersionRecord,
    recordable_path,
};

/// Room kept in the manifest for everything but its changed files: the host
/// reference, the repositories, the title, the author, the state, the commits,
/// and the tree record, with every JSON escape at its worst.
const HEADER_RESERVE: usize = 16 * 1024;

/// What the changed files may add up to in `review.json`.
pub const MANIFEST_FILES_BUDGET: usize = MAX_MANIFEST_BYTES - HEADER_RESERVE;

/// What `pr/files.txt` may add up to: the file broker's limit.
pub const FILES_TEXT_BUDGET: usize = 1024 * 1024;

/// The longest failure code a version records, which no code reaches.
const WORST_CODE_BYTES: usize = 64;

/// How much of each limit the recorded files have used.
#[derive(Clone, Copy, Debug, Default)]
pub struct RecordBudget {
    manifest: usize,
    files_text: usize,
}

/// What a record adds to `review.json` and `pr/files.txt`, in bytes.
#[derive(Clone, Copy, Debug)]
struct Cost {
    manifest: usize,
    files_text: usize,
}

impl RecordBudget {
    /// Whether the record of a file with this listing could still be kept, at
    /// its largest without notes. Called before the file is downloaded.
    pub fn admits(&self, number: u32, raw: &RawFile) -> bool {
        let worst = ChangedFile {
            number,
            status: raw.status,
            old_path: raw.old_path.as_deref().and_then(recordable_path),
            new_path: raw.new_path.as_deref().and_then(recordable_path),
            reported: raw.reported.as_ref().and_then(|paths| {
                // The pair the host sent, each kept only if it can be recorded,
                // as the fetch records it.
                let reported = ReportedPaths {
                    old_path: paths.old_path.as_deref().and_then(recordable_path),
                    new_path: paths.new_path.as_deref().and_then(recordable_path),
                };
                (reported != ReportedPaths::default()).then_some(reported)
            }),
            base: raw.status.has_base().then(worst_version),
            head: raw.status.has_head().then(worst_version),
            diff: Some(DiffRecord {
                outcome: Outcome::BudgetExhausted,
                added: u32::MAX,
                removed: u32::MAX,
            }),
        };
        self.fits(cost(&worst))
    }

    /// Count `file`, which [`admits`](Self::admits) let in. A record that no
    /// longer fits loses its notes (the link target or submodule commit, which
    /// its outcome still names), and then fits.
    pub fn take(&mut self, file: &mut ChangedFile) {
        let mut used = cost(file);
        if !self.fits(used) {
            for record in [&mut file.base, &mut file.head].into_iter().flatten() {
                record.note = None;
            }
            used = cost(file);
        }
        self.manifest += used.manifest;
        self.files_text += used.files_text;
    }

    fn fits(&self, used: Cost) -> bool {
        self.manifest.saturating_add(used.manifest) <= MANIFEST_FILES_BUDGET
            && self.files_text.saturating_add(used.files_text) <= FILES_TEXT_BUDGET
    }
}

/// A version record with the longest outcome, code, and byte count a version
/// takes, and no note.
fn worst_version() -> VersionRecord {
    VersionRecord {
        outcome: Outcome::UnportablePath,
        code: Some("x".repeat(WORST_CODE_BYTES)),
        bytes: u64::MAX,
        note: None,
    }
}

/// The two sizes of `file`'s record: its JSON in `review.json`, with the comma
/// that follows it, and its line in `pr/files.txt`.
fn cost(file: &ChangedFile) -> Cost {
    Cost {
        manifest: serde_json::to_vec(file).map_or(usize::MAX, |bytes| bytes.len() + 1),
        files_text: files_line(file).len(),
    }
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use super::*;
    use crate::review::fetch::files_text;
    use crate::review::model::{
        FileStatus, MANIFEST_FORMAT, MAX_NOTE_BYTES, MAX_RECORDED_PATH_BYTES, Manifest, TreeRecord,
        host_ref,
    };
    use crate::review_host::ReviewHostKind;

    /// A path of exactly `MAX_RECORDED_PATH_BYTES` bytes whose last part is the number.
    fn long_path(number: u32) -> String {
        let tail = format!("/{number:04}.lnk");
        format!("{}{tail}", "d".repeat(MAX_RECORDED_PATH_BYTES - tail.len()))
    }

    /// A note that fills its limit with characters `display_text` escapes, and
    /// that JSON then escapes again.
    fn long_note() -> String {
        let note = "\\u{000A}".repeat(MAX_NOTE_BYTES / 8);
        assert_eq!(note.len(), MAX_NOTE_BYTES);
        note
    }

    fn raw(number: u32) -> RawFile {
        RawFile {
            status: FileStatus::Modified,
            old_path: Some(long_path(number)),
            new_path: Some(long_path(number)),
            reported: None,
        }
    }

    fn record(number: u32, with_notes: bool) -> ChangedFile {
        let version = || {
            let mut record = VersionRecord::without(Outcome::Link);
            if with_notes {
                record.note = Some(long_note());
            }
            record
        };
        ChangedFile {
            number,
            status: FileStatus::Modified,
            old_path: Some(long_path(number)),
            new_path: Some(long_path(number)),
            reported: None,
            base: Some(version()),
            head: Some(version()),
            diff: None,
        }
    }

    /// A manifest header at the largest each of its fields can be.
    fn manifest(files: Vec<ChangedFile>) -> Manifest {
        Manifest {
            format: MANIFEST_FORMAT,
            review_id: Uuid::new_v4(),
            host: host_ref(
                Uuid::new_v4(),
                &"n".repeat(64),
                ReviewHostKind::AzureDevOpsServer,
                &format!("https://{}", "h".repeat(2_040)),
            ),
            target_repository: format!("{}/r", "\\".repeat(1_000)),
            source_repository: format!("{}/r", "\"".repeat(1_000)),
            pull_request: u64::MAX,
            title: "\\u{000A}".repeat(512 / 8),
            author: "\\u{000A}".repeat(200 / 8),
            state: "\\u{000A}".repeat(200 / 8),
            base_commit: "0".repeat(64),
            head_commit: "1".repeat(64),
            total_files: Some(u32::MAX),
            partial: true,
            tree: TreeRecord {
                entries: u32::MAX,
                listed: u32::MAX,
                complete: false,
            },
            diff_refs: None,
            files,
        }
    }

    #[test]
    fn a_thousand_records_with_the_longest_paths_and_notes_pass_both_limits_unbudgeted() {
        // The arithmetic the budget exists for: without it, this review fails late.
        let files: Vec<ChangedFile> = (1..=1_000).map(|number| record(number, true)).collect();
        let manifest_files: usize = files.iter().map(|file| cost(file).manifest).sum();
        let text: usize = files.iter().map(|file| cost(file).files_text).sum();
        assert!(
            manifest_files > MANIFEST_FILES_BUDGET || text > FILES_TEXT_BUDGET,
            "{manifest_files} bytes of JSON, {text} bytes of text"
        );
    }

    #[test]
    fn the_budget_keeps_the_worst_case_inside_both_limits_and_ends_the_list() {
        let mut budget = RecordBudget::default();
        let mut files = Vec::new();
        for number in 1..=1_000 {
            if !budget.admits(number, &raw(number)) {
                break;
            }
            let mut file = record(number, true);
            budget.take(&mut file);
            files.push(file);
        }
        assert!(files.len() < 1_000, "the list ended at {}", files.len());
        assert!(files.len() > 500, "the list kept {}", files.len());
        // A file that was not admitted had no room even without its notes.
        let text = files_text(&files);
        assert!(text.len() <= FILES_TEXT_BUDGET, "{} bytes", text.len());
        let bytes = manifest(files)
            .to_bytes()
            .expect("the manifest fits its limit");
        assert!(bytes.len() <= MAX_MANIFEST_BYTES, "{} bytes", bytes.len());
    }

    #[test]
    fn a_path_of_control_characters_counts_at_its_escaped_size() {
        // JSON writes each of these as six bytes (a backslash, `u`, and four
        // digits), so the longest such path takes six times the bytes it has.
        // The budget measures the record as it is written, not its paths' text.
        let path = "\u{1}".repeat(MAX_RECORDED_PATH_BYTES);
        let mut budget = RecordBudget::default();
        let mut files = Vec::new();
        for number in 1..=1_000 {
            let listing = RawFile {
                status: FileStatus::Modified,
                old_path: Some(path.clone()),
                new_path: Some(path.clone()),
                reported: None,
            };
            if !budget.admits(number, &listing) {
                break;
            }
            let mut file = ChangedFile {
                old_path: listing.old_path,
                new_path: listing.new_path,
                ..record(number, true)
            };
            budget.take(&mut file);
            files.push(file);
        }
        // Plain paths of this length keep more than 500 records; these escape
        // to about 3 KiB a record.
        assert!(files.len() < 400, "the list kept {}", files.len());
        assert!(files.len() > 50, "the list kept {}", files.len());
        let text = files_text(&files);
        assert!(text.len() <= FILES_TEXT_BUDGET, "{} bytes", text.len());
        let bytes = manifest(files)
            .to_bytes()
            .expect("the manifest fits its limit");
        assert!(bytes.len() <= MAX_MANIFEST_BYTES, "{} bytes", bytes.len());
    }

    #[test]
    fn a_record_that_no_longer_fits_with_its_notes_keeps_the_record_without_them() {
        // One byte too little room for the record with its notes, and room for
        // the worst record without them: the case between the two checks.
        let with_notes = cost(&record(1, true));
        let mut budget = RecordBudget {
            manifest: MANIFEST_FILES_BUDGET - (with_notes.manifest - 1),
            files_text: 0,
        };
        assert!(
            budget.admits(1, &raw(1)),
            "the worst record without notes fits"
        );
        let mut file = record(1, true);
        budget.take(&mut file);
        for version in [&file.base, &file.head] {
            assert!(
                version
                    .as_ref()
                    .is_some_and(|version| version.note.is_none())
            );
        }
        assert!(
            budget.manifest <= MANIFEST_FILES_BUDGET,
            "{}",
            budget.manifest
        );
        // The record is still the file's: its paths and outcomes are kept.
        assert_eq!(file.old_path, Some(long_path(1)));
        assert_eq!(
            file.base.as_ref().map(|version| version.outcome),
            Some(Outcome::Link)
        );
    }

    #[test]
    fn the_host_reported_paths_of_a_record_count_toward_the_room_it_needs() {
        let plain = raw(1);
        let mut reported = raw(1);
        reported.reported = Some(ReportedPaths {
            old_path: Some(long_path(1)),
            new_path: Some(long_path(1)),
        });
        // The least room, in bytes, at which the file is admitted.
        let needs = |listing: &RawFile| {
            (0..8_192)
                .find(|room| {
                    RecordBudget {
                        manifest: MANIFEST_FILES_BUDGET - room,
                        files_text: 0,
                    }
                    .admits(1, listing)
                })
                .expect("a room that admits the file")
        };
        assert!(
            needs(&reported) >= needs(&plain) + 2 * MAX_RECORDED_PATH_BYTES,
            "{} against {}",
            needs(&reported),
            needs(&plain)
        );
    }

    #[test]
    fn short_records_are_all_admitted_and_keep_their_notes() {
        let mut budget = RecordBudget::default();
        for number in 1..=1_000 {
            let listing = RawFile {
                status: FileStatus::Modified,
                old_path: Some(format!("src/{number}.rs")),
                new_path: Some(format!("src/{number}.rs")),
                reported: None,
            };
            assert!(budget.admits(number, &listing), "{number}");
            let mut file = ChangedFile {
                number,
                status: FileStatus::Modified,
                old_path: listing.old_path.clone(),
                new_path: listing.new_path.clone(),
                reported: None,
                base: Some(VersionRecord::with_note(Outcome::Link, "target")),
                head: Some(VersionRecord::with_note(Outcome::Link, "target")),
                diff: None,
            };
            budget.take(&mut file);
            assert!(
                file.base.is_some_and(|base| base.note.is_some()),
                "{number}"
            );
        }
    }
}
