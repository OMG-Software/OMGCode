//! Tests for the desktop review commands (ADR-0144).
//!
//! They use the real control journal, the real session journals and index, and
//! the real native credential store for the one review host each fixture
//! records. No test reaches a host: an address that no recorded host
//! recognises, or a skill that is not registered, ends a start before its
//! first request, and the operation table is otherwise driven with closures
//! that wait for a flag. A review session is made the way core makes one,
//! through the session journal's own constructors, without a fetch.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use omgcode_core::control::{
    ControlStore, CredentialId, CredentialStore, NewReviewHost, ReviewCloseReason, Secret,
    SkillScope, SkillSetting,
};
use omgcode_core::policy::WorkspaceId;
use omgcode_core::review::error::ReviewError as StartError;
use omgcode_core::review::fetch::FetchProgress;
use omgcode_core::review::model::{MANIFEST_FORMAT, Manifest, TreeRecord, host_ref};
use omgcode_core::review::start::StartedReview;
use omgcode_core::review::url::{MAX_URL_BYTES, UrlRefusal};
use omgcode_core::review_host::ReviewHostKind;
use omgcode_core::session::{
    ReviewClosed, ReviewHostRef, ReviewSkillBinding, ReviewStarted, SessionJournal,
};
use omgcode_core::skills::{SkillName, SkillPurpose};
use omgcode_core::turn::{ApprovalWaitSlot, CancelToken};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::super::settings_changes::{ChangeGuard, Confirmation, FolderPurpose, SettingsPrompt};
use super::super::terminal::TerminalOpenRequest;
use super::super::turns::SlotState;
use super::super::wire::{
    ReviewHostRemoveRequest, ReviewHostTokenRequest, ReviewMark, ReviewOperation,
    ReviewOperationRequest, ReviewOperationState, ReviewProgressView, ReviewStartRequest,
    SearchRequest, SessionRequest, SessionSetupChoice, SessionTree, TranscriptRequest, TreeRequest,
    TreeSort, TreeView,
};
use super::super::workspace_entries::WorkspaceEntriesRequest;
use super::super::workspace_file::{FileViewState, WorkspaceFileRequest};
use super::super::{ClaudeCodeHost, DesktopConfig, DesktopError, DesktopService, Inner};
use super::{DesktopTurns, StartFailure, remove_confirmation, spawn_operation, take_settings_flag};
use crate::TokenSource;
use crate::review_close::{REMOVAL_INCOMPLETE, ReviewTurns};
use crate::test_support::{journal_credential_ids, private_data_root};

/// The one host every fixture records.
const HOST_NAME: &str = "acme";
/// A made-up token. It never reaches a host.
const TOKEN: &[u8] = b"omgcode-review-desktop-token-3f9a";
/// The review skill every review session binds.
const SKILL: &str = "reviewer";
/// A pull request title with a right-to-left override, which a header must show
/// as a visible marker.
const PULL_REQUEST_TITLE: &str = "Fix \u{202e}the thing";
/// How long a test waits for a thread that is expected to end.
const PATIENCE: Duration = Duration::from_secs(30);

/// Answers confirmations in order, keeps each one, and notes whether the
/// settings store could be opened while the dialog was showing.
struct Answers {
    answers: RefCell<VecDeque<bool>>,
    shown: RefCell<Vec<Confirmation>>,
    store: Option<PathBuf>,
    store_free: RefCell<Vec<bool>>,
}

impl Answers {
    fn with(answers: &[bool]) -> Self {
        Self {
            answers: RefCell::new(answers.iter().copied().collect()),
            shown: RefCell::default(),
            store: None,
            store_free: RefCell::default(),
        }
    }

    fn none() -> Self {
        Self::with(&[])
    }

    /// Answer `answers`, and open the store of `data` at each question.
    fn watching(answers: &[bool], data: &Path) -> Self {
        Self {
            store: Some(data.to_path_buf()),
            ..Self::with(answers)
        }
    }

    fn shown(&self) -> Vec<Confirmation> {
        self.shown.borrow().clone()
    }

    fn store_free(&self) -> Vec<bool> {
        self.store_free.borrow().clone()
    }
}

impl SettingsPrompt for Answers {
    fn pick_folder(&self, _purpose: FolderPurpose, _start: Option<&Path>) -> Option<PathBuf> {
        panic!("no folder dialog is expected");
    }

    fn confirm(&self, confirmation: &Confirmation) -> bool {
        if let Some(data) = &self.store {
            // A store that the service still held would be busy here.
            let free = matches!(ControlStore::open_existing(data), Ok(Some(_)));
            self.store_free.borrow_mut().push(free);
        }
        self.shown.borrow_mut().push(confirmation.clone());
        self.answers
            .borrow_mut()
            .pop_front()
            .expect("an unexpected confirmation")
    }
}

/// One review: its identifier, its session, and its folder.
struct Review {
    id: Uuid,
    session_id: Uuid,
    folder: PathBuf,
}

struct Fixture {
    _directory: tempfile::TempDir,
    data: PathBuf,
    service: DesktopService,
    host_id: Uuid,
    host_credential: CredentialId,
}

impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().expect("temporary directory");
        let data = directory.path().join("data");
        private_data_root(&data);
        let mut store = ControlStore::open(&data).expect("control store");
        let credentials = CredentialStore::open(&data)
            .expect("a native credential store is required (on Linux, an unlocked Secret Service)");
        let revision = store.revision();
        let added = store
            .add_review_host(
                &credentials,
                &NewReviewHost {
                    name: HOST_NAME,
                    kind: ReviewHostKind::GitHub,
                    base_url: None,
                    organization: None,
                },
                &Secret::new(TOKEN.to_vec()).expect("token"),
                revision,
            )
            .expect("host");
        drop(store);
        let service = DesktopService::open(DesktopConfig {
            data_root: data.clone(),
            // Never contacted: no turn is sent.
            endpoint: "http://127.0.0.1:9/v1".into(),
            token_source: TokenSource::Active,
            stream: false,
            claude_code: ClaudeCodeHost::default(),
        })
        .expect("desktop service");
        Self {
            _directory: directory,
            data,
            service,
            host_id: added.host_id,
            host_credential: added.binding.id().clone(),
        }
    }

    fn inner(&self) -> &Arc<Inner> {
        &self.service.inner
    }

    fn store(&self) -> ControlStore {
        ControlStore::open(&self.data).expect("control store")
    }

    /// An open review of `repository`, number 7, with its folder, its
    /// settings record, and a session that records the review and `context`.
    fn review(&self, repository: &str, context: &str) -> Review {
        let id = Uuid::new_v4();
        let workspace: WorkspaceId = id.to_string().parse().expect("id");
        let mut store = self.store();
        let folder = store.review_folder_path(workspace).expect("folder path");
        fs::create_dir_all(folder.join("scratch")).expect("folder");
        let manifest = Manifest {
            format: MANIFEST_FORMAT,
            review_id: id,
            host: host_ref(
                self.host_id,
                HOST_NAME,
                ReviewHostKind::GitHub,
                "https://api.github.com",
            ),
            target_repository: repository.to_owned(),
            source_repository: format!("{repository}-fork"),
            pull_request: 7,
            title: PULL_REQUEST_TITLE.to_owned(),
            author: "octo".to_owned(),
            state: "open".to_owned(),
            base_commit: "b".repeat(40),
            head_commit: "c".repeat(40),
            total_files: Some(5),
            partial: true,
            tree: TreeRecord {
                entries: 0,
                listed: 0,
                complete: true,
            },
            diff_refs: None,
            files: Vec::new(),
        }
        .to_bytes()
        .expect("manifest bytes");
        fs::write(folder.join("review.json"), &manifest).expect("manifest");
        store
            .create_review_workspace(workspace, self.host_id)
            .expect("review");
        drop(store);
        let binding = ReviewSkillBinding::new(
            Uuid::new_v4(),
            SkillName::new(SKILL).expect("skill name"),
            "a".repeat(64),
        )
        .expect("binding");
        let mut journal = SessionJournal::create_with_review_skill(
            &self.data,
            &folder,
            &format!("{repository}#7"),
            workspace,
            binding,
        )
        .expect("session");
        journal
            .record_review_started(ReviewStarted {
                review_id: id,
                host: ReviewHostRef {
                    id: self.host_id,
                    name: HOST_NAME.to_owned(),
                    kind: ReviewHostKind::GitHub,
                    rest_origin: "https://api.github.com".to_owned(),
                },
                target_repository: repository.to_owned(),
                source_repository: format!("{repository}-fork"),
                pull_request: 7,
                base_commit: "b".repeat(40),
                head_commit: "c".repeat(40),
                changed_files: 3,
                total_files: Some(5),
                partial: true,
                incomplete: BTreeMap::from([("binary".to_owned(), 1)]),
                manifest_sha256: Sha256::digest(&manifest)
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect(),
            })
            .expect("started");
        journal
            .record_review_context(context, true)
            .expect("context");
        let session_id = journal.snapshot().session_id;
        drop(journal);
        Review {
            id,
            session_id,
            folder,
        }
    }

    /// A session of no review, in a folder that is no registered workspace.
    fn plain_session(&self, title: &str) -> Uuid {
        let folder = self.data.parent().expect("root").join("plain");
        fs::create_dir_all(&folder).expect("folder");
        let journal = SessionJournal::create(&self.data, &folder, title).expect("session");
        let session_id = journal.snapshot().session_id;
        drop(journal);
        session_id
    }

    /// Close the review in the settings store, as removing its host does.
    fn close_in_store(&self, review: &Review, reason: ReviewCloseReason) {
        let workspace: WorkspaceId = review.id.to_string().parse().expect("id");
        self.store()
            .close_review_workspace(workspace, reason)
            .expect("closed");
    }

    /// What the session's journal recorded about the review closing.
    fn closed_in_journal(&self, session_id: Uuid) -> Option<ReviewClosed> {
        let path = self.inner().resolve_path(session_id).expect("journal path");
        let journal = SessionJournal::open(&path).expect("journal");
        journal.review().and_then(|state| state.closed)
    }

    /// Read the journals again, so the next listing shows what a test wrote.
    fn refresh(&self) {
        self.inner()
            .with_index(|state| state.refresh_bounded(true))
            .expect("refresh");
    }

    fn tree(&self, view: TreeView) -> SessionTree {
        self.refresh();
        self.service
            .session_tree(TreeRequest {
                view,
                sort: TreeSort::Created,
                descending: false,
            })
            .expect("tree")
    }

    fn request(&self, session_id: Uuid) -> SessionRequest {
        SessionRequest { session_id }
    }

    /// Register a review skill, or a general one, enabled or not.
    fn install_skill(&self, name: &str, description: &str, purpose: SkillPurpose, enabled: bool) {
        let source = self
            .data
            .parent()
            .expect("root")
            .join("skill-source")
            .join(name);
        fs::create_dir_all(&source).expect("skill source");
        fs::write(
            source.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: {description}\n---\nBody.\n"),
        )
        .expect("SKILL.md");
        let mut control = self.store();
        control
            .import_skill(&source, purpose, control.revision())
            .expect("import");
        if enabled {
            control
                .set_skill_enablement(
                    &SkillName::new(name).expect("skill name"),
                    SkillScope::Application,
                    SkillSetting::Enabled,
                    control.revision(),
                )
                .expect("enable");
        }
    }

    /// Start `work` as a review start of this service.
    fn spawn(
        &self,
        work: impl FnOnce(&Inner, &FetchProgress, &CancelToken) -> Result<StartedReview, StartFailure>
        + Send
        + 'static,
    ) -> Result<ReviewOperation, DesktopError> {
        spawn_operation(self.inner(), work)
    }

    fn progress(&self, operation: ReviewOperation) -> Result<ReviewProgressView, DesktopError> {
        self.service.review_progress(ReviewOperationRequest {
            operation_id: operation.operation_id,
        })
    }

    fn cancel(&self, operation: ReviewOperation) -> Result<ReviewProgressView, DesktopError> {
        self.service.review_cancel(ReviewOperationRequest {
            operation_id: operation.operation_id,
        })
    }

    /// Poll until the operation is no longer `running`.
    fn finished(&self, operation: ReviewOperation) -> ReviewProgressView {
        let deadline = Instant::now() + PATIENCE;
        loop {
            let view = self.progress(operation).expect("progress");
            if view.state != ReviewOperationState::Running {
                return view;
            }
            assert!(Instant::now() < deadline, "the start never ended");
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn start_request(&self, address: &str) -> ReviewStartRequest {
        ReviewStartRequest {
            address: address.to_owned(),
            skill: SKILL.to_owned(),
            setup: None,
        }
    }
}

/// A test deletes the native items its own journal ever named, and nothing
/// else: another test or a real profile may hold items in the same native
/// store.
impl Drop for Fixture {
    fn drop(&mut self) {
        let Ok(credentials) = CredentialStore::open(&self.data) else {
            return;
        };
        let mut ids = vec![self.host_credential.clone()];
        ids.extend(journal_credential_ids(&self.data));
        for id in ids {
            // The service may already have deleted it.
            let _ = credentials.delete(&id);
        }
    }
}

/// Wait until `release` is set or the start is cancelled.
fn wait_for(release: &AtomicBool, cancel: &CancelToken) {
    while !release.load(Ordering::Acquire) && !cancel.is_cancelled() {
        thread::sleep(Duration::from_millis(2));
    }
}

/// Wait until `release` is set, whatever else happens.
fn wait_only_for(release: &AtomicBool) {
    while !release.load(Ordering::Acquire) {
        thread::sleep(Duration::from_millis(2));
    }
}

fn cancelled() -> Result<StartedReview, StartFailure> {
    Err(StartFailure::Review(StartError::Cancelled))
}

/// Pretend that `session_id` has a turn running in this service. It ends once
/// the table asks it to stop, when `obey` is set, or once `release` is set.
/// The returned flag says whether the request to stop was seen.
fn fake_turn(
    inner: &Arc<Inner>,
    session_id: Uuid,
    obey: bool,
    release: &Arc<AtomicBool>,
) -> Arc<AtomicBool> {
    let seen = Arc::new(AtomicBool::new(false));
    let worker = Arc::clone(inner);
    let seen_by_thread = Arc::clone(&seen);
    let released = Arc::clone(release);
    let handle = thread::spawn(move || {
        loop {
            let asked = worker.lock_turns().is_ok_and(|turns| {
                turns.slot(session_id).is_some_and(|slot| {
                    matches!(
                        slot.state,
                        SlotState::Running {
                            cancel_requested: true,
                            ..
                        }
                    )
                })
            });
            if asked {
                seen_by_thread.store(true, Ordering::Release);
            }
            if (asked && obey) || released.load(Ordering::Acquire) {
                break;
            }
            thread::sleep(Duration::from_millis(2));
        }
        if let Ok(mut turns) = worker.lock_turns() {
            turns.finish(session_id, Err(DesktopError::cancelled()));
        }
    });
    inner.lock_turns().expect("turns").insert_running(
        session_id,
        handle,
        ApprovalWaitSlot::new(),
        false,
    );
    seen
}

// --- Listing: the review mark and the partition -----------------------------

#[test]
fn the_tree_lists_review_sessions_apart_with_their_mark() {
    let fixture = Fixture::new();
    let open = fixture.review("acme/open", "context");
    let closed = fixture.review("acme/closed", "context");
    fixture.close_in_store(&closed, ReviewCloseReason::Removed);
    let plain = fixture.plain_session("Plain notes");

    let tree = fixture.tree(TreeView::Active);

    let marks: Vec<(Uuid, Option<ReviewMark>)> = tree
        .reviews
        .iter()
        .map(|summary| (summary.session_id, summary.review))
        .collect();
    assert_eq!(
        marks,
        vec![
            (open.session_id, Some(ReviewMark::Open)),
            (closed.session_id, Some(ReviewMark::Closed)),
        ]
    );
    let grouped: Vec<&_> = tree
        .groups
        .iter()
        .flat_map(|group| group.sessions.iter())
        .collect();
    assert_eq!(grouped.len(), 1, "no review session is in a group");
    assert_eq!(grouped[0].session_id, plain);
    assert_eq!(grouped[0].review, None);
    assert_eq!(tree.indexed_sessions, 3);
}

#[test]
fn a_tree_of_reviews_alone_has_no_groups() {
    let fixture = Fixture::new();
    fixture.review("acme/only", "context");
    let tree = fixture.tree(TreeView::Active);
    assert!(tree.groups.is_empty());
    assert_eq!(tree.reviews.len(), 1);
}

#[test]
fn a_tree_without_reviews_has_none_and_needs_no_settings_store() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let data = directory.path().join("data");
    private_data_root(&data);
    let service = DesktopService::open(DesktopConfig {
        data_root: data.clone(),
        endpoint: "http://127.0.0.1:9/v1".into(),
        token_source: TokenSource::Active,
        stream: false,
        claude_code: ClaudeCodeHost::default(),
    })
    .expect("desktop service");
    let folder = directory.path().join("plain");
    fs::create_dir_all(&folder).expect("folder");
    drop(SessionJournal::create(&data, &folder, "Plain notes").expect("session"));
    let tree = service
        .session_tree(TreeRequest {
            view: TreeView::Active,
            sort: TreeSort::Created,
            descending: false,
        })
        .expect("tree");
    assert!(tree.reviews.is_empty());
    assert_eq!(tree.groups.len(), 1);
    assert!(
        !data.join("control-v1.jsonl").exists(),
        "listing read no settings store and made none"
    );
}

