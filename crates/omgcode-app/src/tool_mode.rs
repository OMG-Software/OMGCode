//! Whether a chat turn offers the model the workspace tools.
//!
//! The session journal only selects which registered workspace to consult.
//! Authority comes from the live settings preference, rechecked by the core
//! runtime before every tool call. Nothing here grants authority.

use std::path::Path;

use omgcode_core::control::ControlStore;
use omgcode_core::policy::WorkspaceId;
use omgcode_core::session::SessionJournal;
use omgcode_core::turn::{
    SavedFolders, folder_schema_bytes, replay_authorized, saved_result_folders,
};
use uuid::Uuid;

use crate::error::{AppError, ErrorKind};

/// Whether this build can serve the model read/list tools.
///
/// The capability report and tool selection share this value, so chat never
/// offers tools the platform cannot run.
pub const MODEL_TOOLS_SUPPORTED: bool = cfg!(any(target_os = "linux", target_os = "windows"));

/// Conservative byte allowance for the advertised tool definitions.
///
/// The largest set (read, list, edit, multi-edit, create, create directory,
/// rename, delete, command, web fetch, Git read, Git write, and memory
/// proposal), with the command tool listing 32 profiles of 64-character
/// names (ADR-0100), serializes to 13,623 bytes in the adapter's wire shape
/// (ADR-0114 added the read tool's `offset`; ADR-0133 added the 826-byte Git
/// read tool; ADR-0134 added the 1,054-byte Git write tool; ADR-0167 added
/// the 874-byte memory proposal tool); a unit test keeps this allowance
/// above it. The names of a workspace's granted
/// folders (ADR-0118) are counted on top of it, exactly, by
/// [`ToolMode::schema_bytes`]; a workspace with none pays nothing.
pub(crate) const TOOL_SCHEMA_ESTIMATE_BYTES: usize = 14 * 1024;

/// Whether this chat turn offers the model the workspace tools.
#[derive(Debug)]
pub enum ToolMode {
    /// The selected workspace's live preference enables model tools.
    Enabled {
        /// The registered workspace taken from current settings.
        workspace_id: WorkspaceId,
        /// The bytes the workspace's granted folders add to the file tool
        /// definitions (ADR-0118); zero with none.
        folder_schema_bytes: usize,
    },
    /// Text-only chat, with the reason tools were not offered.
    Disabled {
        /// A stable reason code, such as `preference_disabled`.
        reason: &'static str,
    },
}

impl ToolMode {
    /// The bytes a request reserves for the advertised tool definitions: the
    /// allowance and the workspace's granted folders, or `None` when no tools
    /// are offered.
    pub(crate) fn schema_bytes(&self) -> Option<usize> {
        match self {
            Self::Enabled {
                folder_schema_bytes,
                ..
            } => Some(TOOL_SCHEMA_ESTIMATE_BYTES.saturating_add(*folder_schema_bytes)),
            Self::Disabled { .. } => None,
        }
    }
}

/// Whether the session belongs to a review that current settings record as
/// closed. Invalid settings fail closed with a `control` error, and the
/// settings lock is released before this returns.
pub(crate) fn review_closed(data_root: &Path, journal: &SessionJournal) -> Result<bool, AppError> {
    let Some(control) = ControlStore::open_existing_waiting(data_root)
        .map_err(|error| AppError::new(ErrorKind::Control, error.to_string()))?
    else {
        return Ok(false);
    };
    Ok(control
        .review_workspace_for(journal.snapshot().workspace_id)
        .is_some_and(|review| !review.is_active()))
}

/// Refuse the turn with `review_closed` when the session's review is closed.
/// A turn checks again just before its first request, since a review can
/// close after [`select`] released the settings lock; closing then cancels
/// and joins the turn, and a cancelled turn sends no further request.
pub(crate) fn refuse_closed_review(
    data_root: &Path,
    journal: &SessionJournal,
) -> Result<(), AppError> {
    if review_closed(data_root, journal)? {
        return Err(AppError::review_closed());
    }
    Ok(())
}

