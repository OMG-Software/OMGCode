//! The source control accounts each workspace selects (ADR-0149).
//!
//! A source control account is a review host record ([`ReviewHostStatus`]).
//! A workspace selects at most one account per endpoint; a model command in
//! that workspace whose program is a validated `git` or `gh` then gets the
//! account's credential, with network access (see [`crate::run`]). The
//! selection is configuration, never authority: the run still needs the
//! command preferences and `task_network`.
//!
//! Two events exist. `source_control_account_selected` records a selection
//! and replaces any account of the same endpoint that the workspace selected;
//! `source_control_account_deselected` ends one. A selection also ends,
//! without an event of its own, when its workspace is unregistered or its
//! account removed: [`prune`] runs after every replayed event, so replay and
//! the live state agree.
//!
//! The per-profile `gh` bindings of ADR-0147 are replaced. Their events still
//! replay so older journals open, but they change nothing.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{Action, ControlError, ControlSnapshot, ControlStore, deserialize_workspace_id};
use crate::policy::WorkspaceId;

use super::ReviewHostStatus;

/// One account a workspace selected. Configuration only.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SourceControlSelection {
    #[serde(deserialize_with = "deserialize_workspace_id")]
    workspace_id: WorkspaceId,
    host_id: Uuid,
}

impl SourceControlSelection {
    /// The workspace whose `git` and `gh` runs get the account's credential.
    pub const fn workspace_id(&self) -> WorkspaceId {
        self.workspace_id
    }

    /// The selected account's immutable identifier.
    pub const fn host_id(&self) -> Uuid {
        self.host_id
    }
}

/// The journal shape of an ADR-0147 binding. Replay reads it and ignores it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LegacyGhTokenBinding {
    #[serde(deserialize_with = "deserialize_workspace_id")]
    workspace_id: WorkspaceId,
    profile_id: Uuid,
    host_id: Uuid,
}

/// What a selection changed.
#[derive(Debug)]
#[must_use]
pub struct SourceControlSelected {
    /// The recorded selection.
    pub selection: SourceControlSelection,
    /// The account of the same endpoint that the workspace no longer selects.
    pub replaced: Option<Uuid>,
}

/// A `source_control_account_deselected` event is about 300 bytes. Each
/// selection keeps one such event free, so a full journal can always end it.
pub(super) const DESELECT_RESERVE_BYTES: usize = 512;

/// The events and bytes the recorded selections keep free so each can end.
pub(super) fn deselect_reserve(snapshot: &ControlSnapshot) -> (usize, usize) {
    let events = snapshot.source_control_selections.len();
    (events, events.saturating_mul(DESELECT_RESERVE_BYTES))
}

/// Why a selection was refused. The texts name no path, address, or token.
const NOT_SELECTED: &str = "this workspace does not select that source control account";

impl ControlSnapshot {
    /// Every recorded selection, in the order it was made.
    pub fn source_control_selections(&self) -> &[SourceControlSelection] {
        &self.source_control_selections
    }

    /// The accounts `workspace_id` selects, in the order they were selected.
    pub fn selected_accounts(&self, workspace_id: WorkspaceId) -> Vec<&ReviewHostStatus> {
        // A worktree workspace has its parent's accounts (ADR-0164).
        let owner = self.settings_owner(workspace_id);
        self.source_control_selections
            .iter()
            .filter(|selection| selection.workspace_id == owner)
            .filter_map(|selection| {
                self.review_hosts
                    .iter()
                    .find(|host| host.id() == selection.host_id)
            })
            .collect()
    }
}

impl ControlStore {
    /// Every recorded selection, in the order it was made.
    pub fn source_control_selections(&self) -> &[SourceControlSelection] {
        self.snapshot.source_control_selections()
    }

    /// The accounts `workspace_id` selects, in the order they were selected.
    pub fn selected_accounts(&self, workspace_id: WorkspaceId) -> Vec<&ReviewHostStatus> {
        self.snapshot.selected_accounts(workspace_id)
    }

    /// The account the named selection would record, and the account of the
    /// same endpoint it would replace, without recording anything. A caller
    /// uses it to word a confirmation.
    ///
    /// # Errors
    ///
    /// An unknown workspace or account.
    pub fn plan_account_selection(
        &self,
        workspace_id: WorkspaceId,
        account: &str,
    ) -> Result<(&ReviewHostStatus, Option<&ReviewHostStatus>), ControlError> {
        self.ensure_healthy()?;
        self.check_not_worktree(workspace_id)?;
        if self.workspace(workspace_id).is_none() {
            return Err(ControlError::UnknownWorkspace);
        }
        let host = self
            .review_host(account)
            .ok_or(ControlError::UnknownReviewHost)?;
        let replaced = self
            .selected_accounts(workspace_id)
            .into_iter()
            .find(|selected| selected.endpoint() == host.endpoint() && selected.id() != host.id());
        Ok((host, replaced))
    }