#[test]
fn search_and_transcript_carry_the_review_mark() {
    let fixture = Fixture::new();
    let review = fixture.review("acme/zebrafinch", "A note about the zebrafinch change.");
    fixture.refresh();

    let found = fixture
        .service
        .session_search(SearchRequest {
            query: "zebrafinch".to_owned(),
            view: TreeView::Active,
            limit: 20,
        })
        .expect("search");
    assert!(!found.hits.is_empty());
    for hit in &found.hits {
        assert_eq!(hit.session.session_id, review.session_id);
        assert_eq!(hit.session.review, Some(ReviewMark::Open));
    }

    let page = fixture
        .service
        .session_transcript(TranscriptRequest {
            session_id: review.session_id,
            after_seq: None,
            limit: 50,
        })
        .expect("transcript");
    assert_eq!(page.session.review, Some(ReviewMark::Open));

    fixture.close_in_store(&review, ReviewCloseReason::Removed);
    let page = fixture
        .service
        .session_transcript(TranscriptRequest {
            session_id: review.session_id,
            after_seq: None,
            limit: 50,
        })
        .expect("transcript");
    assert_eq!(page.session.review, Some(ReviewMark::Closed));
}

#[test]
fn an_archived_review_session_stays_marked_and_listed_apart() {
    let fixture = Fixture::new();
    let review = fixture.review("acme/archived", "context");
    let archived = fixture
        .service
        .session_archive(fixture.request(review.session_id))
        .expect("archived");
    assert!(archived.archived);
    assert_eq!(archived.review, Some(ReviewMark::Open));

    let tree = fixture.tree(TreeView::Archived);
    assert!(tree.groups.is_empty());
    assert_eq!(tree.reviews.len(), 1);
    assert_eq!(tree.reviews[0].review, Some(ReviewMark::Open));
    assert!(fixture.tree(TreeView::Active).reviews.is_empty());

    let restored = fixture
        .service
        .session_restore(fixture.request(review.session_id))
        .expect("restored");
    assert!(!restored.archived);
    assert_eq!(restored.review, Some(ReviewMark::Open));
}

// --- review_skills ----------------------------------------------------------

#[test]
fn only_enabled_review_skills_are_offered_in_name_order() {
    let fixture = Fixture::new();
    assert!(
        fixture
            .service
            .review_skills()
            .expect("skills")
            .skills
            .is_empty()
    );
    fixture.install_skill("zeta-review", "Reads a change.", SkillPurpose::Review, true);
    fixture.install_skill("alpha-review", "Reads another.", SkillPurpose::Review, true);
    fixture.install_skill("idle-review", "Not enabled.", SkillPurpose::Review, false);
    fixture.install_skill("planner", "A general skill.", SkillPurpose::General, true);

    let skills = fixture.service.review_skills().expect("skills").skills;
    let names: Vec<&str> = skills.iter().map(|skill| skill.name.as_str()).collect();
    assert_eq!(names, vec!["alpha-review", "zeta-review"]);
    assert_eq!(skills[0].description, "Reads another.");
}

#[test]
fn a_long_skill_description_is_shortened() {
    let fixture = Fixture::new();
    let long = "word ".repeat(80);
    fixture.install_skill("verbose", long.trim(), SkillPurpose::Review, true);
    let skills = fixture.service.review_skills().expect("skills").skills;
    assert_eq!(skills.len(), 1);
    assert_eq!(skills[0].description.chars().count(), 300);
}

#[test]
fn review_skills_with_no_settings_store_is_empty() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let data = directory.path().join("data");
    private_data_root(&data);
    let service = DesktopService::open(DesktopConfig {
        data_root: data,
        endpoint: "http://127.0.0.1:9/v1".into(),
        token_source: TokenSource::Active,
        stream: false,
        claude_code: ClaudeCodeHost::default(),
    })
    .expect("desktop service");
    assert!(service.review_skills().expect("skills").skills.is_empty());
}

// --- review_info ------------------------------------------------------------

#[test]
fn review_info_reports_what_the_journal_recorded_without_the_unread_fields() {
    let fixture = Fixture::new();
    let review = fixture.review("acme/widgets", "Context line one.\nContext line two.");
    let info = fixture
        .service
        .review_info(fixture.request(review.session_id))
        .expect("info");
    assert_eq!(info.review_id, review.id);
    assert!(info.open);
    assert_eq!(info.host_name, HOST_NAME);
    assert_eq!(info.host_kind, "github");
    assert_eq!(info.rest_origin, "https://api.github.com");
    assert_eq!(info.target_repository, "acme/widgets");
    assert_eq!(info.source_repository, "acme/widgets-fork");
    assert_eq!(info.pull_request, 7);
    assert_eq!(info.base_commit, "b".repeat(40));
    assert_eq!(info.head_commit, "c".repeat(40));
    assert_eq!(info.changed_files, 3);
    assert_eq!(info.total_files, Some(5));
    assert!(info.partial);
    assert_eq!(info.incomplete, BTreeMap::from([("binary".to_owned(), 1)]));
    assert_eq!(info.context_complete, Some(true));
    assert_eq!(
        info.context.as_deref(),
        Some("Context line one.\nContext line two.")
    );
    // The title, author, and state come from the review folder's manifest,
    // checked against the digest the review started with, and are escaped.
    let title = info.title.expect("an open review has a title");
    assert!(!title.contains('\u{202e}'), "{title:?}");
    assert!(
        title.starts_with("Fix ") && title.ends_with("the thing"),
        "{title:?}"
    );
    assert_eq!(info.author.as_deref(), Some("octo"));
    assert_eq!(info.state.as_deref(), Some("open"));
}

#[test]
fn review_info_gives_no_title_for_a_closed_review_or_a_changed_manifest() {
    let fixture = Fixture::new();
    let review = fixture.review("acme/widgets", "context");
    let info = fixture
        .service
        .review_info(fixture.request(review.session_id))
        .expect("info");
    assert!(info.title.is_some());

    // A manifest that is not the one the review started with is not read.
    let manifest = fs::read(review.folder.join("review.json")).expect("manifest");
    let mut changed = manifest.clone();
    changed.extend_from_slice(b" ");
    fs::remove_file(review.folder.join("review.json")).expect("remove");
    fs::write(review.folder.join("review.json"), &changed).expect("rewrite");
    let info = fixture
        .service
        .review_info(fixture.request(review.session_id))
        .expect("info");
    assert!(info.open);
    assert_eq!((info.title, info.author, info.state), (None, None, None));

    // A closed review shows none, even with the manifest back.
    fs::remove_file(review.folder.join("review.json")).expect("remove");
    fs::write(review.folder.join("review.json"), &manifest).expect("restore");
    fixture
        .service
        .review_remove(fixture.request(review.session_id), &Answers::with(&[true]))
        .expect("removed");
    let info = fixture
        .service
        .review_info(fixture.request(review.session_id))
        .expect("info");
    assert!(!info.open);
    assert_eq!((info.title, info.author, info.state), (None, None, None));
}

#[test]
fn review_info_escapes_every_text_a_host_or_a_pull_request_supplied() {
    let fixture = Fixture::new();
    let review = fixture.review(
        "acme/wid\u{202e}gets",
        "Looks fine \u{202e}\\u{1b}[2J to the reader.",
    );
    let info = fixture
        .service
        .review_info(fixture.request(review.session_id))
        .expect("info");
    for text in [
        &info.target_repository,
        &info.source_repository,
        info.context.as_deref().expect("context"),
    ] {
        assert!(!text.contains('\u{202e}'), "{text}");
        assert!(text.contains("\\u{202e}"), "{text}");
    }
    let context = info.context.expect("context");
    assert!(
        context.contains("\\u{5c}u{1b}"),
        "a forged escape stays visibly forged: {context}"
    );
}

#[test]
fn review_info_of_a_closed_review_says_so() {
    let fixture = Fixture::new();
    let review = fixture.review("acme/widgets", "context");
    fixture.close_in_store(&review, ReviewCloseReason::HostChanged);
    let info = fixture
        .service
        .review_info(fixture.request(review.session_id))
        .expect("info");
    assert!(!info.open);
    assert_eq!(info.context_complete, Some(true));
}

#[test]
fn review_info_refuses_a_session_of_no_review_and_an_unknown_one() {
    let fixture = Fixture::new();
    let plain = fixture.plain_session("Plain notes");
    let error = fixture
        .service
        .review_info(fixture.request(plain))
        .expect_err("not a review");
    assert_eq!(error.code(), "invalid_request");
    let error = fixture
        .service
        .review_info(fixture.request(Uuid::new_v4()))
        .expect_err("unknown");
    assert_eq!(error.code(), "not_found");
}

