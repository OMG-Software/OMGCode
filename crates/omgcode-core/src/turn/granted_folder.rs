//! Folders granted to a workspace, as the model's file tools address them
//! (ADR-0118).
//!
//! The read, list, and six file-write tools take an optional `folder`
//! argument. Absent, a call means the workspace exactly as before. Present, it
//! names one folder the operator granted to the workspace, and the call's path
//! is relative to that folder.
//!
//! Nothing here grants authority. The advertised names are a convenience
//! chosen from one settings snapshot at the start of a turn. Every call is
//! resolved again against the live settings at dispatch, needs the folder's
//! own tick for the tool, and then runs under the workspace's `deny`,
//! `prompt`, or `allow` preference for the operation. A name that resolves to
//! nothing, or to a folder without the tick, is a recoverable refusal and
//! never falls back to the workspace.

use serde_json::{Value, json};

use super::{ToolCall, ToolCallError, ToolDefinition, ToolExecution, ToolName, known_tool};
use crate::control::{ControlStore, FolderAccess};
use crate::policy::{PermissionSet, WorkspaceId};
use crate::session::{MessageRole, RecordedMessage, ToolOutcome};

/// What a tool needs of a granted folder.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Need {
    /// The read and list tools: the folder's `read` tick.
    Read,
    /// The six file-write tools: the `write` tick, and the `read` tick as
    /// well, because every write tool first performs a live read of its
    /// target. This is the rule the workspace applies too: its write tools
    /// need `read` to permit (`PermissionSet::model_write`).
    Write,
}

impl Need {
    /// Whether a folder with `access` carries what the tool needs.
    pub(super) const fn met_by(self, access: FolderAccess) -> bool {
        match self {
            Self::Read => access.read,
            Self::Write => access.read && access.write,
        }
    }

    /// The one-sentence description of the `folder` property.
    const fn description(self) -> &'static str {
        match self {
            Self::Read => {
                "Name of a granted folder outside the workspace to read from; omit it for the workspace. The path is then relative to that folder."
            }
            Self::Write => {
                "Name of a granted folder outside the workspace to change; omit it for the workspace. Every path of the call is then relative to that folder."
            }
        }
    }
}

/// What a tool needs of a granted folder, or `None` for a tool that has no
/// `folder` argument (the command and web-fetch tools).
pub(super) const fn need_of(name: ToolName) -> Option<Need> {
    match name {
        ToolName::ReadFile | ToolName::ListDirectory => Some(Need::Read),
        ToolName::EditFile
        | ToolName::MultiEditFile
        | ToolName::CreateFile
        | ToolName::CreateDirectory
        | ToolName::RenameFile
        | ToolName::DeleteFile => Some(Need::Write),
        ToolName::Command | ToolName::WebFetch => None,
    }
}

/// One granted folder as one settings snapshot recorded it: its name and
/// ticks, in the order granted.
pub(super) struct GrantedName {
    name: String,
    access: FolderAccess,
}

/// The folders granted to a workspace, from one settings snapshot.
pub(super) fn granted(control: &ControlStore, workspace_id: WorkspaceId) -> Vec<GrantedName> {
    control
        .granted_folders(workspace_id)
        .map(|folder| GrantedName {
            name: folder.name().to_owned(),
            access: folder.access(),
        })
        .collect()
}

/// Check the shape of a `folder` argument: a string that is a valid folder
/// name. Whether a folder of that name is granted is decided at dispatch.
pub(super) fn parse_name(value: &Value) -> Result<String, ToolCallError> {
    value
        .as_str()
        .filter(|name| ControlStore::is_valid_folder_name(name))
        .map(str::to_owned)
        .ok_or(ToolCallError::InvalidArguments)
}

/// Add the `folder` property to a file tool's definition when the snapshot
/// holds at least one folder that carries what the tool needs. Its allowed
/// values are exactly those folders' names. With none, the definition is left
/// byte for byte as it was, and so is any other tool's.
pub(super) fn advertise(definition: &mut ToolDefinition, folders: &[GrantedName]) {
    let Some(need) = known_tool(definition.name).and_then(need_of) else {
        return;
    };
    let names: Vec<&str> = folders
        .iter()
        .filter(|folder| need.met_by(folder.access))
        .map(|folder| folder.name.as_str())
        .collect();
    if names.is_empty() {
        return;
    }
    if let Some(properties) = definition
        .parameters
        .get_mut("properties")
        .and_then(Value::as_object_mut)
    {
        properties.insert(
            "folder".to_owned(),
            json!({
                "type": "string",
                "enum": names,
                "description": need.description(),
            }),
        );
    }
}

