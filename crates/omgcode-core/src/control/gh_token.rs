//! Workspace `gh` profiles bound to a GitHub review host's token (ADR-0147).
//!
//! A binding names one workspace, one toolchain profile assigned to it, and
//! one `github` review host. A model command run of that profile whose
//! program is the profile's `gh` then gets the host's token as `GH_TOKEN`,
//! with network access (see [`crate::run`]). The binding is configuration,
//! never authority: the run still needs the command preferences and
//! `task_network`, and the host's token is read only by the runner.
//!
//! Two events exist. `gh_token_bound` records or replaces the binding of one
//! workspace and profile; `gh_token_unbound` ends it. A binding also ends,
//! without an event of its own, when its workspace is unregistered, its
//! profile is removed or unassigned from the workspace, or its host is
//! removed: [`prune`] runs after every replayed event, so replay and the live
//! state agree.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{Action, ControlError, ControlSnapshot, ControlStore, deserialize_workspace_id};
use crate::policy::WorkspaceId;
use crate::review_host::ReviewHostKind;

use super::ReviewHostStatus;

/// One workspace profile bound to a review host's token. Configuration only.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct GhTokenBinding {
    #[serde(deserialize_with = "deserialize_workspace_id")]
    workspace_id: WorkspaceId,
    profile_id: Uuid,
    host_id: Uuid,
}

impl GhTokenBinding {
    /// The workspace whose runs get the token.
    pub const fn workspace_id(&self) -> WorkspaceId {
        self.workspace_id
    }

    /// The toolchain profile whose `gh` gets the token.
    pub const fn profile_id(&self) -> Uuid {
        self.profile_id
    }

    /// The review host whose token is passed.
    pub const fn host_id(&self) -> Uuid {
        self.host_id
    }
}

/// A `gh_token_unbound` event is about 330 bytes. Each binding keeps one such
/// event free, so a full journal can always end it
/// (`the_largest_unbind_event_fits_its_reserve` checks the bound).
pub(super) const UNBIND_RESERVE_BYTES: usize = 512;

/// The events and bytes the recorded bindings keep free so each can end.
pub(super) fn unbind_reserve(snapshot: &ControlSnapshot) -> (usize, usize) {
    let events = snapshot.gh_token_bindings.len();
    (events, events.saturating_mul(UNBIND_RESERVE_BYTES))
}

/// Why a binding was refused. The texts name no path, host address, or token.
const NOT_GITHUB: &str = "only a review host of kind github (github.com) can give gh a token; \
     GitHub Enterprise is refused because gh sends GH_ENTERPRISE_TOKEN to any host a command names";
const NOT_ASSIGNED: &str = "the toolchain profile is not assigned to this workspace";
const NOT_BOUND: &str = "this workspace profile has no GitHub token binding";

impl ControlSnapshot {
    /// Every recorded binding, in the order it was made.
    pub fn gh_token_bindings(&self) -> &[GhTokenBinding] {
        &self.gh_token_bindings
    }
}

impl ControlStore {
    /// Every recorded binding, in the order it was made.
    pub fn gh_token_bindings(&self) -> &[GhTokenBinding] {
        &self.snapshot.gh_token_bindings
    }

    /// The review host whose token runs of `profile_id` in `workspace_id`
    /// get, if the profile is bound.
    pub fn gh_token_host(
        &self,
        workspace_id: WorkspaceId,
        profile_id: Uuid,
    ) -> Option<&ReviewHostStatus> {
        let binding = self.snapshot.gh_token_bindings.iter().find(|binding| {
            binding.workspace_id == workspace_id && binding.profile_id == profile_id
        })?;
        self.snapshot
            .review_hosts
            .iter()
            .find(|host| host.id() == binding.host_id)
    }

