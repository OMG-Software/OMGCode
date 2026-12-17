//! A data root with one registered workspace, shared by the package store's
//! review-binding and update tests.

use std::fs;
use std::path::PathBuf;

use super::*;
use crate::test_support::private_data_root;

/// Fields drop in declaration order: the store holds the journal open, so it
/// must drop before the directory that contains the journal.
pub(super) struct Fixture {
    pub(super) store: ControlStore,
    pub(super) data: PathBuf,
    pub(super) sources: PathBuf,
    pub(super) workspace: WorkspaceId,
    pub(super) _directory: tempfile::TempDir,
}

pub(super) fn fixture() -> Fixture {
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

pub(super) fn name(text: &str) -> SkillName {
    SkillName::new(text).expect("name")
}

impl Fixture {
    /// Write `SKILL.md` for a folder named `folder` whose manifest names
    /// `manifest_name`, and return the folder.
    pub(super) fn write_source(&self, folder: &str, manifest_name: &str, body: &str) -> PathBuf {
        let source = self.sources.join(folder);
        fs::create_dir_all(&source).expect("source");
        fs::write(
            source.join("SKILL.md"),
            format!("---\nname: {manifest_name}\ndescription: Reviews a change.\n---\n{body}"),
        )
        .expect("SKILL.md");
        source
    }

    /// Write a skill folder named `text` and import it with `purpose`, disabled.
    pub(super) fn import(&mut self, text: &str, purpose: SkillPurpose, body: &str) -> SkillRecord {
        let source = self.write_source(text, text, body);
        let revision = self.store.revision();
        self.store
            .import_skill(&source, purpose, revision)
            .expect("import")
            .record
    }
}
