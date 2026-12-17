//! Updating a registered skill from a new copy of its folder (ADR-0167): one
//! journal event replaces the record, keeps its purpose and settings, and the
//! previous stored copy is deleted.

use std::fs;
use std::path::{Path, PathBuf};

use super::*;
use crate::control::{SkillScope, SkillSetting};
use crate::test_support::private_data_root;

/// Fields drop in declaration order: the store holds the journal open, so it
/// must drop before the directory that contains the journal.
struct Fixture {
    store: ControlStore,
    data: PathBuf,
    sources: PathBuf,
    workspace: WorkspaceId,
    _directory: tempfile::TempDir,
}

fn fixture() -> Fixture {
    let directory = tempfile::tempdir().expect("temporary directory");
    let data = directory.path().join("data");
    private_data_root(&data);
    let root = directory.path().join("projects");
    let work = root.join("work");
    fs::create_dir_all(&work).expect("workspace");
    let sources = directory.path().join("sources");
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
        sources,
        workspace,
        _directory: directory,
    }
}

fn name(text: &str) -> SkillName {
    SkillName::new(text).expect("name")
}

impl Fixture {
    /// Write `SKILL.md` for a folder named `folder` whose manifest names
    /// `manifest_name`, and return the folder.
    fn write_source(&self, folder: &str, manifest_name: &str, body: &str) -> PathBuf {
        let source = self.sources.join(folder);
        fs::create_dir_all(&source).expect("source");
        fs::write(
            source.join("SKILL.md"),
            format!("---\nname: {manifest_name}\ndescription: Demonstrates a skill.\n---\n{body}"),
        )
        .expect("SKILL.md");
        source
    }

    fn import(&mut self, text: &str, purpose: SkillPurpose, body: &str) -> SkillRecord {
        let source = self.write_source(text, text, body);
        let revision = self.store.revision();
        self.store
            .import_skill(&source, purpose, revision)
            .expect("import")
            .record
    }

    fn update(&mut self, text: &str, source: &Path) -> Result<UpdatedSkill, SkillOperationError> {
        let revision = self.store.revision();
        self.store.update_skill(&name(text), source, revision)
    }

    fn set(&mut self, text: &str, scope: SkillScope, setting: SkillSetting) {
        let revision = self.store.revision();
        self.store
            .set_skill_enablement(&name(text), scope, setting, revision)
            .expect("setting");
    }

