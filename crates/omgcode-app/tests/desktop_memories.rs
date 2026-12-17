//! The `settings` window's Memories page through the desktop service
//! (ADR-0169): adding, editing, deleting, and switching, with the store's
//! revision checks and the scopes the page may offer.

mod common;

use std::fs;
use std::path::Path;

use omgcode_app::TokenSource;
use omgcode_app::desktop::{
    DesktopConfig, DesktopService, MemoryAddRequest, MemoryDeleteRequest, MemoryPreviewRequest,
    MemoryScopeKind, MemorySourceKind, MemorySwitchesRequest, MemoryUpdateRequest,
};
use omgcode_core::control::ControlStore;
use omgcode_core::memory;
use omgcode_core::policy::PermissionSet;
use uuid::Uuid;

use common::{Fixture, json_of};

fn service(data: &Path) -> DesktopService {
    DesktopService::open(DesktopConfig {
        data_root: data.to_path_buf(),
        endpoint: "http://127.0.0.1:1234/v1".to_owned(),
        token_source: TokenSource::Environment,
        stream: false,
        claude_code: omgcode_app::desktop::ClaudeCodeHost::default(),
    })
    .expect("open desktop service")
}

fn add(scope: MemoryScopeKind, workspace_id: Option<Uuid>, text: &str) -> MemoryAddRequest {
    MemoryAddRequest {
        scope,
        workspace_id,
        text: text.to_owned(),
        enabled: true,
        always: false,
    }
}

#[test]
fn an_empty_store_shows_both_switches_on_the_workspaces_and_no_memories() {
    let fixture = Fixture::new();
    let workspace = fixture.workspace("project", PermissionSet::default());
    let view = service(&fixture.data)
        .settings_memories()
        .expect("the page loads");
    assert!(view.use_memories);
    assert!(view.proposals);
    assert!(view.error.is_none());
    assert!(view.memories.is_empty());
    assert_eq!(view.max_text_bytes, 2048);
    assert_eq!(view.max_memories, 500);
    assert_eq!(view.workspaces.len(), 1);
    assert_eq!(view.workspaces[0].workspace_id, workspace.id);
    // Reading the page creates nothing.
    assert!(!fixture.data.join("memories-v1").exists());
}

#[test]
fn add_edit_and_delete_check_the_revision_the_page_showed() {
    let fixture = Fixture::new();
    let workspace = fixture.workspace("project", PermissionSet::default());
    let service = service(&fixture.data);

    let view = service
        .settings_memory_add(add(
            MemoryScopeKind::Workspace,
            Some(workspace.id),
            "  Use PostgreSQL 17.  ",
        ))
        .expect("added");
    assert_eq!(view.memories.len(), 1);
    let saved = view.memories[0].clone();
    assert_eq!(saved.text, "Use PostgreSQL 17.", "trimmed");
    assert_eq!(saved.scope, MemoryScopeKind::Workspace);
    assert_eq!(saved.workspace_id, Some(workspace.id));
    assert!(saved.workspace_registered);
    assert_eq!(saved.source, MemorySourceKind::Operator);
    assert_eq!(saved.source_session_id, None);

    let update = |revision: u64, text: &str| MemoryUpdateRequest {
        id: saved.id,
        revision,
        scope: MemoryScopeKind::Global,
        workspace_id: None,
        text: text.to_owned(),
        enabled: false,
        always: true,
    };
    let view = service
        .settings_memory_update(update(saved.revision, "Use PostgreSQL 18."))
        .expect("edited");
    let edited = view.memories[0].clone();
    assert_eq!(edited.text, "Use PostgreSQL 18.");
    assert_eq!(edited.scope, MemoryScopeKind::Global);
    assert!(!edited.enabled);
    assert!(edited.always);
    assert!(edited.revision > saved.revision);

    // An edit or delete made against the older view is refused.
    let stale = service
        .settings_memory_update(update(saved.revision, "Use MySQL."))
        .expect_err("a stale edit");
    assert_eq!(stale.code(), "memory_conflict");
    let stale = service
        .settings_memory_delete(MemoryDeleteRequest {
            id: saved.id,
            revision: saved.revision,
        })
        .expect_err("a stale delete");
    assert_eq!(stale.code(), "memory_conflict");

    let view = service
        .settings_memory_delete(MemoryDeleteRequest {
            id: edited.id,
            revision: edited.revision,
        })
        .expect("deleted");
    assert!(view.memories.is_empty());
    let gone = service
        .settings_memory_delete(MemoryDeleteRequest {
            id: edited.id,
            revision: edited.revision,
        })
        .expect_err("already deleted");
    assert_eq!(gone.code(), "memory_not_found");
}