#[test]
fn review_info_is_busy_while_a_turn_runs_for_the_session() {
    let fixture = Fixture::new();
    let review = fixture.review("acme/widgets", "context");
    let release = Arc::new(AtomicBool::new(false));
    fake_turn(fixture.inner(), review.session_id, false, &release);
    let error = fixture
        .service
        .review_info(fixture.request(review.session_id))
        .expect_err("busy");
    assert_eq!(error.code(), "busy");
    release.store(true, Ordering::Release);
}

// --- Files and terminals ----------------------------------------------------

#[test]
fn an_open_review_lists_its_folder_and_a_closed_one_does_not() {
    let fixture = Fixture::new();
    let review = fixture.review("acme/widgets", "context");
    let listing = fixture
        .service
        .workspace_entries(WorkspaceEntriesRequest {
            session_id: review.session_id,
            path: Vec::new(),
        })
        .expect("listing");
    let names: Vec<&str> = listing
        .entries
        .iter()
        .map(|entry| entry.name.as_str())
        .collect();
    assert!(names.contains(&"scratch") && names.contains(&"review.json"));
    let nested = fixture
        .service
        .workspace_entries(WorkspaceEntriesRequest {
            session_id: review.session_id,
            path: vec!["scratch".to_owned()],
        })
        .expect("nested listing");
    assert!(nested.entries.is_empty());

    fixture.close_in_store(&review, ReviewCloseReason::Removed);
    for path in [Vec::new(), vec!["scratch".to_owned()]] {
        let error = fixture
            .service
            .workspace_entries(WorkspaceEntriesRequest {
                session_id: review.session_id,
                path,
            })
            .expect_err("closed");
        assert_eq!(error.code(), "review_closed");
    }
}

#[test]
fn a_review_file_is_viewed_but_offered_to_no_application_and_a_missing_one_is_not_found() {
    let fixture = Fixture::new();
    let review = fixture.review("acme/widgets", "context");
    let request = |name: &str| WorkspaceFileRequest {
        session_id: review.session_id,
        path: vec![name.to_owned()],
    };
    let view = fixture
        .service
        .workspace_file_view(request("review.json"))
        .expect("view");
    assert_eq!(view.state, FileViewState::Text);
    let handlers = fixture
        .service
        .workspace_file_handlers(request("review.json"))
        .expect("handlers");
    assert!(handlers.handlers.is_empty());
    assert!(handlers.note.is_some());
    // The note is given only for a file the review folder holds.
    let error = fixture
        .service
        .workspace_file_handlers(request("missing.txt"))
        .expect_err("missing");
    assert_eq!(error.code(), "not_found");
    let error = fixture
        .service
        .workspace_file_handlers(request("scratch"))
        .expect_err("a folder");
    assert_eq!(error.code(), "invalid_request");
}

#[test]
fn a_review_listing_refuses_a_path_that_leaves_the_folder() {
    let fixture = Fixture::new();
    let review = fixture.review("acme/widgets", "context");
    for path in [
        vec!["..".to_owned()],
        vec!["scratch".to_owned(), "..".to_owned()],
        vec!["a/b".to_owned()],
    ] {
        let error = fixture
            .service
            .workspace_entries(WorkspaceEntriesRequest {
                session_id: review.session_id,
                path,
            })
            .expect_err("refused");
        assert_eq!(error.code(), "invalid_request");
    }
}

#[test]
fn a_session_of_no_registered_workspace_still_has_an_unknown_workspace() {
    let fixture = Fixture::new();
    let plain = fixture.plain_session("Plain notes");
    let error = fixture
        .service
        .workspace_entries(WorkspaceEntriesRequest {
            session_id: plain,
            path: Vec::new(),
        })
        .expect_err("not registered");
    assert_eq!(error.code(), "unknown_workspace");
    let error = fixture
        .service
        .workspace_entries(WorkspaceEntriesRequest {
            session_id: Uuid::new_v4(),
            path: Vec::new(),
        })
        .expect_err("unknown session");
    assert_eq!(error.code(), "not_found");
}

#[test]
fn no_terminal_opens_for_a_review_open_or_closed_and_nothing_is_asked() {
    let fixture = Fixture::new();
    let review = fixture.review("acme/widgets", "context");
    let prompt = Answers::none();
    let open = |session_id| {
        fixture
            .service
            .terminal_open(
                TerminalOpenRequest {
                    session_id,
                    cols: 80,
                    rows: 24,
                },
                &prompt,
                Box::new(|_| true),
            )
            .expect_err("refused")
    };
    assert_eq!(open(review.session_id).code(), "terminal_unavailable");
    fixture.close_in_store(&review, ReviewCloseReason::Removed);
    assert_eq!(open(review.session_id).code(), "terminal_unavailable");
    assert!(prompt.shown().is_empty());
    // A session of no registered workspace keeps its own refusal.
    let plain = fixture.plain_session("Plain notes");
    assert_eq!(open(plain).code(), "unknown_workspace");
}

// --- review_remove ----------------------------------------------------------

#[test]
fn removing_a_review_confirms_closes_it_deletes_the_folder_and_records_the_closing() {
    let fixture = Fixture::new();
    let review = fixture.review("acme/widgets", "context");
    let prompt = Answers::watching(&[true], &fixture.data);

    let result = fixture
        .service
        .review_remove(fixture.request(review.session_id), &prompt)
        .expect("removed");

    assert!(result.closed && result.folder_deleted);
    assert_eq!(result.code, None);
    assert!(!review.folder.exists(), "the folder is gone");
    let shown = prompt.shown();
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].title, "Remove a review");
    assert!(shown[0].message.contains("acme/widgets#7"));
    assert!(shown[0].message.contains("session"));
    assert_eq!(
        prompt.store_free(),
        vec![true],
        "no settings store is held across the dialog"
    );
    let store = fixture.store();
    let workspace: WorkspaceId = review.id.to_string().parse().expect("id");
    assert_eq!(
        store.review_workspace(workspace).and_then(|r| r.closed()),
        Some(ReviewCloseReason::Removed)
    );
    drop(store);
    assert_eq!(
        fixture.closed_in_journal(review.session_id),
        Some(ReviewClosed {
            reason: ReviewCloseReason::Removed,
            folder_deleted: true,
        })
    );
    // The session stays, and shows as closed.
    let tree = fixture.tree(TreeView::Active);
    assert_eq!(tree.reviews.len(), 1);
    assert_eq!(tree.reviews[0].review, Some(ReviewMark::Closed));
    // The flag that serialises settings changes is free again.
    drop(ChangeGuard::take(&fixture.inner().settings_change).expect("the flag was released"));
}

#[test]
fn declining_the_removal_changes_nothing() {
    let fixture = Fixture::new();
    let review = fixture.review("acme/widgets", "context");
    let prompt = Answers::watching(&[false], &fixture.data);
    let error = fixture
        .service
        .review_remove(fixture.request(review.session_id), &prompt)
        .expect_err("declined");
    assert_eq!(error.code(), "cancelled");
    assert!(review.folder.join("review.json").is_file());
    let workspace: WorkspaceId = review.id.to_string().parse().expect("id");
    assert!(
        fixture
            .store()
            .review_workspace(workspace)
            .is_some_and(omgcode_core::control::ReviewWorkspace::is_active)
    );
    assert_eq!(fixture.closed_in_journal(review.session_id), None);
    drop(ChangeGuard::take(&fixture.inner().settings_change).expect("the flag was released"));
}

#[test]
fn a_session_of_no_review_is_refused_before_the_dialog() {
    let fixture = Fixture::new();
    let plain = fixture.plain_session("Plain notes");
    let prompt = Answers::none();
    let error = fixture
        .service
        .review_remove(fixture.request(plain), &prompt)
        .expect_err("not a review");
    assert_eq!(error.code(), "invalid_request");
    let error = fixture
        .service
        .review_remove(fixture.request(Uuid::new_v4()), &prompt)
        .expect_err("unknown");
    assert_eq!(error.code(), "not_found");
    assert!(prompt.shown().is_empty());
    drop(ChangeGuard::take(&fixture.inner().settings_change).expect("the flag was released"));
}

/// A dialog that tells what the settings-change flag was while it showed, and
/// can end a change that was running when it opened.
struct WatchesTheFlag<'a> {
    inner: &'a Inner,
    /// Whether the flag could be taken at the question.
    free: Cell<Option<bool>>,
    /// A change that ends while the dialog is open.
    ends: RefCell<Option<ChangeGuard<'a>>>,
}

impl<'a> WatchesTheFlag<'a> {
    fn new(inner: &'a Inner) -> Self {
        Self {
            inner,
            free: Cell::new(None),
            ends: RefCell::new(None),
        }
    }
}

impl SettingsPrompt for WatchesTheFlag<'_> {
    fn pick_folder(&self, _purpose: FolderPurpose, _start: Option<&Path>) -> Option<PathBuf> {
        panic!("no folder dialog is expected");
    }

    fn confirm(&self, _confirmation: &Confirmation) -> bool {
        drop(self.ends.borrow_mut().take());
        self.free
            .set(Some(ChangeGuard::take(&self.inner.settings_change).is_ok()));
        true
    }
}