/// Decide the tool mode from current settings without holding the settings lock.
///
/// An unsupported platform, an absent store, an unregistered workspace, or a
/// disabled preference gives text-only chat. Invalid settings fail closed with
/// a `control` error. A version 1 journal cannot record tool events, so it
/// stays text-only. The settings lock is released before this returns.
pub fn select(data_root: &Path, journal: &SessionJournal) -> Result<ToolMode, AppError> {
    if !MODEL_TOOLS_SUPPORTED {
        // A closed review runs no turn on any platform, text-only included.
        let reason = if review_closed(data_root, journal)? {
            "review_closed"
        } else {
            "platform_unsupported"
        };
        return Ok(ToolMode::Disabled { reason });
    }
    let Some(control) = ControlStore::open_existing_waiting(data_root)
        .map_err(|error| AppError::new(ErrorKind::Control, error.to_string()))?
    else {
        return Ok(ToolMode::Disabled {
            reason: "settings_absent",
        });
    };
    // A review session names its review workspace, whose preferences are
    // fixed and which has no granted folder. A closed review offers no tool.
    if let Some(review) = control.review_workspace_for(journal.snapshot().workspace_id) {
        let (workspace_id, open) = (review.id(), review.is_active());
        drop(control);
        if !open {
            return Ok(ToolMode::Disabled {
                reason: "review_closed",
            });
        }
        if journal.schema_version() < 2 {
            return Ok(ToolMode::Disabled {
                reason: "session_schema_v1",
            });
        }
        return Ok(ToolMode::Enabled {
            workspace_id,
            folder_schema_bytes: 0,
        });
    }
    // The journal's UUID only selects a registration; the ID used afterwards
    // and its preference come from current settings.
    let (workspace_id, enabled, folder_schema_bytes) =
        match control.registered_workspace(journal.snapshot().workspace_id) {
            None => {
                return Ok(ToolMode::Disabled {
                    reason: "workspace_unregistered",
                });
            }
            Some(workspace) => {
                let folders: Vec<_> = control
                    .granted_folders(workspace.id())
                    .map(|folder| (folder.name().to_owned(), folder.access()))
                    .collect();
                (
                    workspace.id(),
                    workspace.permissions().model_tools,
                    folder_schema_bytes(&folders),
                )
            }
        };
    // Release the settings lock before any model request.
    drop(control);
    if !enabled {
        return Ok(ToolMode::Disabled {
            reason: "preference_disabled",
        });
    }
    if journal.schema_version() < 2 {
        return Ok(ToolMode::Disabled {
            reason: "session_schema_v1",
        });
    }
    Ok(ToolMode::Enabled {
        workspace_id,
        folder_schema_bytes,
    })
}

/// Whether live settings authorize replaying saved tool results for a session:
/// the same `model_tools` and `read` rule the turn runtime applies, and every
/// granted folder that a saved result names must still be readable
/// (ADR-0118).
///
/// The session's recorded workspace, schema version, and saved messages are
/// read from the journal the caller holds, so compaction can recheck while it
/// holds it. Each call reads current settings. Every condition that gives
/// text-only chat gives `false`; invalid settings return a `control` error.
pub fn tool_replay_allowed(data_root: &Path, journal: &SessionJournal) -> Result<bool, AppError> {
    tool_replay_allowed_for(
        data_root,
        journal.snapshot().workspace_id,
        journal.schema_version(),
        &saved_result_folders(&journal.snapshot().messages),
    )
}

/// As [`tool_replay_allowed`], for a caller that cannot keep the journal
/// borrowed: the workspace, schema version, and the folders the saved results
/// name ([`saved_result_folders`]) are taken from it beforehand.
pub fn tool_replay_allowed_for(
    data_root: &Path,
    workspace: Uuid,
    schema_version: u32,
    saved_folders: &SavedFolders,
) -> Result<bool, AppError> {
    if !MODEL_TOOLS_SUPPORTED || schema_version < 2 {
        return Ok(false);
    }
    let Some(control) = ControlStore::open_existing_waiting(data_root)
        .map_err(|error| AppError::new(ErrorKind::Control, error.to_string()))?
    else {
        return Ok(false);
    };
    // The same rule for a review as for a registered workspace: its open
    // record's fixed preferences decide, and a closed review replays nothing.
    let Some(workspace_id) = control.session_scope_id(workspace) else {
        return Ok(false);
    };
    Ok(replay_authorized(&control, workspace_id, saved_folders))
}

#[cfg(test)]
mod tests {
    use omgcode_core::control::{
        FolderAccess, MAX_FOLDER_NAME_BYTES, MAX_GRANTED_FOLDERS, MAX_PROFILE_NAME_CHARS,
        MAX_PROFILES,
    };
    use omgcode_core::turn::{
        advertise_folders, command_tool_definition, create_directory_tool_definition,
        create_tool_definition, delete_tool_definition, edit_tool_definition, folder_schema_bytes,
        git_read_tool_definition, git_write_tool_definition, multi_edit_tool_definition,
        rename_tool_definition, tool_definitions, web_fetch_tool_definition,
    };
    use serde_json::{Value, json};