#[test]
fn a_scope_must_name_a_workspace_the_page_offers() {
    let fixture = Fixture::new();
    fixture.workspace("project", PermissionSet::default());
    let service = service(&fixture.data);
    for (scope, workspace_id) in [
        (MemoryScopeKind::Workspace, Some(Uuid::new_v4())),
        (MemoryScopeKind::Workspace, None),
        (MemoryScopeKind::Global, Some(Uuid::new_v4())),
    ] {
        let refused = service
            .settings_memory_add(add(scope, workspace_id, "A note."))
            .expect_err("refused");
        assert_eq!(
            refused.code(),
            "invalid_request",
            "{scope:?} {workspace_id:?}"
        );
    }
    assert!(
        service
            .settings_memories()
            .expect("page")
            .memories
            .is_empty()
    );
}

#[test]
fn a_refused_text_is_reported_by_its_store_code() {
    let fixture = Fixture::new();
    let service = service(&fixture.data);
    for (text, code) in [
        ("", "memory_text_invalid"),
        (
            "key sk-ant-api03-0123456789abcdef",
            "memory_looks_like_credential",
        ),
    ] {
        let refused = service
            .settings_memory_add(add(MemoryScopeKind::Global, None, text))
            .expect_err("refused");
        assert_eq!(refused.code(), code);
    }
    let long = "x".repeat(2049);
    let refused = service
        .settings_memory_add(add(MemoryScopeKind::Global, None, &long))
        .expect_err("too long");
    assert_eq!(refused.code(), "memory_text_invalid");
}

#[test]
fn switching_use_off_keeps_every_memory() {
    let fixture = Fixture::new();
    let service = service(&fixture.data);
    service
        .settings_memory_add(add(MemoryScopeKind::Global, None, "Prefer metric units."))
        .expect("added");
    let view = service
        .settings_set_memory_switches(MemorySwitchesRequest {
            use_memories: Some(false),
            proposals: None,
        })
        .expect("switched");
    assert!(!view.use_memories);
    assert!(view.proposals, "a switch that is not given is kept");
    // A second page that changes only proposals does not restore use.
    let view = service
        .settings_set_memory_switches(MemorySwitchesRequest {
            use_memories: None,
            proposals: Some(false),
        })
        .expect("switched");
    assert!(!view.use_memories);
    assert!(!view.proposals);
    assert_eq!(view.memories.len(), 1);
    let stored = memory::load(&fixture.data).expect("load");
    assert!(!stored.settings.use_memories);
    assert_eq!(stored.records.len(), 1);
}

#[test]
fn a_damaged_store_is_shown_as_an_error_and_not_rewritten() {
    let fixture = Fixture::new();
    let service = service(&fixture.data);
    service
        .settings_memory_add(add(MemoryScopeKind::Global, None, "Prefer metric units."))
        .expect("added");
    let file = fixture.data.join("memories-v1").join("memories.json");
    fs::write(&file, b"{not json").expect("damage the store");

    let view = service.settings_memories().expect("the page still loads");
    let error = view.error.expect("an error");
    assert_eq!(error.code, "memory_store_damaged");
    assert!(
        !error.message.contains(&*fixture.data.to_string_lossy()),
        "no path: {}",
        error.message
    );
    assert!(view.memories.is_empty());
    let refused = service
        .settings_memory_add(add(MemoryScopeKind::Global, None, "Another."))
        .expect_err("no change to a damaged store");
    assert_eq!(refused.code(), "memory_store_damaged");
    assert_eq!(fs::read(&file).expect("read"), b"{not json");
}

