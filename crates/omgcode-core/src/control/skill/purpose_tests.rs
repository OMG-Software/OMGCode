//! The `purpose` of a registered skill (ADR-0142): how it is recorded, which
//! enablement it accepts, and what replay refuses.

use super::*;
use std::fs;
use std::path::PathBuf;

use crate::control::{ControlError, ControlStore, FILE_NAME};

const DIGEST_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const DIGEST_B: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

/// Fields drop in declaration order: the store holds the journal open, so it
/// must drop before the directory that contains the journal.
struct Fixture {
    store: ControlStore,
    data: PathBuf,
    workspace: WorkspaceId,
    _directory: tempfile::TempDir,
}

fn fixture() -> Fixture {
    let directory = tempfile::tempdir().expect("temporary directory");
    let data = directory.path().join("data");
    let root = directory.path().join("projects");
    let work = root.join("work");
    fs::create_dir_all(&work).expect("workspace directory");
    let mut store = ControlStore::open(&data).expect("store");
    store.set_development_root(&root, 0).expect("root");
    let revision = store.revision();
    let workspace = store
        .register_workspace(&work, revision)
        .expect("workspace")
        .id();
    Fixture {
        store,
        data,
        workspace,
        _directory: directory,
    }
}

fn name(text: &str) -> SkillName {
    SkillName::new(text).expect("valid skill name")
}

fn registration(text: &str, purpose: SkillPurpose) -> SkillRegistration {
    SkillRegistration {
        skill_id: Uuid::new_v4(),
        name: name(text),
        purpose,
        description: "Reviews a change.".into(),
        license: None,
        compatibility: None,
        metadata: BTreeMap::new(),
        allowed_tools: Vec::new(),
        package_sha256: DIGEST_A.into(),
        skill_md_sha256: DIGEST_B.into(),
        skill_md_bytes: 100,
        file_count: 1,
        total_bytes: 100,
        source: "C:\\skills\\example".into(),
    }
}

impl Fixture {
    fn add(&mut self, text: &str, purpose: SkillPurpose) -> SkillRecord {
        let revision = self.store.revision();
        self.store
            .add_skill(&registration(text, purpose), revision)
            .expect("skill")
    }

    fn set(
        &mut self,
        text: &str,
        scope: SkillScope,
        setting: SkillSetting,
    ) -> Result<SkillRecord, ControlError> {
        let revision = self.store.revision();
        self.store
            .set_skill_enablement(&name(text), scope, setting, revision)
    }

    fn journal(&self) -> String {
        // The journal file is locked while the store is open, so re-encode
        // the events the store holds; they equal the bytes on disk.
        self.store
            .entries
            .iter()
            .map(|entry| serde_json::to_string(entry).expect("event JSON") + "\n")
            .collect()
    }

    fn workspace_scope(&self) -> SkillScope {
        SkillScope::Workspace {
            workspace_id: self.workspace,
        }
    }
}

fn copy_journal(text: &str) -> (tempfile::TempDir, PathBuf) {
    let directory = tempfile::tempdir().expect("copy");
    let path = directory.path().join("data");
    drop(ControlStore::open(&path).expect("directory"));
    fs::write(path.join(FILE_NAME), text).expect("fixture");
    (directory, path)
}

/// Replay `text` from a fresh data root. Tuple fields drop in order, so the
/// store, which holds the journal open, drops before its directory.
fn replay(text: &str) -> (Result<ControlStore, ControlError>, tempfile::TempDir) {
    let (directory, path) = copy_journal(text);
    (ControlStore::open(&path), directory)
}

fn replay_refused(text: &str) {
    let (result, _directory) = replay(text);
    assert!(
        matches!(result, Err(ControlError::Invalid(_))),
        "{:?}",
        result.err()
    );
}