/// Add the `folder` property to `definition` for the folders named in
/// `folders`, each with its name and operations, exactly as a request does.
/// A turn does this itself; a caller that sizes a request uses it to measure
/// the largest definitions settings can produce.
pub fn advertise_folders(definition: &mut ToolDefinition, folders: &[(String, FolderAccess)]) {
    let folders: Vec<GrantedName> = folders
        .iter()
        .map(|(name, access)| GrantedName {
            name: name.clone(),
            access: *access,
        })
        .collect();
    advertise(definition, &folders);
}

/// How many bytes advertising `folders` adds to the eight file tool
/// definitions in a request, so a caller that reserves room for the
/// definitions counts a workspace's granted folders and nothing more. Zero
/// when no folder carries what any tool needs.
pub fn folder_schema_bytes(folders: &[(String, FolderAccess)]) -> usize {
    let granted: Vec<GrantedName> = folders
        .iter()
        .map(|(name, access)| GrantedName {
            name: name.clone(),
            access: *access,
        })
        .collect();
    let mut definitions = super::tool_definitions();
    definitions.extend(
        crate::policy::WriteTool::ALL
            .into_iter()
            .map(|tool| super::write_tool_definition(tool, true)),
    );
    let size = |definition: &ToolDefinition| {
        serde_json::to_vec(&definition.parameters).map_or(0, |bytes| bytes.len())
    };
    definitions
        .iter()
        .map(|definition| {
            let mut advertised = definition.clone();
            advertise(&mut advertised, &granted);
            size(&advertised).saturating_sub(size(definition))
        })
        .sum()
}

/// What a saved tool message says about a granted folder.
enum SavedFolder {
    /// It names none, or it is a refusal that read nothing from one.
    None,
    /// It holds data read from the grant with this scope identifier.
    Scope(WorkspaceId),
    /// It names a folder but not the grant, so its source cannot be checked.
    Unverifiable,
}

/// The folder a saved tool message came from. A result from a granted folder
/// carries top-level `"folder"` and `"folder_id"` fields in its JSON body (see
/// [`named`]). File text sits inside a string value of that body, so it cannot
/// add either. Refusals and approval notices have no folder data.
fn result_folder(text: &str) -> SavedFolder {
    let Some((_, body)) = text.split_once("]:\n") else {
        return SavedFolder::None;
    };
    let Ok(value) = serde_json::from_str::<Value>(body) else {
        return SavedFolder::None;
    };
    if value.get("folder").is_none()
        || value.get("error").is_some()
        || matches!(
            value.get("status").and_then(Value::as_str),
            Some("approval_required" | "approval_denied" | "approval_expired")
        )
    {
        return SavedFolder::None;
    }
    value
        .get("folder_id")
        .and_then(Value::as_str)
        .and_then(|id| id.parse::<WorkspaceId>().ok())
        .map_or(SavedFolder::Unverifiable, SavedFolder::Scope)
}

/// Check that a text filter kept the binding of a result that carries folder data.
pub(super) fn retains_result_scope(original: &str, filtered: &str) -> bool {
    if original == filtered {
        return true;
    }
    match result_folder(original) {
        SavedFolder::Scope(scope) => {
            matches!(result_folder(filtered), SavedFolder::Scope(filtered) if filtered == scope)
        }
        _ => true,
    }
}

/// The granted folders that a session's saved tool messages hold data from.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SavedFolders {
    scopes: Vec<WorkspaceId>,
    unverifiable: bool,
}

/// The grants that a session's saved tool messages hold data from, each once,
/// and whether any message names a folder without saying which grant. Taken
/// from the journal before a compaction starts, so the check against live
/// settings needs no hold on the journal.
pub fn saved_result_folders(messages: &[RecordedMessage]) -> SavedFolders {
    let mut saved = SavedFolders::default();
    for message in messages.iter().filter(|m| m.role == MessageRole::Tool) {
        match result_folder(&message.text) {
            SavedFolder::None => {}
            SavedFolder::Scope(scope) => saved.scopes.push(scope),
            SavedFolder::Unverifiable => saved.unverifiable = true,
        }
    }
    saved.scopes.sort();
    saved.scopes.dedup();
    saved
}

/// Whether live settings let a session's saved tool results, and a summary
/// built from them, be sent to the model again (ADR-0118).
///
/// The workspace must still allow model reads, as before. Beyond that, every
/// grant that a saved tool message holds data from (see [`saved_result_folders`])
/// must still exist for this workspace with `read`. It is the grant, by its scope
/// identifier, and not a folder of the same name: a result read from a grant that
/// was removed or lost `read` is data the operator withdrew, and a later grant
/// that reuses its name does not bring it back. A message that names a folder
/// without its grant cannot be checked and withholds the results. One
/// such result withholds all saved tool results of the session, because a
/// summary of earlier messages cannot be split into what came from where.
/// Restoring `read` on the original grant restores replay.
pub fn replay_authorized(
    control: &ControlStore,
    workspace_id: WorkspaceId,
    saved_folders: &SavedFolders,
) -> bool {
    let Some(workspace) = control.workspace(workspace_id) else {
        return false;
    };
    workspace.permissions().model_read().permits()
        && !saved_folders.unverifiable
        && saved_folders.scopes.iter().all(|scope| {
            control
                .granted_folder(*scope)
                .is_some_and(|folder| folder.workspace_id() == workspace_id && folder.access().read)
        })
}

