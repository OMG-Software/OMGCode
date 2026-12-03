use super::*;

use crate::policy::WorkspaceId;

const NOW: u64 = 1_000_000;
const DIGEST: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

/// Eight lines per file, so a few requests reach rotation.
const SMALL: Limits = Limits {
    max_events: 8,
    max_bytes: 1024 * 1024,
    max_archives: 2,
};

fn request(operation: ApprovalOperation) -> ApprovalRequest {
    ApprovalRequest {
        id: Uuid::new_v4(),
        session_id: Uuid::new_v4(),
        workspace_id: WorkspaceId::fresh(),
        operation,
        request_sha256: DIGEST.into(),
        summary: "Run the project build".into(),
        settings_revision: 3,
        created_unix: NOW,
        expires_unix: NOW + 900,
    }
}

fn requested(request: &ApprovalRequest) -> ApprovalEvent {
    ApprovalEvent::Requested {
        request: request.clone(),
    }
}

fn decided(request: &ApprovalRequest, decision: ApprovalDecision) -> ApprovalEvent {
    ApprovalEvent::Decided {
        approval_id: request.id,
        decision,
        writers_stopped: false,
    }
}

fn consumed(request: &ApprovalRequest) -> ApprovalEvent {
    ApprovalEvent::Consumed {
        approval_id: request.id,
    }
}

fn names(directory: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(directory)
        .expect("directory")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    names
}

fn archive_name(first_sequence: u64) -> String {
    format!("approvals-v1.{first_sequence:020}.jsonl")
}