    /// Bind the profile `profile` of `workspace_id` to the review host
    /// `host`, replacing any binding the profile has in that workspace. This
    /// advances the settings revision, so pending approvals of the
    /// workspace's commands go stale.
    ///
    /// # Errors
    ///
    /// Refuses a stale revision, an unknown workspace, profile, or host, a
    /// profile not assigned to the workspace, and a host whose kind is not
    /// `github`.
    pub fn bind_gh_token(
        &mut self,
        workspace_id: WorkspaceId,
        profile: &str,
        host: &str,
        expected_revision: u64,
    ) -> Result<GhTokenBinding, ControlError> {
        self.check_revision(expected_revision)?;
        if self.workspace(workspace_id).is_none() {
            return Err(ControlError::UnknownWorkspace);
        }
        let profile_id = self
            .profile(profile)
            .ok_or(ControlError::UnknownProfile)?
            .profile()
            .id();
        let host = self
            .review_host(host)
            .ok_or(ControlError::UnknownReviewHost)?;
        let binding = GhTokenBinding {
            workspace_id,
            profile_id,
            host_id: host.id(),
        };
        check(&self.snapshot, &binding)?;
        self.append(
            Action::GhTokenBound {
                binding: binding.clone(),
            },
            self.next_revision()?,
        )?;
        Ok(binding)
    }

    /// End the binding of the profile `profile` in `workspace_id`. This
    /// advances the settings revision and withdraws the runs that use it.
    ///
    /// # Errors
    ///
    /// Refuses a stale revision, an unknown workspace or profile, and a
    /// profile with no binding in the workspace.
    pub fn unbind_gh_token(
        &mut self,
        workspace_id: WorkspaceId,
        profile: &str,
        expected_revision: u64,
    ) -> Result<(), ControlError> {
        self.check_revision(expected_revision)?;
        if self.workspace(workspace_id).is_none() {
            return Err(ControlError::UnknownWorkspace);
        }
        let profile_id = self
            .profile(profile)
            .ok_or(ControlError::UnknownProfile)?
            .profile()
            .id();
        self.append(
            Action::GhTokenUnbound {
                workspace_id,
                profile_id,
            },
            self.next_revision()?,
        )
    }
}

/// Whether `binding` may be recorded against `state`.
fn check(state: &ControlSnapshot, binding: &GhTokenBinding) -> Result<(), ControlError> {
    let workspace = state
        .workspaces
        .iter()
        .find(|workspace| workspace.id == binding.workspace_id)
        .ok_or(ControlError::UnknownWorkspace)?;
    if !state
        .profiles
        .iter()
        .any(|status| status.profile().id() == binding.profile_id)
    {
        return Err(ControlError::UnknownProfile);
    }
    if !workspace.profiles.contains(&binding.profile_id) {
        return Err(ControlError::ProfileRefused(NOT_ASSIGNED));
    }
    let host = state
        .review_hosts
        .iter()
        .find(|host| host.id() == binding.host_id)
        .ok_or(ControlError::UnknownReviewHost)?;
    if host.kind() != ReviewHostKind::GitHub {
        return Err(ControlError::ReviewHostRefused(NOT_GITHUB));
    }
    Ok(())
}

/// Validate and apply one binding action during replay or append preflight.
pub(super) fn apply(state: &mut ControlSnapshot, action: &Action) -> Result<(), ControlError> {
    match action {
        Action::GhTokenBound { binding } => {
            check(state, binding)?;
            state.gh_token_bindings.retain(|existing| {
                existing.workspace_id != binding.workspace_id
                    || existing.profile_id != binding.profile_id
            });
            state.gh_token_bindings.push(binding.clone());
        }
        Action::GhTokenUnbound {
            workspace_id,
            profile_id,
        } => {
            let index = state
                .gh_token_bindings
                .iter()
                .position(|binding| {
                    binding.workspace_id == *workspace_id && binding.profile_id == *profile_id
                })
                .ok_or(ControlError::ProfileRefused(NOT_BOUND))?;
            state.gh_token_bindings.remove(index);
        }
        _ => return Err(ControlError::Invalid("not a gh token action")),
    }
    Ok(())
}

/// Drop every binding whose workspace, profile assignment, or host no longer
/// exists. Runs after every applied event, so the events that end those
/// records end their bindings too.
pub(super) fn prune(state: &mut ControlSnapshot) {
    if state.gh_token_bindings.is_empty() {
        return;
    }
    let workspaces = &state.workspaces;
    let hosts = &state.review_hosts;
    state.gh_token_bindings.retain(|binding| {
        workspaces.iter().any(|workspace| {
            workspace.id == binding.workspace_id && workspace.profiles.contains(&binding.profile_id)
        }) && hosts.iter().any(|host| host.id() == binding.host_id)
    });
}

#[cfg(test)]
mod tests;