#[test]
fn the_removal_dialog_does_not_hold_the_settings_flag() {
    // A start that has downloaded a review needs the flag to finish, and fails
    // after ten seconds of waiting: the dialog must not keep it for as long as
    // the operator takes to answer.
    let fixture = Fixture::new();
    let review = fixture.review("acme/widgets", "context");
    let prompt = WatchesTheFlag::new(fixture.inner());
    let result = fixture
        .service
        .review_remove(fixture.request(review.session_id), &prompt)
        .expect("removed");
    assert_eq!(
        prompt.free.get(),
        Some(true),
        "the flag was free at the dialog"
    );
    assert!(result.closed && result.folder_deleted);
    drop(ChangeGuard::take(&fixture.inner().settings_change).expect("the flag was released"));
}

#[test]
fn a_change_that_ends_during_the_dialog_does_not_stop_the_removal() {
    let fixture = Fixture::new();
    let review = fixture.review("acme/widgets", "context");
    let prompt = WatchesTheFlag::new(fixture.inner());
    *prompt.ends.borrow_mut() =
        Some(ChangeGuard::take(&fixture.inner().settings_change).expect("flag"));
    let result = fixture
        .service
        .review_remove(fixture.request(review.session_id), &prompt)
        .expect("the removal takes the flag once the change ends");
    assert!(result.closed && result.folder_deleted);
    assert!(!review.folder.exists());
}

#[test]
fn a_removal_that_cannot_take_the_flag_after_the_dialog_changes_nothing() {
    let fixture = Fixture::new();
    let review = fixture.review("acme/widgets", "context");
    let held = ChangeGuard::take(&fixture.inner().settings_change).expect("flag");
    let prompt = Answers::with(&[true]);
    // A change that does not end: the wait stops at once for a cancelled token.
    let gave_up = CancelToken::new();
    gave_up.cancel();
    let error = fixture
        .service
        .remove_review(fixture.request(review.session_id), &prompt, &gave_up)
        .expect_err("another change runs");
    assert_eq!(error.code(), "settings_change_running");
    assert_eq!(prompt.shown().len(), 1, "the operator was asked first");
    assert!(review.folder.join("review.json").is_file());
    let workspace: WorkspaceId = review.id.to_string().parse().expect("id");
    assert!(
        fixture
            .store()
            .review_workspace(workspace)
            .is_some_and(omgcode_core::control::ReviewWorkspace::is_active),
        "the review was not closed"
    );
    assert_eq!(fixture.closed_in_journal(review.session_id), None);
    drop(held);
    // Asking again, once the change has ended, removes it.
    let again = Answers::with(&[true]);
    let result = fixture
        .service
        .review_remove(fixture.request(review.session_id), &again)
        .expect("removed");
    assert!(result.closed && result.folder_deleted);
}

#[test]
fn a_review_that_is_already_closed_asks_again_and_deletes_what_is_left() {
    let fixture = Fixture::new();
    let review = fixture.review("acme/widgets", "context");
    fixture.close_in_store(&review, ReviewCloseReason::HostChanged);
    assert!(review.folder.is_dir());
    let prompt = Answers::watching(&[true], &fixture.data);

    let result = fixture
        .service
        .review_remove(fixture.request(review.session_id), &prompt)
        .expect("finished");

    assert!(result.closed && result.folder_deleted);
    assert!(!review.folder.exists());
    let shown = prompt.shown();
    assert_eq!(shown[0].title, "Delete what is left of a review");
    assert!(shown[0].message.contains("already closed"));
    // The first reason stays: the review never reopens and is not rewritten.
    assert_eq!(
        fixture.closed_in_journal(review.session_id),
        Some(ReviewClosed {
            reason: ReviewCloseReason::HostChanged,
            folder_deleted: true,
        })
    );
    // A second run finds nothing left and still reports it.
    let again = fixture
        .service
        .review_remove(fixture.request(review.session_id), &Answers::with(&[true]))
        .expect("again");
    assert!(again.folder_deleted && again.code.is_none());
}

#[test]
fn a_folder_that_was_swapped_is_left_alone_and_the_removal_is_incomplete() {
    let fixture = Fixture::new();
    let review = fixture.review("acme/widgets", "context");
    fixture.close_in_store(&review, ReviewCloseReason::Removed);
    fs::remove_dir_all(&review.folder).expect("remove the original");
    fs::create_dir_all(&review.folder).expect("replacement");
    fs::write(review.folder.join("keep.txt"), b"not a review").expect("file");

    let result = fixture
        .service
        .review_remove(fixture.request(review.session_id), &Answers::with(&[true]))
        .expect("answered");

    assert!(result.closed);
    assert!(!result.folder_deleted);
    assert_eq!(result.code.as_deref(), Some(REMOVAL_INCOMPLETE));
    assert!(review.folder.join("keep.txt").is_file());
    assert_eq!(
        fixture.closed_in_journal(review.session_id),
        Some(ReviewClosed {
            reason: ReviewCloseReason::Removed,
            folder_deleted: false,
        })
    );
}

#[test]
fn an_archived_review_is_closed_and_deleted_but_its_journal_is_left_for_a_later_removal() {
    let fixture = Fixture::new();
    let review = fixture.review("acme/widgets", "context");
    fixture
        .service
        .session_archive(fixture.request(review.session_id))
        .expect("archived");

    let result = fixture
        .service
        .review_remove(fixture.request(review.session_id), &Answers::with(&[true]))
        .expect("removed");

    assert!(result.closed && result.folder_deleted);
    assert!(!review.folder.exists());
    assert_eq!(
        fixture.closed_in_journal(review.session_id),
        None,
        "an archived journal takes no new event"
    );
    // The settings record is what stops the review, and a later removal
    // records what is missing once the session is back.
    fixture
        .service
        .session_restore(fixture.request(review.session_id))
        .expect("restored");
    fixture
        .service
        .review_remove(fixture.request(review.session_id), &Answers::with(&[true]))
        .expect("removed again");
    assert_eq!(
        fixture.closed_in_journal(review.session_id),
        Some(ReviewClosed {
            reason: ReviewCloseReason::Removed,
            folder_deleted: true,
        })
    );
}

#[test]
fn a_running_turn_of_the_review_is_stopped_before_its_folder_is_deleted() {
    let fixture = Fixture::new();
    let review = fixture.review("acme/widgets", "context");
    let release = Arc::new(AtomicBool::new(false));
    let seen = fake_turn(fixture.inner(), review.session_id, true, &release);

    let result = fixture
        .service
        .review_remove(fixture.request(review.session_id), &Answers::with(&[true]))
        .expect("removed");

    assert!(seen.load(Ordering::Acquire), "the turn was asked to stop");
    assert!(result.closed && result.folder_deleted);
    assert!(!review.folder.exists());
    assert_eq!(
        fixture.closed_in_journal(review.session_id),
        Some(ReviewClosed {
            reason: ReviewCloseReason::Removed,
            folder_deleted: true,
        })
    );
    release.store(true, Ordering::Release);
}

#[test]
fn a_turn_that_does_not_end_is_asked_and_waited_for_and_then_reported_not_stopped() {
    let fixture = Fixture::new();
    let review = fixture.review("acme/widgets", "context");
    // A session with a running turn is one the index already knows.
    fixture.refresh();
    let release = Arc::new(AtomicBool::new(false));
    let seen = fake_turn(fixture.inner(), review.session_id, false, &release);

    let ended = DesktopTurns(fixture.inner()).stop(&[review.id], Duration::from_millis(200));

    assert!(ended.is_empty());
    assert!(seen.load(Ordering::Acquire), "the turn was asked to stop");
    assert!(review.folder.is_dir(), "nothing was deleted");
    release.store(true, Ordering::Release);
    // Once it ends, a stop succeeds at once.
    assert_eq!(
        DesktopTurns(fixture.inner()).stop(&[review.id], Duration::from_secs(10)),
        vec![review.id]
    );
}

#[test]
fn a_turn_of_another_session_does_not_hold_a_removal_back() {
    let fixture = Fixture::new();
    let review = fixture.review("acme/widgets", "context");
    let other = fixture.review("acme/other", "context");
    let plain = fixture.plain_session("Plain notes");
    fixture.refresh();
    let release = Arc::new(AtomicBool::new(false));
    let other_seen = fake_turn(fixture.inner(), other.session_id, false, &release);
    let plain_seen = fake_turn(fixture.inner(), plain, false, &release);

    assert_eq!(
        DesktopTurns(fixture.inner()).stop(&[review.id], Duration::from_millis(200)),
        vec![review.id]
    );

    assert!(!other_seen.load(Ordering::Acquire));
    assert!(!plain_seen.load(Ordering::Acquire));
    release.store(true, Ordering::Release);
}