#[test]
fn the_view_serializes_each_memory_with_its_declared_keys() {
    let fixture = Fixture::new();
    let service = service(&fixture.data);
    let view = service
        .settings_memory_add(add(MemoryScopeKind::Global, None, "Prefer metric units."))
        .expect("added");
    let value = json_of(&view);
    assert_eq!(value["memories"][0]["scope"], "global");
    assert_eq!(value["memories"][0]["source"], "operator");
    assert!(value["memories"][0]["workspace_id"].is_null());
    assert!(value["error"].is_null());
}

#[test]
fn the_list_text_makes_an_invisible_character_visible_and_the_editor_keeps_the_saved_text() {
    let fixture = Fixture::new();
    let service = service(&fixture.data);
    let view = service
        .settings_memory_add(add(
            MemoryScopeKind::Global,
            None,
            "Prefer\u{200B} SI units.",
        ))
        .expect("added");
    let saved = &view.memories[0];
    assert_eq!(saved.text, "Prefer\u{200B} SI units.");
    assert!(!saved.display_text.contains('\u{200B}'));
    assert!(
        saved.display_text.contains("\\u{200b}"),
        "{}",
        saved.display_text
    );
}

/// A settings store held past the wait fails each change before the memory
/// store is touched, so a change is never saved and then reported failed.
#[test]
fn a_busy_settings_store_fails_each_change_before_anything_is_saved() {
    let fixture = Fixture::new();
    fixture.workspace("project", PermissionSet::default());
    let service = service(&fixture.data);
    let saved = service
        .settings_memory_add(add(MemoryScopeKind::Global, None, "Keep me."))
        .expect("added")
        .memories[0]
        .clone();
    let before = memory::load(&fixture.data).expect("load");

    let held = ControlStore::open(&fixture.data).expect("hold the settings store");
    let busy = service
        .settings_memory_add(add(MemoryScopeKind::Global, None, "Never saved."))
        .expect_err("add");
    assert_eq!(busy.code(), "busy");
    let busy = service
        .settings_memory_update(MemoryUpdateRequest {
            id: saved.id,
            revision: saved.revision,
            scope: MemoryScopeKind::Global,
            workspace_id: None,
            text: "Changed.".to_owned(),
            enabled: false,
            always: true,
        })
        .expect_err("update");
    assert_eq!(busy.code(), "busy");
    let busy = service
        .settings_memory_delete(MemoryDeleteRequest {
            id: saved.id,
            revision: saved.revision,
        })
        .expect_err("delete");
    assert_eq!(busy.code(), "busy");
    let busy = service
        .settings_set_memory_switches(MemorySwitchesRequest {
            use_memories: Some(false),
            proposals: Some(false),
        })
        .expect_err("switches");
    assert_eq!(busy.code(), "busy");
    drop(held);

    assert_eq!(memory::load(&fixture.data).expect("load"), before);
}

#[test]
fn a_draft_preview_is_the_list_text_and_saves_nothing() {
    let fixture = Fixture::new();
    let service = service(&fixture.data);
    let preview = service
        .settings_memory_preview(&MemoryPreviewRequest {
            text: "Prefer\u{200B} SI\u{202E} units.".to_owned(),
        })
        .expect("preview");
    assert!(
        preview.display_text.contains("\\u{200b}"),
        "{}",
        preview.display_text
    );
    assert!(
        preview.display_text.contains("\\u{202e}"),
        "{}",
        preview.display_text
    );
    assert!(!preview.display_text.contains('\u{200B}'));
    // As a save trims it.
    let trimmed = service
        .settings_memory_preview(&MemoryPreviewRequest {
            text: "  Prefer metric units.\n ".to_owned(),
        })
        .expect("preview");
    assert_eq!(trimmed.display_text, "Prefer metric units.");
    let too_long = service
        .settings_memory_preview(&MemoryPreviewRequest {
            text: "x".repeat(4 * memory::MAX_MEMORY_TEXT_BYTES + 1),
        })
        .expect_err("bounded");
    assert_eq!(too_long.code(), "invalid_request");
    assert!(
        !fixture.data.join("memories-v1").exists(),
        "nothing is written"
    );
}
