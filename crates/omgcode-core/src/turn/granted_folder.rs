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

use std::collections::BTreeSet;

use serde_json::{Value, json};

use super::{ToolCall, ToolCallError, ToolDefinition, ToolExecution, ToolName, known_tool};
use crate::control::{ControlStore, FolderAccess, MAX_GRANTED_FOLDERS};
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
/// `folder` argument (the command, web-fetch, and Git read tools).
pub(super) const fn need_of(name: ToolName) -> Option<Need> {
    match name {
        ToolName::ReadFile | ToolName::ListDirectory => Some(Need::Read),
        ToolName::EditFile
        | ToolName::MultiEditFile
        | ToolName::CreateFile
        | ToolName::CreateDirectory
        | ToolName::RenameFile
        | ToolName::DeleteFile => Some(Need::Write),
        ToolName::Command
        | ToolName::WebFetch
        | ToolName::GitRead
        | ToolName::GitWrite
        | ToolName::ReviewFetchFile
        | ToolName::ReviewDraftComment
        | ToolName::MemoryPropose => None,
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

/// What a tool result says about the granted folders it could read.
#[derive(Eq, PartialEq)]
enum ResultFolders {
    /// It names none, or it is a refusal that read nothing from one.
    None,
    /// It holds file data from this scope.
    File(WorkspaceId),
    /// The folders made available to a command, including an empty set.
    Command(BTreeSet<WorkspaceId>),
    /// The result may contain folder data whose source cannot be checked.
    Unverifiable,
}

/// Read provenance only from the tool's JSON envelope. File text and command
/// output are string fields, so they cannot add top-level keys.
fn result_folders(text: &str) -> ResultFolders {
    let Some((label, body)) = text.split_once("]:\n") else {
        return ResultFolders::None;
    };
    // Web results can contain arbitrary page text, including JSON. Only a
    // result labelled by the workspace tools can supply folder provenance.
    if !label.ends_with("; source core_observed; untrusted workspace data") {
        return ResultFolders::None;
    }
    let Ok(value) = serde_json::from_str::<Value>(body) else {
        return if label.starts_with("Tool result [call ") {
            ResultFolders::Unverifiable
        } else {
            ResultFolders::None
        };
    };
    let status = value.get("status").and_then(Value::as_str);
    if value.get("tool").and_then(Value::as_str) == Some(ToolName::Command.as_str())
        && status == Some("executed")
    {
        return command_folders(&value).map_or(ResultFolders::Unverifiable, ResultFolders::Command);
    }
    if value.get("command_folder_ids").is_some()
        || value.get("stdout").is_some()
        || value.get("stderr").is_some()
    {
        return ResultFolders::Unverifiable;
    }
    if value.get("folder").is_none()
        || value.get("error").is_some()
        || matches!(
            status,
            Some("approval_required" | "approval_denied" | "approval_expired")
        )
    {
        return ResultFolders::None;
    }
    value
        .get("folder_id")
        .and_then(Value::as_str)
        .and_then(|id| id.parse::<WorkspaceId>().ok())
        .map_or(ResultFolders::Unverifiable, ResultFolders::File)
}

/// Read the scope IDs of a command's sandbox snapshot. Missing, malformed
/// or duplicate IDs cannot establish which folders it could read.
fn command_folders(value: &Value) -> Option<BTreeSet<WorkspaceId>> {
    let ids = value.get("command_folder_ids")?.as_array()?;
    if ids.len() > MAX_GRANTED_FOLDERS {
        return None;
    }
    let parsed = ids
        .iter()
        .map(|id| id.as_str()?.parse().ok())
        .collect::<Option<BTreeSet<_>>>()?;
    (parsed.len() == ids.len()).then_some(parsed)
}

/// The notice recorded in place of a result whose folder binding was lost.
pub(super) const WITHHELD_SCOPE_RESULT: &str =
    "Tool result withheld because its folder ID could not be preserved.";

/// Check that a text filter kept the binding of a result that carries folder data.
pub(super) fn retains_result_scope(original: &str, filtered: &str) -> bool {
    if original == filtered {
        return true;
    }
    let folders = result_folders(original);
    folders == ResultFolders::None || folders == result_folders(filtered)
}

/// The granted folders that a session's saved tool messages hold data from.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SavedFolders {
    file_scopes: BTreeSet<WorkspaceId>,
    command_scopes: BTreeSet<WorkspaceId>,
    unverifiable: bool,
}

impl SavedFolders {
    /// Whether all collected results are free of folder dependencies.
    pub(super) fn is_empty(&self) -> bool {
        !self.unverifiable && self.file_scopes.is_empty() && self.command_scopes.is_empty()
    }

    /// Collect the grants a result can depend on. More distinct IDs than the
    /// workspace can hold means they cannot all still be authorized.
    pub(super) fn add_result(&mut self, text: &str) {
        if self.unverifiable {
            return;
        }
        self.add_provenance(result_folders(text));
    }

    fn add_provenance(&mut self, provenance: ResultFolders) {
        match provenance {
            ResultFolders::None => {}
            ResultFolders::File(scope) => {
                self.file_scopes.insert(scope);
            }
            ResultFolders::Command(scopes) => self.command_scopes.extend(scopes),
            ResultFolders::Unverifiable => self.unverifiable = true,
        }
        if self.file_scopes.union(&self.command_scopes).count() > MAX_GRANTED_FOLDERS {
            self.unverifiable = true;
        }
    }
}

/// Collect provenance from the journal before compaction. This lets the
/// live settings check run without holding the journal.
pub fn saved_result_folders(messages: &[RecordedMessage]) -> SavedFolders {
    let mut saved = SavedFolders::default();
    for message in messages.iter().filter(|m| m.role == MessageRole::Tool) {
        let provenance = result_folders(&message.text);
        if message.command_output
            && !matches!(&provenance, ResultFolders::Command(_))
            && message.text != WITHHELD_SCOPE_RESULT
        {
            saved.unverifiable = true;
        } else {
            saved.add_provenance(provenance);
        }
        if saved.unverifiable {
            break;
        }
    }
    saved
}

/// Whether live settings let a session's saved tool results, and a summary
/// built from them, be sent to the model again (ADR-0118).
///
/// The workspace must still allow model reads, as before. Beyond that, every
/// grant that a saved tool message holds data from (see [`saved_result_folders`])
/// must still exist for this workspace with `read`. A command scope also
/// needs `execute`. A new grant of the same name has a different ID. One
/// unverifiable or unauthorized result withholds all saved tool results of
/// the session because an earlier summary cannot be split by source.
pub fn replay_authorized(
    control: &ControlStore,
    workspace_id: WorkspaceId,
    saved_folders: &SavedFolders,
) -> bool {
    control
        .session_tool_permissions(workspace_id)
        .is_some_and(|permissions| permissions.model_read().permits())
        && folders_authorized(control, workspace_id, saved_folders, true)
}

/// Check the scope of output generated in the active turn. Command output
/// may come from an Execute-only folder until the next turn treats it as
/// saved data under the read policy.
pub(super) fn live_result_folders_authorized(
    control: &ControlStore,
    workspace_id: WorkspaceId,
    folders: &SavedFolders,
) -> bool {
    folders.is_empty()
        || (control
            .session_tool_permissions(workspace_id)
            .is_some_and(|permissions| {
                permissions.model_read().permits()
                    && (folders.command_scopes.is_empty() || permissions.model_command().permits())
            })
            && folders_authorized(control, workspace_id, folders, false))
}

fn folders_authorized(
    control: &ControlStore,
    workspace_id: WorkspaceId,
    folders: &SavedFolders,
    require_command_read: bool,
) -> bool {
    // A worktree uses its parent's granted folders (ADR-0164).
    let owner = control.settings_owner(workspace_id);
    let access = |scope| {
        control
            .granted_folder(scope)
            .filter(|folder| folder.workspace_id() == owner)
            .map(|folder| folder.access())
    };
    !folders.unverifiable
        && folders
            .file_scopes
            .iter()
            .all(|scope| access(*scope).is_some_and(|access| access.read))
        && folders.command_scopes.iter().all(|scope| {
            access(*scope)
                .is_some_and(|access| access.execute && (!require_command_read || access.read))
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