/// Where one file call lands, with the preferences that apply there.
pub(super) struct CallScope {
    /// The file-layer scope identifier: the workspace's own, or the granted
    /// folder's. It keys the broker target, the approval digest, and the
    /// checkpoint store. The session binding and the approval record stay the
    /// workspace's.
    pub(super) id: WorkspaceId,
    /// The preferences in force for this scope: the workspace's own, or the
    /// workspace's with every operation the folder lacks denied.
    pub(super) permissions: PermissionSet,
}

/// Resolve the folder a call names against the live settings.
///
/// A call that names none lands in the workspace with `workspace_permissions`,
/// so every existing call behaves as before. A call that names a folder needs
/// one the workspace holds now, that carries what the tool needs. A refusal is
/// a recoverable result that the caller returns unchanged; the turn continues
/// and the action journal records the call as refused.
pub(super) fn resolve(
    control: &ControlStore,
    workspace_id: WorkspaceId,
    workspace_permissions: PermissionSet,
    call: &ToolCall,
) -> Result<CallScope, Box<ToolExecution>> {
    let Some(name) = call.folder.as_deref() else {
        return Ok(CallScope {
            id: workspace_id,
            permissions: workspace_permissions,
        });
    };
    let Some(need) = need_of(call.name) else {
        // The parser accepts the argument only for tools that have it.
        return Err(Box::new(ToolExecution::recoverable(
            "invalid_request",
            call,
        )));
    };
    let Some(folder) = control.granted_folder_named(workspace_id, name) else {
        return Err(Box::new(ToolExecution::recoverable_detail(
            "folder_not_granted",
            call,
            "No folder with this name is granted to the workspace. Nothing ran. Use a name the tool lists, or omit folder for the workspace.",
        )));
    };
    if !need.met_by(folder.access()) {
        let mut refused = ToolExecution::recoverable_detail(
            "folder_access_denied",
            call,
            "The operator did not allow this operation in that folder. Nothing ran. Use another folder, or omit folder for the workspace.",
        );
        refused.outcome = ToolOutcome::Denied;
        return Err(Box::new(refused));
    }
    let Some((_, permissions)) = control.scope_permissions(folder.id()) else {
        // A grant that has no owner is a damaged settings state.
        return Err(Box::new(ToolExecution::recoverable(
            "invalid_request",
            call,
        )));
    };
    Ok(CallScope {
        id: folder.id(),
        permissions,
    })
}

/// The scope a recorded call would have been dispatched in, for approval
/// review: the workspace, or the granted folder the call names when the
/// workspace holds it now with what the tool needs. `None` when it does not,
/// so the call cannot be what an approval is bound to.
pub(super) fn review_scope(
    control: &ControlStore,
    workspace_id: WorkspaceId,
    call: &ToolCall,
) -> Option<WorkspaceId> {
    let Some(name) = call.folder.as_deref() else {
        return Some(workspace_id);
    };
    let folder = control.granted_folder_named(workspace_id, name)?;
    need_of(call.name)?
        .met_by(folder.access())
        .then(|| folder.id())
}

/// How the action journal names a path in a granted folder: `@<name>/<path>`,
/// and `@<name>/` for the folder's own root.
pub(super) fn journal_target(name: &str, path: &str) -> String {
    format!("@{name}/{path}")
}

/// The words that name a folder in an approval summary, such as
/// ` in folder "docs"`, or nothing for the workspace. A folder name holds at
/// most 32 ASCII letters, digits, `.`, `-`, and `_`, so it needs no cleaning.
pub(super) fn summary_tag(folder: Option<&str>) -> String {
    folder.map_or_else(String::new, |name| format!(" in folder \"{name}\""))
}

/// Add `"folder": "<name>"` to a result body when the call named a folder, and
/// `"folder_id"`, the grant's scope identifier, once dispatch resolved it. The
/// identifier is what binds a saved result to its grant: a name can be reused
/// by a later grant of another directory.
pub(super) fn named(call: &ToolCall, mut body: Value) -> Value {
    if let (Some(name), Some(object)) = (call.folder.as_deref(), body.as_object_mut()) {
        object.insert("folder".to_owned(), json!(name));
        if let Some(scope) = call.folder_scope {
            object.insert("folder_id".to_owned(), json!(scope.to_string()));
        }
    }
    body
}