fn added_line(journal: &str, text: &str) -> serde_json::Value {
    let needle = format!(r#""name":"{text}""#);
    serde_json::from_str(
        journal
            .lines()
            .find(|line| line.contains("skill_added") && line.contains(&needle))
            .expect("skill_added line"),
    )
    .expect("json")
}

/// A general record keeps the shape earlier versions read; a review record
/// adds `purpose`, so earlier versions, which deny unknown fields, refuse it.
#[test]
fn given_both_purposes_when_added_then_only_a_review_record_carries_the_field() {
    let mut fixture = fixture();
    let general = fixture.add("planner", SkillPurpose::General);
    let review = fixture.add("reviewer", SkillPurpose::Review);
    assert_eq!(general.purpose(), SkillPurpose::General);
    assert_eq!(review.purpose(), SkillPurpose::Review);

    let journal = fixture.journal();
    let general_line = added_line(&journal, "planner");
    let review_line = added_line(&journal, "reviewer");
    assert!(general_line["action"]["payload"].get("purpose").is_none());
    assert_eq!(review_line["action"]["payload"]["purpose"], "review");

    let Fixture { data, store, .. } = fixture;
    drop(store);
    let store = ControlStore::open(&data).expect("replay");
    assert_eq!(
        store.skill(&name("planner")).map(SkillRecord::purpose),
        Some(SkillPurpose::General)
    );
    assert_eq!(
        store.skill(&name("reviewer")).map(SkillRecord::purpose),
        Some(SkillPurpose::Review)
    );
}

/// A review skill has only the application setting: every workspace setting,
/// `inherit` included, is refused and records nothing.
#[test]
fn given_a_review_skill_when_a_workspace_setting_is_requested_then_it_is_refused() {
    let mut fixture = fixture();
    fixture.add("reviewer", SkillPurpose::Review);
    let before = fixture.store.revision();
    let scope = fixture.workspace_scope();
    for setting in [
        SkillSetting::Enabled,
        SkillSetting::Disabled,
        SkillSetting::Inherit,
    ] {
        match fixture.set("reviewer", scope, setting) {
            Err(ControlError::Skill(refusal)) => {
                assert_eq!(refusal, SkillRefusal::ReviewSkillApplicationOnly);
                assert_eq!(refusal.code(), "review_skill_application_only");
            }
            other => panic!("expected a refusal, got {other:?}"),
        }
    }
    assert_eq!(fixture.store.revision(), before);
    let status = &fixture.store.skill_statuses(None)[0];
    assert!(status.workspace_overrides.is_empty());
}

/// The application setting enables a review skill for review sessions only:
/// a workspace's per-turn selection never sees it.
#[test]
fn given_an_enabled_review_skill_when_resolved_then_only_the_review_lookup_returns_it() {
    let mut fixture = fixture();
    fixture.add("reviewer", SkillPurpose::Review);
    fixture.add("planner", SkillPurpose::General);
    assert!(
        fixture
            .store
            .enabled_review_skill(&name("reviewer"))
            .is_none()
    );

    fixture
        .set("reviewer", SkillScope::Application, SkillSetting::Enabled)
        .expect("enable the review skill");
    fixture
        .set("planner", SkillScope::Application, SkillSetting::Enabled)
        .expect("enable the general skill");

    let workspace = fixture.workspace;
    assert!(
        fixture
            .store
            .enabled_review_skill(&name("reviewer"))
            .is_some()
    );
    assert!(
        fixture
            .store
            .effective_skill(workspace, &name("reviewer"))
            .is_none()
    );
    // A general skill is never a review skill, whatever its setting.
    assert!(
        fixture
            .store
            .enabled_review_skill(&name("planner"))
            .is_none()
    );
    assert!(
        fixture
            .store
            .effective_skill(workspace, &name("planner"))
            .is_some()
    );
    let statuses = fixture.store.skill_statuses(Some(workspace));
    let review = statuses
        .iter()
        .find(|status| status.skill.name() == &name("reviewer"))
        .expect("review status");
    assert_eq!(review.application, Some(true));
    assert_eq!(review.effective, Some(false));
    let general = statuses
        .iter()
        .find(|status| status.skill.name() == &name("planner"))
        .expect("general status");
    assert_eq!(general.effective, Some(true));

    fixture
        .set("reviewer", SkillScope::Application, SkillSetting::Disabled)
        .expect("disable the review skill");
    assert!(
        fixture
            .store
            .enabled_review_skill(&name("reviewer"))
            .is_none()
    );
}

/// Both purposes share the 64-skill limit.
#[test]
fn given_a_registry_full_of_both_purposes_when_one_more_is_added_then_too_many_skills() {
    let mut fixture = fixture();
    for index in 0..MAX_REGISTERED_SKILLS {
        let purpose = if index % 2 == 0 {
            SkillPurpose::General
        } else {
            SkillPurpose::Review
        };
        fixture.add(&format!("skill-{index}"), purpose);
    }
    for purpose in [SkillPurpose::General, SkillPurpose::Review] {
        let revision = fixture.store.revision();
        let result = fixture
            .store
            .add_skill(&registration("one-more", purpose), revision);
        assert!(
            matches!(
                result,
                Err(ControlError::Skill(SkillRefusal::TooManySkills))
            ),
            "{result:?}"
        );
    }
}

/// Replay revalidates the purpose and the review rule on enablement.
#[test]
fn given_a_tampered_purpose_or_review_override_when_replayed_then_it_is_refused() {
    let mut fixture = fixture();
    fixture.add("reviewer", SkillPurpose::Review);
    fixture.add("planner", SkillPurpose::General);
    fixture
        .set("planner", fixture.workspace_scope(), SkillSetting::Enabled)
        .expect("a general workspace override");
    let original = fixture.journal();
    let reviewer_id = fixture
        .store
        .skill(&name("reviewer"))
        .expect("reviewer")
        .skill_id()
        .to_string();
    let planner_id = fixture
        .store
        .skill(&name("planner"))
        .expect("planner")
        .skill_id()
        .to_string();
    let (replayed, _directory) = replay(&original);
    replayed.expect("the original replays");

    // An unknown purpose value.
    let unknown = original.replacen(r#""purpose":"review""#, r#""purpose":"admin""#, 1);
    assert_ne!(unknown, original);
    replay_refused(&unknown);

    // A workspace override pointed at the review skill.
    let lines: Vec<&str> = original.lines().collect();
    let enablement = lines
        .iter()
        .position(|line| line.contains("skill_enablement_set"))
        .expect("enablement line");
    let retargeted = lines[enablement].replacen(&planner_id, &reviewer_id, 1);
    assert_ne!(retargeted, lines[enablement]);
    let mut tampered = lines;
    tampered[enablement] = &retargeted;
    replay_refused(&(tampered.join("\n") + "\n"));

    // The general skill relabelled `review` keeps its workspace override,
    // which replay refuses.
    let relabelled = original.replacen(
        r#""name":"planner","#,
        r#""name":"planner","purpose":"review","#,
        1,
    );
    assert_ne!(relabelled, original);
    replay_refused(&relabelled);
}

/// An explicit `general` is read as the default; it is not written back.
#[test]
fn given_an_explicit_general_purpose_when_replayed_then_it_is_the_default() {
    let mut fixture = fixture();
    fixture.add("planner", SkillPurpose::General);
    let original = fixture.journal();
    let explicit = original.replacen(
        r#""name":"planner","#,
        r#""name":"planner","purpose":"general","#,
        1,
    );
    assert_ne!(explicit, original);
    let (store, _directory) = replay(&explicit);
    let store = store.expect("an explicit general purpose replays");
    assert_eq!(
        store.skill(&name("planner")).map(SkillRecord::purpose),
        Some(SkillPurpose::General)
    );
    let encoded = serde_json::to_value(store.skill(&name("planner"))).expect("record JSON");
    assert!(encoded.get("purpose").is_none());
}