/// An absent journal reads as empty and writes nothing until its first event.
#[test]
fn an_absent_journal_opens_empty_and_the_first_event_creates_it() {
    let directory = tempfile::tempdir().expect("directory");
    let store_id = Uuid::new_v4();
    let mut journal =
        ApprovalJournal::open(directory.path(), store_id, DEFAULT_LIMITS).expect("open");
    assert_eq!(journal.records().count(), 0);
    assert!(
        names(directory.path()).is_empty(),
        "reading creates no file"
    );

    let first = request(ApprovalOperation::Command);
    journal.append(requested(&first), NOW).expect("request");
    drop(journal);
    assert_eq!(names(directory.path()), ["approvals-v1.jsonl"]);
    let text = fs::read_to_string(directory.path().join("approvals-v1.jsonl")).expect("journal");
    let expected = format!(r#"{{"schema_version":1,"store_id":"{store_id}","sequence":1,"time":"#);
    assert!(text.starts_with(&expected), "{text}");
    assert!(
        text.contains(r#""event":{"type":"approval_requested","payload":{"request":"#),
        "{text}"
    );
    let journal =
        ApprovalJournal::open(directory.path(), store_id, DEFAULT_LIMITS).expect("reopen");
    assert!(journal.record(first.id).is_some());
}

/// A request that does not fit rotates the journal. A record in the newest
/// archive can still be decided and consumed; after a second rotation it is
/// unknown, and replay ignores the newest archive's decisions for it.
#[test]
fn a_record_stays_live_for_one_rotation_and_then_fails_closed() {
    let directory = tempfile::tempdir().expect("directory");
    let store_id = Uuid::new_v4();
    let mut journal = ApprovalJournal::open(directory.path(), store_id, SMALL).expect("open");
    let [first, second, third] = [(); 3].map(|()| request(ApprovalOperation::Command));
    // One line plus a reserve of two per pending record: 3, then 6, and the
    // third request needs 9 of 8 lines, so it rotates.
    journal.append(requested(&first), NOW).expect("first");
    journal.append(requested(&second), NOW).expect("second");
    journal
        .append(requested(&third), NOW)
        .expect("third rotates");
    assert_eq!(
        names(directory.path()),
        [archive_name(1).as_str(), "approvals-v1.jsonl"]
    );
    journal
        .append(decided(&first, ApprovalDecision::Approved), NOW)
        .expect("a record in the newest archive can be decided");
    journal.append(consumed(&first), NOW).expect("and consumed");
    journal
        .append(decided(&second, ApprovalDecision::Denied), NOW)
        .expect("deny");
    journal
        .append(decided(&third, ApprovalDecision::Denied), NOW)
        .expect("deny");
    let fourth = request(ApprovalOperation::Command);
    journal.append(requested(&fourth), NOW).expect("fourth");
    let fifth = request(ApprovalOperation::Command);
    journal
        .append(requested(&fifth), NOW)
        .expect("fifth rotates again");
    // The second archive starts with the third request, sequence 3.
    assert_eq!(
        names(directory.path()),
        [
            archive_name(1).as_str(),
            archive_name(3).as_str(),
            "approvals-v1.jsonl"
        ]
    );
    for gone in [&first, &second] {
        assert!(journal.record(gone.id).is_none(), "left the live window");
    }
    for live in [&third, &fourth, &fifth] {
        assert!(journal.record(live.id).is_some(), "still in the window");
    }
    assert!(
        journal.append(consumed(&first), NOW).is_err(),
        "a record outside the window cannot be used"
    );
    drop(journal);

    let journal = ApprovalJournal::open(directory.path(), store_id, SMALL).expect("reopen");
    let ids: Vec<Uuid> = journal.records().map(|record| record.request.id).collect();
    assert_eq!(ids, [third.id, fourth.id, fifth.id]);
    assert_eq!(
        journal.record(third.id).and_then(|record| record.decision),
        Some(ApprovalDecision::Denied)
    );
}

/// Only the newest archives are kept.
#[test]
fn rotation_keeps_only_the_newest_archives() {
    let directory = tempfile::tempdir().expect("directory");
    let mut journal = ApprovalJournal::open(directory.path(), Uuid::new_v4(), SMALL).expect("open");
    for _ in 0..12 {
        let next = request(ApprovalOperation::Command);
        journal.append(requested(&next), NOW).expect("request");
        journal
            .append(decided(&next, ApprovalDecision::Denied), NOW)
            .expect("deny");
    }
    // Each file holds three request-and-deny pairs before the fourth request
    // rotates it, so archives start at 1, 7, and 13, and the oldest is gone.
    assert_eq!(
        names(directory.path()),
        [
            archive_name(7),
            archive_name(13),
            "approvals-v1.jsonl".to_owned()
        ]
    );
}

/// A decision or consumption never rotates: requests keep room for them.
#[test]
fn decisions_use_the_room_requests_reserved() {
    let directory = tempfile::tempdir().expect("directory");
    let mut journal = ApprovalJournal::open(directory.path(), Uuid::new_v4(), SMALL).expect("open");
    let [first, second] = [(); 2].map(|()| request(ApprovalOperation::Command));
    journal.append(requested(&first), NOW).expect("first");
    journal.append(requested(&second), NOW).expect("second");
    for record in [&first, &second] {
        journal
            .append(decided(record, ApprovalDecision::Approved), NOW)
            .expect("approve");
        journal.append(consumed(record), NOW).expect("consume");
    }
    assert_eq!(journal.events, 6);
    assert_eq!(journal.archives.len(), 0, "no decision rotated");
}

/// After a rotation the largest reserve, a full newest archive of approved
/// records and the most pending ones, still leaves room for a request.
#[test]
fn after_a_rotation_the_largest_reserve_fits_a_request() {
    let live = |decision| Live {
        record: ApprovalRecord {
            request: request(ApprovalOperation::Command),
            decision,
            writers_stopped: false,
            consumed: false,
        },
        in_active: false,
    };
    // Each approved record in the newest archive used two of its lines.
    let mut records: Vec<Live> = (0..DEFAULT_LIMITS.max_events / 2)
        .map(|_| live(Some(ApprovalDecision::Approved)))
        .collect();
    records.extend((0..MAX_PENDING_APPROVALS).map(|_| live(None)));
    let change = Change::Add(live(None).record);
    let reserved = reserve(&records, Some(&change), NOW);
    assert_eq!(reserved, 1024 + 2 * (MAX_PENDING_APPROVALS + 1));
    let directory = tempfile::tempdir().expect("directory");
    let journal =
        ApprovalJournal::open(directory.path(), Uuid::new_v4(), DEFAULT_LIMITS).expect("open");
    assert!(journal.fits(MAX_EVENT_BYTES, reserved));
}

/// The reserve per line covers the largest decision and consumption, and the
/// largest request fits one line.
#[test]
fn the_line_bounds_cover_the_largest_events() {
    let mut largest = request(ApprovalOperation::FileWrite);
    largest.summary = "\"".repeat(super::super::MAX_APPROVAL_SUMMARY_BYTES);
    let line = |event| JournalLine {
        schema_version: SCHEMA_VERSION,
        store_id: Uuid::new_v4(),
        sequence: u64::MAX,
        time: "2026-12-02T23:59:59.999999999Z".into(),
        event,
    };
    let decision = ApprovalEvent::Decided {
        approval_id: largest.id,
        decision: ApprovalDecision::Approved,
        writers_stopped: true,
    };
    for small in [decision, consumed(&largest)] {
        let encoded = encode_line(&line(small)).expect("encode");
        assert!(encoded.len() <= RESERVE_EVENT_BYTES, "{}", encoded.len());
    }
    encode_line(&line(requested(&largest))).expect("the largest request fits one line");
}

/// Only an approved `file_write` decision carries the acknowledgement, and it
/// must. The journal has no earlier record shape.
#[test]
fn the_writers_stopped_acknowledgement_must_match_the_decision() {
    let directory = tempfile::tempdir().expect("directory");
    let mut journal =
        ApprovalJournal::open(directory.path(), Uuid::new_v4(), DEFAULT_LIMITS).expect("open");
    let edit = request(ApprovalOperation::FileWrite);
    let command = request(ApprovalOperation::Command);
    for record in [&edit, &command] {
        journal.append(requested(record), NOW).expect("request");
    }
    let refused = [
        (&edit, ApprovalDecision::Approved, false),
        (&edit, ApprovalDecision::Denied, true),
        (&command, ApprovalDecision::Approved, true),
    ];
    for (record, decision, writers_stopped) in refused {
        let event = ApprovalEvent::Decided {
            approval_id: record.id,
            decision,
            writers_stopped,
        };
        assert!(
            matches!(
                journal.append(event, NOW),
                Err(ControlError::ApprovalJournal(_))
            ),
            "{:?} {decision:?} {writers_stopped}",
            record.operation
        );
    }
    journal
        .append(
            ApprovalEvent::Decided {
                approval_id: edit.id,
                decision: ApprovalDecision::Approved,
                writers_stopped: true,
            },
            NOW,
        )
        .expect("an acknowledged file_write approval");
}

/// Opening removes a stale temporary file and completes a rotation that
/// stopped after the archive was written and before the active file emptied.
#[test]
fn opening_completes_an_interrupted_rotation() {
    let directory = tempfile::tempdir().expect("directory");
    let store_id = Uuid::new_v4();
    let mut journal = ApprovalJournal::open(directory.path(), store_id, SMALL).expect("open");
    let first = request(ApprovalOperation::Command);
    journal.append(requested(&first), NOW).expect("request");
    drop(journal);
    let active = directory.path().join("approvals-v1.jsonl");
    fs::copy(&active, directory.path().join(archive_name(1))).expect("archive");
    fs::write(
        directory.path().join("approvals-v1.rotating.tmp"),
        b"partial",
    )
    .expect("temp");

    let mut journal = ApprovalJournal::open(directory.path(), store_id, SMALL).expect("reopen");
    assert_eq!(fs::metadata(&active).expect("active").len(), 0);
    assert!(!directory.path().join("approvals-v1.rotating.tmp").exists());
    assert!(journal.record(first.id).is_some(), "the archive is live");
    journal
        .append(decided(&first, ApprovalDecision::Denied), NOW)
        .expect("decide");
    assert_eq!(journal.next_sequence, 3);
}

/// A recovery whose directory sync fails changes neither copy, and a later
/// open completes it.
#[test]
fn a_recovery_whose_directory_sync_fails_changes_nothing() {
    let directory = tempfile::tempdir().expect("directory");
    let store_id = Uuid::new_v4();
    let mut journal = ApprovalJournal::open(directory.path(), store_id, SMALL).expect("open");
    let first = request(ApprovalOperation::Command);
    journal.append(requested(&first), NOW).expect("request");
    drop(journal);
    let active = directory.path().join("approvals-v1.jsonl");
    let archive = directory.path().join(archive_name(1));
    fs::copy(&active, &archive).expect("archive");
    let bytes = fs::read(&active).expect("active");

    FAIL_RECOVERY_SYNC.with(|fail| fail.set(true));
    assert!(matches!(
        ApprovalJournal::open(directory.path(), store_id, SMALL),
        Err(ControlError::Io(_))
    ));
    assert_eq!(fs::read(&active).expect("active"), bytes);
    assert_eq!(fs::read(&archive).expect("archive"), bytes);

    let journal = ApprovalJournal::open(directory.path(), store_id, SMALL).expect("reopen");
    assert_eq!(fs::metadata(&active).expect("active").len(), 0);
    assert!(journal.record(first.id).is_some(), "the archive is live");
}

/// An interrupted rotation is completed only after its records pass replay:
/// identical copies that replay refuses are both left as they were.
#[test]
fn an_interrupted_rotation_that_fails_replay_changes_nothing() {
    let directory = tempfile::tempdir().expect("directory");
    let store_id = Uuid::new_v4();
    let mut journal = ApprovalJournal::open(directory.path(), store_id, SMALL).expect("open");
    let first = request(ApprovalOperation::Command);
    journal.append(requested(&first), NOW).expect("request");
    journal
        .append(decided(&first, ApprovalDecision::Denied), NOW)
        .expect("deny");
    drop(journal);
    // A second decision for the same request parses but cannot replay.
    let duplicate = encode_line(&JournalLine {
        schema_version: SCHEMA_VERSION,
        store_id,
        sequence: 3,
        time: "2026-12-03T00:00:00Z".into(),
        event: decided(&first, ApprovalDecision::Approved),
    })
    .expect("encode");
    let active = directory.path().join("approvals-v1.jsonl");
    let mut bytes = fs::read(&active).expect("active");
    bytes.extend_from_slice(&duplicate);
    fs::write(&active, &bytes).expect("active");
    fs::write(directory.path().join(archive_name(1)), &bytes).expect("archive");

    assert!(matches!(
        ApprovalJournal::open(directory.path(), store_id, SMALL),
        Err(ControlError::ApprovalJournal(
            "duplicate decision, or a writers-stopped acknowledgement that does not fit it"
        ))
    ));
    assert_eq!(fs::read(&active).expect("active"), bytes);
    assert_eq!(
        fs::read(directory.path().join(archive_name(1))).expect("archive"),
        bytes
    );
}

/// Opening refuses, and never repairs, a journal it cannot trust.
#[test]
fn opening_refuses_an_inconsistent_journal() {
    let store_id = Uuid::new_v4();
    let rotated = || {
        let directory = tempfile::tempdir().expect("directory");
        let mut journal = ApprovalJournal::open(directory.path(), store_id, SMALL).expect("open");
        let [first, second, third] = [(); 3].map(|()| request(ApprovalOperation::Command));
        for record in [&first, &second, &third] {
            journal.append(requested(record), NOW).expect("request");
        }
        directory
    };
    let refuses = |directory: &Path, id: Uuid| {
        matches!(
            ApprovalJournal::open(directory, id, SMALL),
            Err(ControlError::ApprovalJournal(_))
        )
    };

    let other_store = rotated();
    assert!(
        refuses(other_store.path(), Uuid::new_v4()),
        "another settings store's journal"
    );

    let missing_active = rotated();
    fs::remove_file(missing_active.path().join("approvals-v1.jsonl")).expect("remove");
    assert!(
        refuses(missing_active.path(), store_id),
        "a missing active file"
    );

    let overlap = rotated();
    let active = fs::read(overlap.path().join("approvals-v1.jsonl")).expect("active");
    let archive = overlap.path().join(archive_name(1));
    let mut differing = fs::read(&archive).expect("archive");
    differing.extend_from_slice(&active);
    fs::write(overlap.path().join("approvals-v1.jsonl"), &differing).expect("overlap");
    assert!(
        refuses(overlap.path(), store_id),
        "an overlapping, differing file"
    );

    let gap = rotated();
    let active_path = gap.path().join("approvals-v1.jsonl");
    let text = fs::read_to_string(&active_path).expect("active");
    fs::write(
        &active_path,
        text.replace("\"sequence\":3", "\"sequence\":4"),
    )
    .expect("gap");
    assert!(refuses(gap.path(), store_id), "a sequence gap");

    let torn = rotated();
    let torn_path = torn.path().join("approvals-v1.jsonl");
    let mut bytes = fs::read(&torn_path).expect("active");
    bytes.pop();
    fs::write(&torn_path, &bytes).expect("torn");
    assert!(refuses(torn.path(), store_id), "an incomplete final line");

    let unknown = tempfile::tempdir().expect("directory");
    let line = JournalLine {
        schema_version: SCHEMA_VERSION,
        store_id,
        sequence: 1,
        time: "2026-12-02T00:00:00Z".into(),
        event: consumed(&request(ApprovalOperation::Command)),
    };
    fs::write(
        unknown.path().join("approvals-v1.jsonl"),
        encode_line(&line).expect("encode"),
    )
    .expect("unknown");
    assert!(
        refuses(unknown.path(), store_id),
        "the active file names an unknown approval"
    );
}

/// A failed write poisons the writer and records nothing.
#[test]
fn a_failed_write_poisons_the_writer() {
    let directory = tempfile::tempdir().expect("directory");
    let store_id = Uuid::new_v4();
    let mut journal =
        ApprovalJournal::open(directory.path(), store_id, DEFAULT_LIMITS).expect("open");
    let first = request(ApprovalOperation::Command);
    journal.fail_next_write_for_test();
    assert!(matches!(
        journal.append(requested(&first), NOW),
        Err(ControlError::Io(_))
    ));
    assert!(journal.record(first.id).is_none());
    assert!(matches!(
        journal.append(requested(&first), NOW),
        Err(ControlError::ApprovalJournal(_))
    ));
    drop(journal);
    let journal =
        ApprovalJournal::open(directory.path(), store_id, DEFAULT_LIMITS).expect("reopen");
    assert!(journal.record(first.id).is_none());
}

/// A failure after the archive is renamed into place, such as a failed
/// directory sync, poisons the writer instead of leaving it to retry a
/// rotation whose archive already exists. Reopening completes the rotation.
#[test]
fn a_failure_after_the_archive_rename_poisons_the_writer() {
    let directory = tempfile::tempdir().expect("directory");
    let store_id = Uuid::new_v4();
    let mut journal = ApprovalJournal::open(directory.path(), store_id, SMALL).expect("open");
    let [first, second, third] = [(); 3].map(|()| request(ApprovalOperation::Command));
    journal.append(requested(&first), NOW).expect("first");
    journal.append(requested(&second), NOW).expect("second");
    // The third request needs a rotation, which fails after its rename.
    journal.fail_after_rename_for_test();
    assert!(matches!(
        journal.append(requested(&third), NOW),
        Err(ControlError::Io(_))
    ));
    assert_eq!(
        names(directory.path()),
        [archive_name(1), "approvals-v1.jsonl".to_owned()]
    );
    assert!(matches!(
        journal.append(requested(&third), NOW),
        Err(ControlError::ApprovalJournal("the writer is poisoned"))
    ));
    drop(journal);
    let mut journal = ApprovalJournal::open(directory.path(), store_id, SMALL).expect("reopen");
    assert!(journal.record(first.id).is_some());
    assert!(journal.record(second.id).is_some());
    journal
        .append(requested(&third), NOW)
        .expect("the reopened writer records the request");
    assert!(journal.record(third.id).is_some());
}

/// While an archive beyond the bound cannot be removed, no rotation makes
/// another, so a persistent removal failure cannot grow the journal.
#[test]
fn a_rotation_makes_no_archive_while_an_old_one_cannot_be_removed() {
    fn request_and_deny(journal: &mut ApprovalJournal) -> Result<(), ControlError> {
        let next = request(ApprovalOperation::Command);
        journal.append(requested(&next), NOW)?;
        journal.append(decided(&next, ApprovalDecision::Denied), NOW)
    }
    fn archives(directory: &Path) -> Vec<String> {
        names(directory)
            .into_iter()
            .filter(|name| name != "approvals-v1.jsonl")
            .collect()
    }
    let directory = tempfile::tempdir().expect("directory");
    let mut journal = ApprovalJournal::open(directory.path(), Uuid::new_v4(), SMALL).expect("open");
    while archives(directory.path()).len() < SMALL.max_archives {
        request_and_deny(&mut journal).expect("fill");
    }
    // A non-empty folder in place of the oldest archive cannot be removed as
    // a file on either platform.
    let oldest = directory.path().join(&archives(directory.path())[0]);
    fs::remove_file(&oldest).expect("remove archive");
    fs::create_dir(&oldest).expect("blocker");
    fs::write(oldest.join("held"), b"x").expect("blocker content");
    let refused = (0..32).find_map(|_| request_and_deny(&mut journal).err());
    assert!(
        matches!(refused, Some(ControlError::Io(_))),
        "a request that needs a rotation is refused: {refused:?}"
    );
    assert_eq!(archives(directory.path()).len(), SMALL.max_archives + 1);
    // The refusal changed nothing, so once the old archive can be removed the
    // same request rotates, and retention returns to the bound.
    fs::remove_dir_all(&oldest).expect("remove blocker");
    request_and_deny(&mut journal).expect("rotates again");
    assert_eq!(archives(directory.path()).len(), SMALL.max_archives);
}