    fn package_directories(&self) -> Vec<String> {
        match fs::read_dir(self.data.join("skills-v1").join("packages")) {
            Ok(entries) => {
                let mut names: Vec<String> = entries
                    .map(|entry| {
                        entry
                            .expect("a package directory entry can be read")
                            .file_name()
                            .to_string_lossy()
                            .into_owned()
                    })
                    .collect();
                names.sort();
                names
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(error) => panic!("package directory could not be inspected: {error}"),
        }
    }
}

fn id_text(record: &SkillRecord) -> String {
    record.skill_id().hyphenated().to_string()
}

#[test]
fn given_an_enabled_skill_when_updated_then_the_new_text_keeps_its_place_and_settings() {
    let mut fixture = fixture();
    fixture.import("first-skill", SkillPurpose::General, "First.\n");
    let old = fixture.import("demo-skill", SkillPurpose::General, "Old steps.\n");
    fixture.import("last-skill", SkillPurpose::General, "Last.\n");
    fixture.set(
        "demo-skill",
        SkillScope::Application,
        SkillSetting::Disabled,
    );
    let workspace = fixture.workspace;
    fixture.set(
        "demo-skill",
        SkillScope::Workspace {
            workspace_id: workspace,
        },
        SkillSetting::Enabled,
    );
    let source = fixture.write_source("demo-skill", "demo-skill", "New steps.\n");
    let revision = fixture.store.revision();

    let updated = fixture.update("demo-skill", &source).expect("update");

    assert_eq!(updated.previous, old);
    assert_ne!(updated.record.skill_id(), old.skill_id());
    assert_ne!(updated.record.skill_md_sha256(), old.skill_md_sha256());
    assert!(updated.previous_package_error.is_none());
    assert_eq!(fixture.store.revision(), revision + 1);
    let names: Vec<&str> = fixture
        .store
        .skills()
        .iter()
        .map(|record| record.name().as_str())
        .collect();
    assert_eq!(names, ["first-skill", "demo-skill", "last-skill"]);
    let status = fixture
        .store
        .skill_statuses(Some(workspace))
        .into_iter()
        .find(|status| status.skill.name() == &name("demo-skill"))
        .expect("status");
    assert_eq!(status.skill, updated.record);
    assert_eq!(status.application, Some(false));
    assert_eq!(status.workspace_overrides.len(), 1);
    assert_eq!(status.effective, Some(true));
    let loaded = fixture
        .store
        .load_enabled_skill(workspace, &name("demo-skill"))
        .expect("the new text loads where the old did");
    assert_eq!(loaded.loaded.body, "New steps.\n");
    assert!(!fixture.package_directories().contains(&id_text(&old)));
    assert!(
        fixture
            .package_directories()
            .contains(&id_text(&updated.record))
    );
    assert!(source.join("SKILL.md").is_file());
}

#[test]
fn given_an_update_when_the_store_is_reopened_then_replay_has_the_new_record_and_settings() {
    let mut fixture = fixture();
    fixture.import("demo-skill", SkillPurpose::General, "Old.\n");
    fixture.set("demo-skill", SkillScope::Application, SkillSetting::Enabled);
    let source = fixture.write_source("demo-skill", "demo-skill", "New.\n");
    let updated = fixture.update("demo-skill", &source).expect("update");
    let expected = fixture.store.skill_statuses(None);
    let data = fixture.data.clone();
    let Fixture {
        store, _directory, ..
    } = fixture;
    drop(store);

    let reopened = ControlStore::open(&data).expect("replay");

    assert_eq!(
        reopened.skill(&name("demo-skill")),
        Some(&updated.record),
        "replay applies the replacement"
    );
    let statuses = reopened.skill_statuses(None);
    assert_eq!(statuses.len(), expected.len());
    assert_eq!(statuses[0].application, Some(true));
}

#[test]
fn given_a_loaded_skill_when_updated_then_the_running_selection_is_withdrawn() {
    let mut fixture = fixture();
    fixture.import("demo-skill", SkillPurpose::General, "Old.\n");
    fixture.set("demo-skill", SkillScope::Application, SkillSetting::Enabled);
    let workspace = fixture.workspace;
    let enabled = fixture
        .store
        .load_enabled_skill(workspace, &name("demo-skill"))
        .expect("load");
    let prompt = SkillPrompt {
        skill_id: enabled.record.skill_id(),
        name: enabled.record.name().clone(),
        purpose: SkillPurpose::General,
        skill_md_sha256: enabled.loaded.skill_md_sha256,
        body: enabled.loaded.body,
        enablement_changes: enabled.enablement_changes,
    };
    assert!(
        fixture
            .store
            .skill_selection_current(workspace, std::slice::from_ref(&prompt))
    );
    let source = fixture.write_source("demo-skill", "demo-skill", "New.\n");

    fixture.update("demo-skill", &source).expect("update");

    assert!(!fixture.store.skill_selection_current(workspace, &[prompt]));
}

#[test]
fn given_a_bound_review_skill_when_updated_then_it_stays_a_review_skill_and_the_binding_ends() {
    let mut fixture = fixture();
    fixture.import("pr-review", SkillPurpose::Review, "Review it.\n");
    fixture.set("pr-review", SkillScope::Application, SkillSetting::Enabled);
    let binding = fixture
        .store
        .review_skill_binding(&name("pr-review"))
        .expect("binding");
    let source = fixture.write_source("pr-review", "pr-review", "Review it again.\n");

    let updated = fixture.update("pr-review", &source).expect("update");

    assert_eq!(updated.record.purpose(), SkillPurpose::Review);
    assert!(
        fixture
            .store
            .enabled_review_skill(&name("pr-review"))
            .is_some()
    );
    assert_eq!(
        fixture
            .store
            .load_bound_skill(&binding)
            .expect_err("the bound copy was replaced")
            .code(),
        "skill_withdrawn"
    );
    fixture
        .store
        .review_skill_binding(&name("pr-review"))
        .expect("a new session binds the new copy");
}

#[test]
fn given_an_unregistered_name_or_another_folder_when_updated_then_nothing_is_copied() {
    let mut fixture = fixture();
    let old = fixture.import("demo-skill", SkillPurpose::General, "Old.\n");
    let revision = fixture.store.revision();

    let unknown = fixture.write_source("other-skill", "other-skill", "Other.\n");
    let error = fixture
        .update("other-skill", &unknown)
        .expect_err("not registered");
    assert_eq!(error.code(), "skill_not_found");

    let error = fixture
        .update("demo-skill", &unknown)
        .expect_err("another skill's folder");
    assert_eq!(error.code(), "skill_name_mismatch");

    assert_eq!(fixture.store.revision(), revision);
    assert_eq!(fixture.package_directories(), vec![id_text(&old)]);
    assert_eq!(fixture.store.skill(&name("demo-skill")), Some(&old));
}

#[test]
fn given_an_invalid_new_copy_when_updated_then_the_previous_skill_stays() {
    let mut fixture = fixture();
    let old = fixture.import("demo-skill", SkillPurpose::General, "Old.\n");
    fixture.set("demo-skill", SkillScope::Application, SkillSetting::Enabled);
    // The folder has the right name, but its manifest names another skill.
    let source = fixture.write_source("demo-skill", "other-skill", "New.\n");
    let revision = fixture.store.revision();

    let error = fixture
        .update("demo-skill", &source)
        .expect_err("the importer refuses the name");

    assert_eq!(error.code(), "skill_name_directory_mismatch");
    assert_eq!(fixture.store.revision(), revision);
    assert_eq!(fixture.store.skill(&name("demo-skill")), Some(&old));
    assert_eq!(fixture.package_directories(), vec![id_text(&old)]);
    let workspace = fixture.workspace;
    fixture
        .store
        .load_enabled_skill(workspace, &name("demo-skill"))
        .expect("the previous copy still loads");
}

#[test]
fn given_a_stale_revision_when_updated_then_nothing_is_copied() {
    let mut fixture = fixture();
    let old = fixture.import("demo-skill", SkillPurpose::General, "Old.\n");
    let source = fixture.write_source("demo-skill", "demo-skill", "New.\n");
    let stale = fixture.store.revision().saturating_sub(1);

    let error = fixture
        .store
        .update_skill(&name("demo-skill"), &source, stale)
        .expect_err("stale revision");

    assert!(matches!(
        error,
        SkillOperationError::Control(ControlError::Conflict { .. })
    ));
    assert_eq!(fixture.package_directories(), vec![id_text(&old)]);
}