    /// Select the named account for `workspace_id`, replacing any account of
    /// the same endpoint that the workspace selected. Selecting an account the
    /// workspace already selects records nothing. This advances the settings
    /// revision, so pending approvals of the workspace's commands go stale.
    ///
    /// # Errors
    ///
    /// Refuses a stale revision and an unknown workspace or account.
    pub fn select_source_control_account(
        &mut self,
        workspace_id: WorkspaceId,
        account: &str,
        expected_revision: u64,
    ) -> Result<SourceControlSelected, ControlError> {
        self.check_revision(expected_revision)?;
        let (host, replaced) = self.plan_account_selection(workspace_id, account)?;
        let selection = SourceControlSelection {
            workspace_id,
            host_id: host.id(),
        };
        let replaced = replaced.map(ReviewHostStatus::id);
        if self.snapshot.source_control_selections.contains(&selection) {
            return Ok(SourceControlSelected {
                selection,
                replaced: None,
            });
        }
        self.append(
            Action::SourceControlAccountSelected {
                selection: selection.clone(),
            },
            self.next_revision()?,
        )?;
        Ok(SourceControlSelected {
            selection,
            replaced,
        })
    }

    /// End the selection of the named account in `workspace_id`. This
    /// advances the settings revision and withdraws the runs that use it.
    ///
    /// # Errors
    ///
    /// Refuses a stale revision, an unknown workspace or account, and an
    /// account the workspace does not select.
    pub fn deselect_source_control_account(
        &mut self,
        workspace_id: WorkspaceId,
        account: &str,
        expected_revision: u64,
    ) -> Result<(), ControlError> {
        self.check_revision(expected_revision)?;
        if self.workspace(workspace_id).is_none() {
            return Err(ControlError::UnknownWorkspace);
        }
        let host_id = self
            .review_host(account)
            .ok_or(ControlError::UnknownReviewHost)?
            .id();
        self.append(
            Action::SourceControlAccountDeselected {
                workspace_id,
                host_id,
            },
            self.next_revision()?,
        )
    }
}

/// Validate and apply one selection action during replay or append preflight.
pub(super) fn apply(state: &mut ControlSnapshot, action: &Action) -> Result<(), ControlError> {
    match action {
        Action::SourceControlAccountSelected { selection } => {
            if !state
                .workspaces
                .iter()
                .any(|workspace| workspace.id == selection.workspace_id)
            {
                return Err(ControlError::UnknownWorkspace);
            }
            let endpoint = state
                .review_hosts
                .iter()
                .find(|host| host.id() == selection.host_id)
                .ok_or(ControlError::UnknownReviewHost)?
                .endpoint()
                .clone();
            let hosts = &state.review_hosts;
            state.source_control_selections.retain(|existing| {
                existing.workspace_id != selection.workspace_id
                    || !hosts
                        .iter()
                        .any(|host| host.id() == existing.host_id && *host.endpoint() == endpoint)
            });
            state.source_control_selections.push(selection.clone());
        }
        Action::SourceControlAccountDeselected {
            workspace_id,
            host_id,
        } => {
            let index = state
                .source_control_selections
                .iter()
                .position(|selection| {
                    selection.workspace_id == *workspace_id && selection.host_id == *host_id
                })
                .ok_or(ControlError::ReviewHostRefused(NOT_SELECTED))?;
            state.source_control_selections.remove(index);
        }
        // ADR-0147 bindings end with ADR-0149: an older journal still opens,
        // and its bindings give no run a token.
        Action::GhTokenBound { .. } | Action::GhTokenUnbound { .. } => {}
        _ => return Err(ControlError::Invalid("not a source control action")),
    }
    Ok(())
}

/// Drop every selection whose workspace or account no longer exists. Runs
/// after every applied event, so the events that end those records end their
/// selections too.
pub(super) fn prune(state: &mut ControlSnapshot) {
    if state.source_control_selections.is_empty() {
        return;
    }
    let workspaces = &state.workspaces;
    let hosts = &state.review_hosts;
    state.source_control_selections.retain(|selection| {
        workspaces
            .iter()
            .any(|workspace| workspace.id == selection.workspace_id)
            && hosts.iter().any(|host| host.id() == selection.host_id)
    });
}

#[cfg(test)]
mod tests;