    use super::TOOL_SCHEMA_ESTIMATE_BYTES;

    /// The folder bytes core reports are what advertising the most folders of
    /// the longest name adds to the wire shape, so the estimate plus them
    /// covers the largest request settings can produce (ADR-0118).
    #[test]
    fn the_folder_bytes_cover_the_most_folders_of_the_longest_name() {
        let folders: Vec<(String, FolderAccess)> = (0..MAX_GRANTED_FOLDERS)
            .map(|index| {
                (
                    format!("{index:x<MAX_FOLDER_NAME_BYTES$}"),
                    FolderAccess::new(true, true, true),
                )
            })
            .collect();
        let mut definitions = tool_definitions();
        definitions.push(edit_tool_definition());
        definitions.push(multi_edit_tool_definition());
        definitions.push(create_tool_definition());
        definitions.push(rename_tool_definition());
        definitions.push(delete_tool_definition());
        definitions.push(create_directory_tool_definition());
        let wire_size = |definitions: &[omgcode_core::turn::ToolDefinition]| {
            let wire: Vec<Value> = definitions
                .iter()
                .map(|definition| json!({"type": "function", "function": definition}))
                .collect();
            serde_json::to_vec(&wire).expect("serialize").len()
        };
        let without = wire_size(&definitions);
        for definition in &mut definitions {
            advertise_folders(definition, &folders);
        }
        let with = wire_size(&definitions);

        let reported = folder_schema_bytes(&folders);

        assert_eq!(reported, with - without, "the report is the real growth");
        assert!(reported > 0);
        assert_eq!(folder_schema_bytes(&[]), 0, "no folder adds nothing");
    }

    /// The estimate must cover the largest advertised tool set in the exact
    /// OpenAI-compatible wire shape the adapter sends, with the command tool
    /// listing as many profiles of the longest name as settings can hold.
    #[test]
    fn the_schema_estimate_covers_every_advertised_tool_definition() {
        let profiles: Vec<String> = (0..MAX_PROFILES)
            .map(|index| format!("{index:0>MAX_PROFILE_NAME_CHARS$}"))
            .collect();
        let mut definitions = tool_definitions();
        definitions.push(edit_tool_definition());
        definitions.push(multi_edit_tool_definition());
        definitions.push(create_tool_definition());
        definitions.push(rename_tool_definition());
        definitions.push(delete_tool_definition());
        definitions.push(create_directory_tool_definition());
        definitions.push(command_tool_definition(&profiles));
        definitions.push(web_fetch_tool_definition());
        definitions.push(git_read_tool_definition());
        definitions.push(git_write_tool_definition());
        definitions.push(omgcode_core::turn::memory_propose_tool_definition());
        assert_eq!(
            definitions.len(),
            13,
            "the thirteen tools offered today, which is the cap"
        );
        let wire: Vec<Value> = definitions
            .iter()
            .map(|definition| json!({"type": "function", "function": definition}))
            .collect();
        let bytes = serde_json::to_vec(&wire).expect("serialize tool definitions");
        println!("advertised tool definitions: {} bytes", bytes.len());
        assert!(
            bytes.len() <= TOOL_SCHEMA_ESTIMATE_BYTES,
            "{} bytes exceed the {TOOL_SCHEMA_ESTIMATE_BYTES}-byte estimate",
            bytes.len()
        );
    }

    /// A review session offers its own ten tools, which the same estimate
    /// must cover (ADR-0144).
    #[test]
    fn the_schema_estimate_covers_a_review_sessions_tools() {
        let mut definitions = tool_definitions();
        definitions.push(edit_tool_definition());
        definitions.push(multi_edit_tool_definition());
        definitions.push(create_tool_definition());
        definitions.push(rename_tool_definition());
        definitions.push(delete_tool_definition());
        definitions.push(create_directory_tool_definition());
        definitions.push(omgcode_core::turn::review_fetch_tool_definition());
        definitions.push(omgcode_core::turn::review_draft_tool_definition());
        assert_eq!(definitions.len(), 10);
        let wire: Vec<Value> = definitions
            .iter()
            .map(|definition| json!({"type": "function", "function": definition}))
            .collect();
        let bytes = serde_json::to_vec(&wire).expect("serialize tool definitions");
        assert!(
            bytes.len() <= TOOL_SCHEMA_ESTIMATE_BYTES,
            "{} bytes exceed the {TOOL_SCHEMA_ESTIMATE_BYTES}-byte estimate",
            bytes.len()
        );
    }
}