#[test]
fn a_running_turn_that_matches_no_session_is_not_proof_that_none_runs() {
    let fixture = Fixture::new();
    let review = fixture.review("acme/widgets", "context");
    let release = Arc::new(AtomicBool::new(false));
    fake_turn(fixture.inner(), Uuid::new_v4(), false, &release);
    assert!(
        DesktopTurns(fixture.inner())
            .stop(&[review.id], Duration::from_millis(200))
            .is_empty()
    );
    release.store(true, Ordering::Release);
}

#[test]
fn a_review_with_a_turn_that_does_not_end_does_not_hold_back_another() {
    let fixture = Fixture::new();
    let held = fixture.review("acme/widgets", "context");
    let free = fixture.review("acme/other", "context");
    fixture.refresh();
    let release = Arc::new(AtomicBool::new(false));
    let seen = fake_turn(fixture.inner(), held.session_id, false, &release);

    let ended = DesktopTurns(fixture.inner()).stop(&[held.id, free.id], Duration::from_millis(200));

    assert_eq!(ended, vec![free.id], "only the review with no turn left");
    assert!(seen.load(Ordering::Acquire), "the turn was asked to stop");
    release.store(true, Ordering::Release);
}

#[test]
fn removing_a_host_closes_its_review_and_removing_the_review_then_records_it() {
    let fixture = Fixture::new();
    let review = fixture.review("acme/widgets", "context");
    let revision = fixture.store().revision();

    let removed = fixture
        .service
        .settings_remove_review_host(
            ReviewHostRemoveRequest {
                revision,
                name: HOST_NAME.to_owned(),
            },
            &Answers::with(&[true]),
        )
        .expect("host removed");
    assert!(removed.review_hosts.is_empty());
    assert!(!review.folder.exists(), "the host's review lost its folder");

    // The session's own journal does not know yet.
    assert_eq!(fixture.closed_in_journal(review.session_id), None);
    let info = fixture
        .service
        .review_info(fixture.request(review.session_id))
        .expect("info");
    assert!(!info.open);

    let result = fixture
        .service
        .review_remove(fixture.request(review.session_id), &Answers::with(&[true]))
        .expect("finished");
    assert!(result.closed && result.folder_deleted);
    assert_eq!(
        fixture.closed_in_journal(review.session_id),
        Some(ReviewClosed {
            reason: ReviewCloseReason::HostRemoved,
            folder_deleted: true,
        })
    );
}

#[test]
fn removing_a_host_whose_review_folder_stays_reports_it_and_still_removes_the_host() {
    let fixture = Fixture::new();
    let review = fixture.review("acme/widgets", "context");
    // Something else now stands where the review's folder was, so the folder
    // is not the one the record names and must not be deleted.
    fs::remove_dir_all(&review.folder).expect("remove the folder");
    fs::create_dir(&review.folder).expect("another directory");
    fs::write(review.folder.join("keep.txt"), b"not the review's").expect("file");
    let revision = fixture.store().revision();

    let error = fixture
        .service
        .settings_remove_review_host(
            ReviewHostRemoveRequest {
                revision,
                name: HOST_NAME.to_owned(),
            },
            &Answers::with(&[true]),
        )
        .expect_err("a folder is left");

    assert_eq!(error.code(), REMOVAL_INCOMPLETE);
    assert!(error.message().contains("1 review folder "), "{error:?}");
    // The host is gone and the other directory is untouched.
    assert!(fixture.store().review_host(HOST_NAME).is_none());
    assert!(review.folder.join("keep.txt").is_file());
    let info = fixture
        .service
        .review_info(fixture.request(review.session_id))
        .expect("info");
    assert!(!info.open);
}

#[test]
fn the_removal_dialog_names_what_it_deletes_and_what_stays() {
    let open = remove_confirmation("acme/widgets#7", true);
    assert_eq!(open.title, "Remove a review");
    assert!(open.message.contains("acme/widgets#7"));
    assert!(open.message.contains("deleted from this computer"));
    assert!(open.message.contains("transcript are kept"));
    assert!(open.message.contains("nothing is posted"));
    let closed = remove_confirmation("acme/widgets#7", false);
    assert_eq!(closed.title, "Delete what is left of a review");
    assert!(closed.message.contains("already closed"));
    assert!(closed.message.contains("stays closed"));
}

// --- Starting, following, and cancelling ------------------------------------

#[test]
fn a_start_for_an_address_no_host_recognises_fails_with_a_fixed_text() {
    let fixture = Fixture::new();
    let address = "https://example.invalid/acme/widgets/pull/7?token=secret-value";
    let operation = fixture
        .service
        .review_start(fixture.start_request(address))
        .expect("the start began");

    let view = fixture.finished(operation);

    assert_eq!(view.state, ReviewOperationState::Failed);
    let error = view.error.expect("an error");
    assert_eq!(error.code, "review_address_unrecognised");
    // Core's fixed text says nothing was sent and where a host is added (ADR-0146).
    assert!(
        error.message.contains("nothing was sent")
            && error.message.contains("Settings > System > Source control"),
        "{}",
        error.message
    );
    for text in [&error.code, &error.message] {
        assert!(!text.contains("example.invalid") && !text.contains("secret-value"));
    }
    assert!(view.session.is_none());
    assert!(
        fixture.store().review_workspaces().is_empty(),
        "nothing was recorded"
    );
    assert_eq!(fixture.tree(TreeView::Active).indexed_sessions, 0);
}

#[test]
fn a_start_whose_skill_is_not_enabled_fails_before_any_request() {
    let fixture = Fixture::new();
    let operation = fixture
        .service
        .review_start(fixture.start_request("https://github.com/acme/widgets/pull/7"))
        .expect("the start began");

    let view = fixture.finished(operation);

    assert_eq!(view.state, ReviewOperationState::Failed);
    let error = view.error.expect("an error");
    assert!(!error.code.is_empty());
    assert_eq!(error.message, "the review skill cannot be bound");
    assert!(fixture.store().review_workspaces().is_empty());
    let reviews = fixture.store().review_folder_root().expect("root");
    assert!(
        !reviews.exists() || fs::read_dir(&reviews).expect("reviews").next().is_none(),
        "no review folder was made"
    );
}

#[test]
fn a_start_checks_its_request_before_it_begins() {
    let fixture = Fixture::new();
    let service = &fixture.service;
    let valid = "https://github.com/acme/widgets/pull/7";

    let error = service
        .review_start(ReviewStartRequest {
            skill: "Not A Skill!".to_owned(),
            ..fixture.start_request(valid)
        })
        .expect_err("skill name");
    assert_eq!(error.code(), "invalid_request");

    for address in [String::new(), "a".repeat(MAX_URL_BYTES + 1)] {
        let error = service
            .review_start(fixture.start_request(&address))
            .expect_err("address");
        assert_eq!(error.code(), "review_address_unrecognised");
        assert_eq!(error.message(), UrlRefusal::Unrecognised.reason());
    }

    let error = service
        .review_start(ReviewStartRequest {
            setup: Some(SessionSetupChoice {
                setup_id: Uuid::new_v4(),
                model: String::new(),
                reasoning_effort: None,
            }),
            ..fixture.start_request(valid)
        })
        .expect_err("expired setup");
    assert_eq!(error.code(), "invalid_request");
    assert_eq!(
        error.message(),
        "Provider setup expired. Choose the provider again."
    );
    assert!(
        fixture
            .inner()
            .lock_review_ops()
            .expect("table")
            .operations
            .is_empty(),
        "no refused request began an operation"
    );
}

#[test]
fn a_finished_start_reports_its_session_with_the_review_mark() {
    let fixture = Fixture::new();
    let review = fixture.review("acme/widgets", "context");
    let (review_id, session_id) = (review.id, review.session_id);
    let operation = fixture
        .spawn(move |_, _, _| {
            Ok(StartedReview {
                review_id,
                session_id,
                partial: false,
                incomplete: BTreeMap::new(),
            })
        })
        .expect("began");

    let view = fixture.finished(operation);

    assert_eq!(view.state, ReviewOperationState::Done);
    assert_eq!(view.error, None);
    assert!(!view.cancel_requested);
    let session = view.session.expect("the session");
    assert_eq!(session.session_id, session_id);
    assert_eq!(session.review, Some(ReviewMark::Open));
    assert_eq!(session.title, "acme/widgets#7");
    // Cancelling a start that is over changes nothing.
    let after = fixture.cancel(operation).expect("cancel");
    assert_eq!(after.state, ReviewOperationState::Done);
    assert!(!after.cancel_requested);
}

#[test]
fn a_running_start_shows_the_first_phase_until_it_ends() {
    let fixture = Fixture::new();
    let release = Arc::new(AtomicBool::new(false));
    let wait = Arc::clone(&release);
    let operation = fixture
        .spawn(move |_, _, _| {
            wait_only_for(&wait);
            cancelled()
        })
        .expect("began");

    let view = fixture.progress(operation).expect("progress");
    assert_eq!(view.state, ReviewOperationState::Running);
    assert_eq!(view.operation_id, operation.operation_id);
    assert_eq!(
        (view.phase.as_str(), view.done, view.total),
        ("starting", 0, 0)
    );
    assert!(!view.cancel_requested);
    assert!(view.error.is_none() && view.session.is_none());

    release.store(true, Ordering::Release);
    assert_eq!(
        fixture.finished(operation).state,
        ReviewOperationState::Cancelled
    );
}

#[test]
fn cancelling_a_running_start_ends_it_as_cancelled() {
    let fixture = Fixture::new();
    let operation = fixture
        .spawn(|_, _, cancel| {
            wait_for(&AtomicBool::new(false), cancel);
            cancelled()
        })
        .expect("began");

    let view = fixture.cancel(operation).expect("cancel");
    assert!(view.cancel_requested);

    let view = fixture.finished(operation);
    assert_eq!(view.state, ReviewOperationState::Cancelled);
    assert!(view.cancel_requested);
    assert!(view.error.is_none() && view.session.is_none());
}

#[test]
fn removing_a_host_cancels_the_starts_in_flight() {
    let fixture = Fixture::new();
    // The fixture's host exists once a review has been started from it.
    fixture.review("acme/widgets", "context");
    let operation = fixture
        .spawn(|_, _, cancel| {
            wait_for(&AtomicBool::new(false), cancel);
            cancelled()
        })
        .expect("began");
    assert_eq!(
        fixture.progress(operation).expect("progress").state,
        ReviewOperationState::Running
    );
    let revision = fixture.store().revision();

    fixture
        .service
        .settings_remove_review_host(
            ReviewHostRemoveRequest {
                revision,
                name: HOST_NAME.to_owned(),
            },
            &Answers::with(&[true]),
        )
        .expect("host removed");

    let view = fixture.finished(operation);
    assert_eq!(view.state, ReviewOperationState::Cancelled);
    assert!(view.cancel_requested);
}

#[test]
fn replacing_a_hosts_token_cancels_the_starts_in_flight() {
    let fixture = Fixture::new();
    fixture.review("acme/widgets", "context");
    let operation = fixture
        .spawn(|_, _, cancel| {
            wait_for(&AtomicBool::new(false), cancel);
            cancelled()
        })
        .expect("began");
    let request: ReviewHostTokenRequest = serde_json::from_value(serde_json::json!({
        "revision": fixture.store().revision(),
        "name": HOST_NAME,
        "token": "replacement-token-value",
    }))
    .expect("a request");

    fixture
        .service
        .settings_set_review_host_token(request)
        .expect("token replaced");

    let view = fixture.finished(operation);
    assert_eq!(view.state, ReviewOperationState::Cancelled);
    assert!(view.cancel_requested);
}

#[test]
fn a_declined_removal_cancels_nothing() {
    let fixture = Fixture::new();
    fixture.review("acme/widgets", "context");
    let release = Arc::new(AtomicBool::new(false));
    let wait = Arc::clone(&release);
    let operation = fixture
        .spawn(move |_, _, _| {
            wait_only_for(&wait);
            cancelled()
        })
        .expect("began");
    let revision = fixture.store().revision();

    let error = fixture
        .service
        .settings_remove_review_host(
            ReviewHostRemoveRequest {
                revision,
                name: HOST_NAME.to_owned(),
            },
            &Answers::with(&[false]),
        )
        .expect_err("declined");

    assert_eq!(error.code(), "cancelled");
    let view = fixture.progress(operation).expect("progress");
    assert_eq!(view.state, ReviewOperationState::Running);
    assert!(!view.cancel_requested);
    release.store(true, Ordering::Release);
    fixture.finished(operation);
}

/// A dialog that records another host while it shows, as the trusted CLI could.
struct ChangesWhileAsking<'a>(&'a Fixture);

impl SettingsPrompt for ChangesWhileAsking<'_> {
    fn pick_folder(&self, _purpose: FolderPurpose, _start: Option<&Path>) -> Option<PathBuf> {
        None
    }

    fn confirm(&self, _confirmation: &Confirmation) -> bool {
        let mut store = self.0.store();
        let credentials = CredentialStore::open(&self.0.data).expect("credential store");
        let revision = store.revision();
        drop(
            store
                .add_review_host(
                    &credentials,
                    &NewReviewHost {
                        name: "another",
                        kind: ReviewHostKind::GitLab,
                        base_url: None,
                        organization: None,
                    },
                    &Secret::new(b"another-review-desktop-token-77".to_vec()).expect("token"),
                    revision,
                )
                .expect("another host"),
        );
        true
    }
}

#[test]
fn a_change_that_will_be_refused_cancels_no_start() {
    let fixture = Fixture::new();
    fixture.review("acme/widgets", "context");
    let release = Arc::new(AtomicBool::new(false));
    let wait = Arc::clone(&release);
    let operation = fixture
        .spawn(move |_, _, _| {
            wait_only_for(&wait);
            cancelled()
        })
        .expect("began");
    let revision = fixture.store().revision();
    let token = |revision: u64, name: &str| -> ReviewHostTokenRequest {
        serde_json::from_value(serde_json::json!({
            "revision": revision,
            "name": name,
            "token": "replacement-token-value",
        }))
        .expect("a request")
    };
    let assert_untouched = |what: &str| {
        let view = fixture.progress(operation).expect("progress");
        assert_eq!(view.state, ReviewOperationState::Running, "{what}");
        assert!(!view.cancel_requested, "{what}");
    };

    // A token for a revision that has passed, and for a host nothing records.
    let error = fixture
        .service
        .settings_set_review_host_token(token(revision + 3, HOST_NAME))
        .expect_err("stale");
    assert_eq!(error.code(), "stale_revision");
    assert_untouched("a stale token change");
    let error = fixture
        .service
        .settings_set_review_host_token(token(revision, "nobody"))
        .expect_err("unknown host");
    assert_eq!(error.code(), "control");
    assert_untouched("a token change for an unknown host");

    // A removal that the operator confirms while the settings change under it.
    let error = fixture
        .service
        .settings_remove_review_host(
            ReviewHostRemoveRequest {
                revision,
                name: HOST_NAME.to_owned(),
            },
            &ChangesWhileAsking(&fixture),
        )
        .expect_err("stale after the dialog");
    assert_eq!(error.code(), "stale_revision");
    assert!(
        fixture.store().review_host(HOST_NAME).is_some(),
        "not removed"
    );
    assert_untouched("a removal made stale by its own dialog");

    release.store(true, Ordering::Release);
    fixture.finished(operation);
}

#[test]
fn an_unknown_operation_is_not_found() {
    let fixture = Fixture::new();
    let unknown = ReviewOperation {
        operation_id: Uuid::new_v4(),
    };
    assert_eq!(
        fixture.progress(unknown).expect_err("unknown").code(),
        "not_found"
    );
    assert_eq!(
        fixture.cancel(unknown).expect_err("unknown").code(),
        "not_found"
    );
}

#[test]
fn a_third_start_is_busy_while_two_run_and_a_finished_one_makes_room() {
    let fixture = Fixture::new();
    let release = Arc::new(AtomicBool::new(false));
    let begin = |fixture: &Fixture| {
        let wait = Arc::clone(&release);
        fixture.spawn(move |_, _, _| {
            wait_only_for(&wait);
            cancelled()
        })
    };
    let first = begin(&fixture).expect("first");
    let second = begin(&fixture).expect("second");

    let error = begin(&fixture).expect_err("a third");
    assert_eq!(error.code(), "busy");
    assert_eq!(
        error.message(),
        "Two reviews are already being fetched. Wait for one to finish."
    );
    // The public command shares the limit.
    let error = fixture
        .service
        .review_start(fixture.start_request("https://github.com/acme/widgets/pull/7"))
        .expect_err("a third");
    assert_eq!(error.code(), "busy");

    release.store(true, Ordering::Release);
    fixture.finished(first);
    fixture.finished(second);
    let third = begin(&fixture);
    assert!(third.is_ok(), "a place is free again");
    // The third waits on the same flag, which is already set.
    fixture.finished(third.expect("third"));
}

#[test]
fn a_failed_start_reports_core_s_fixed_code_and_text_only() {
    let fixture = Fixture::new();
    let cases: Vec<(StartError, &str, &str)> = vec![
        (
            StartError::Status(404),
            "review_host_not_found",
            "the review host answered 404: the pull request does not exist, or the token cannot see its repository (a private repository the token has no access to answers 404)",
        ),
        (
            StartError::Status(502),
            "review_host_server_error",
            "the review host answered with status 502",
        ),
        (
            StartError::Malformed,
            "review_host_response_invalid",
            "the review host's response is not in the documented form",
        ),
        (
            StartError::Refused("review_host_unknown", "the review host is not recorded"),
            "review_host_unknown",
            "the review host is not recorded",
        ),
        (
            StartError::Folder("could not write"),
            "review_folder_failed",
            "the review folder could not be used: could not write",
        ),
    ];
    for (error, code, message) in cases {
        let operation = fixture
            .spawn(move |_, _, _| Err(StartFailure::Review(error)))
            .expect("began");
        let view = fixture.finished(operation);
        assert_eq!(view.state, ReviewOperationState::Failed);
        let reported = view.error.expect("an error");
        assert_eq!(
            (reported.code.as_str(), reported.message.as_str()),
            (code, message)
        );
    }
    let operation = fixture
        .spawn(|_, _, _| Err(StartFailure::Desktop(DesktopError::stale_revision())))
        .expect("began");
    let reported = fixture.finished(operation).error.expect("an error");
    assert_eq!(reported.code, DesktopError::stale_revision().code());
    assert_eq!(reported.message, DesktopError::stale_revision().message());
}

#[test]
fn a_start_thread_that_panics_is_reported_as_stopped_unexpectedly() {
    let fixture = Fixture::new();
    let operation = fixture
        .spawn(|_, _, _| panic!("a test thread ends without a result"))
        .expect("began");
    let view = fixture.finished(operation);
    assert_eq!(view.state, ReviewOperationState::Failed);
    let error = view.error.expect("an error");
    assert_eq!(error.code, "internal");
    assert_eq!(error.message, "The review start stopped unexpectedly.");
}

#[test]
fn only_the_latest_sixteen_finished_operations_are_kept() {
    let fixture = Fixture::new();
    let mut operations = Vec::new();
    for _ in 0..18 {
        let operation = fixture
            .spawn(|_, _, _| Err(StartFailure::Review(StartError::Malformed)))
            .expect("began");
        // Each one is read to its end, which also joins its thread.
        fixture.finished(operation);
        operations.push(operation);
    }
    // One more read joins and evicts whatever is left.
    fixture.progress(operations[17]).expect("the latest");
    for operation in &operations[..2] {
        assert_eq!(
            fixture.progress(*operation).expect_err("evicted").code(),
            "not_found"
        );
    }
    for operation in &operations[2..] {
        assert_eq!(
            fixture.progress(*operation).expect("kept").state,
            ReviewOperationState::Failed
        );
    }
}

// --- The settings-change flag a start redeems its setup under ---------------

#[test]
fn a_start_takes_the_settings_flag_once_a_running_change_ends() {
    let fixture = Fixture::new();
    let inner = fixture.inner();
    inner.settings_change.store(true, Ordering::Release);
    thread::scope(|scope| {
        scope.spawn(|| {
            thread::sleep(Duration::from_millis(120));
            inner.settings_change.store(false, Ordering::Release);
        });
        let guard = take_settings_flag(inner, &CancelToken::new()).expect("the flag");
        // While held, nothing else takes it.
        assert_eq!(
            ChangeGuard::take(&inner.settings_change)
                .err()
                .expect("held")
                .code(),
            "settings_change_running"
        );
        drop(guard);
    });
    assert!(!inner.settings_change.load(Ordering::Acquire));
}

#[test]
fn a_cancelled_start_does_not_wait_for_the_settings_flag() {
    let fixture = Fixture::new();
    let inner = fixture.inner();
    inner.settings_change.store(true, Ordering::Release);
    let cancel = CancelToken::new();
    cancel.cancel();
    let started = Instant::now();
    let error = take_settings_flag(inner, &cancel)
        .err()
        .expect("the flag is held");
    assert_eq!(error.code(), "settings_change_running");
    assert!(started.elapsed() < Duration::from_secs(5), "no long wait");
    inner.settings_change.store(false, Ordering::Release);
}

// --- Shutdown ---------------------------------------------------------------

#[test]
fn shutdown_cancels_and_joins_running_starts_and_refuses_later_ones() {
    let fixture = Fixture::new();
    let operation = fixture
        .spawn(|_, _, cancel| {
            wait_for(&AtomicBool::new(false), cancel);
            cancelled()
        })
        .expect("began");

    let report = fixture.service.shutdown(Duration::from_secs(10));

    assert_eq!(report.review_starts_still_running, 0);
    assert_eq!(report.still_running, 0);
    let view = fixture.progress(operation).expect("progress");
    assert_eq!(view.state, ReviewOperationState::Cancelled);
    assert!(view.cancel_requested);
    let error = fixture
        .service
        .review_start(fixture.start_request("https://github.com/acme/widgets/pull/7"))
        .expect_err("after shutdown");
    assert_eq!(error.code(), "shutting_down");
    let error = fixture
        .spawn(|_, _, _| cancelled())
        .expect_err("after shutdown");
    assert_eq!(error.code(), "shutting_down");
}

#[test]
fn shutdown_reports_a_start_that_does_not_stop_within_the_grace_period() {
    let fixture = Fixture::new();
    let release = Arc::new(AtomicBool::new(false));
    let wait = Arc::clone(&release);
    let operation = fixture
        .spawn(move |_, _, _| {
            // A step that cannot be interrupted.
            wait_only_for(&wait);
            cancelled()
        })
        .expect("began");

    let started = Instant::now();
    let report = fixture.service.shutdown(Duration::from_millis(150));

    assert_eq!(report.review_starts_still_running, 1);
    assert!(
        started.elapsed() < Duration::from_secs(20),
        "shutdown stayed bounded"
    );
    release.store(true, Ordering::Release);
    assert_eq!(
        fixture.finished(operation).state,
        ReviewOperationState::Cancelled
    );
}

#[test]
fn shutdown_with_no_start_reports_none() {
    let fixture = Fixture::new();
    let report = fixture.service.shutdown(Duration::from_millis(50));
    assert_eq!(report.review_starts_still_running, 0);
}

// --- A closed review runs no turn ---------------------------------------------

/// Run one chat turn of `session_id` against `endpoint`.
fn chat_turn_of(
    fixture: &Fixture,
    session_id: Uuid,
    endpoint: &str,
) -> Result<crate::ChatTurnOutput, crate::AppError> {
    let path = fixture
        .inner()
        .resolve_path(session_id)
        .expect("journal path");
    let mut journal = SessionJournal::open(&path).expect("journal");
    let mut settings = crate::ChatSettings::new(endpoint, "fixture", 131_072);
    settings.max_output_tokens = 64;
    crate::run_chat_turn(
        &mut journal,
        &fixture.data,
        &crate::ChatTurnInput {
            message: "look",
            settings: &settings,
            token: None,
            skills: &[],
            git_worker: None,
        },
        &mut crate::ChatHooks::default(),
    )
}

fn listener() -> (std::net::TcpListener, String) {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind");
    listener.set_nonblocking(true).expect("nonblocking");
    let endpoint = format!("http://{}/v1", listener.local_addr().expect("address"));
    (listener, endpoint)
}

#[test]
fn a_review_closed_in_the_store_only_runs_no_turn_and_sends_no_request() {
    let fixture = Fixture::new();
    let review = fixture.review("acme/widgets", "context");
    // The store closes the review; the journal never records review.closed.
    fixture.close_in_store(&review, ReviewCloseReason::Removed);
    assert_eq!(fixture.closed_in_journal(review.session_id), None);
    let (listener, endpoint) = listener();

    let error = chat_turn_of(&fixture, review.session_id, &endpoint).expect_err("closed review");

    assert_eq!(error.code(), "review_closed");
    assert!(
        matches!(listener.accept(), Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock),
        "no provider request was made"
    );
    assert_eq!(fixture.closed_in_journal(review.session_id), None);
}

/// The check a turn repeats before its first request sees a review closed
/// after the turn was admitted, and passes an open one.
#[test]
fn the_check_before_the_first_request_sees_a_review_closed_meanwhile() {
    let fixture = Fixture::new();
    let review = fixture.review("acme/widgets", "context");
    let path = fixture
        .inner()
        .resolve_path(review.session_id)
        .expect("journal path");
    let journal = SessionJournal::open(&path).expect("journal");
    assert!(crate::tool_mode::refuse_closed_review(&fixture.data, &journal).is_ok());

    fixture.close_in_store(&review, ReviewCloseReason::Removed);

    let error =
        crate::tool_mode::refuse_closed_review(&fixture.data, &journal).expect_err("closed review");
    assert_eq!(error.code(), "review_closed");
}

#[test]
fn an_open_review_is_not_refused_as_closed() {
    let fixture = Fixture::new();
    let review = fixture.review("acme/widgets", "context");
    let (_listener, endpoint) = listener();

    // The fixture's bound skill is not installed, so the turn stops at the
    // skill check, after the review check and before any request.
    let error = chat_turn_of(&fixture, review.session_id, &endpoint).expect_err("no skill");

    assert_eq!(error.code(), "skill_withdrawn");
}
