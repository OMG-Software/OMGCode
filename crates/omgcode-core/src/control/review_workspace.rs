//! Review workspaces: the application-owned scope of one pull request review
//! ([`docs/reviews.md`](../../../../docs/reviews.md), ADR-0144).
//!
//! A review folder cannot be an ordinary registration: a registration lies
//! beneath the development root, which must not overlap application storage,
//! and gets a container grant on Windows. A review workspace is its own kind
//! of record. Only core creates one, when a review's fetch has finished, and
//! one record ends it. Like a granted folder (ADR-0118) it is a file-layer
//! scope identifier that is not a registration, so every settings command that
//! looks a workspace up by identifier finds nothing and refuses it.
//!
//! The fixed rules live here, not in saved settings:
//!
//! - the preferences are [`PermissionSet::review_workspace`];
//! - the folder is `<data root>/reviews-v1/<review id>`, and every use checks
//!   that path and the folder's recorded identity again;
//! - the model's write tools reach only `scratch/`, enforced as a path rule at
//!   the file layer ([`ControlStore::check_review_write_path`]);
//! - it has no container, no grants, and no profiles.
//!
//! A record authorizes nothing by itself. Closing writes one record that stops
//! every later binding, tool dispatch, and turn start under the same lock that
//! admits them; deleting the folder happens only afterwards.

use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{
    Action, ControlError, ControlSnapshot, ControlStore, FileScope, deserialize_workspace_id,
    valid_uuid,
};
use crate::policy::{PermissionSet, WorkspaceId};
use crate::workspace::DirectoryRecord;

/// The folder under the data root that holds every review folder.
pub const REVIEWS_DIRECTORY: &str = "reviews-v1";
/// The folder inside a review that is the model's only writable place.
pub const SCRATCH_DIRECTORY: &str = "scratch";
/// The most reviews that may be open at once.
pub const MAX_ACTIVE_REVIEWS: usize = 32;
/// The most review records, open and closed, a journal replays.
const MAX_REVIEW_RECORDS: usize = 1024;
/// A `review_workspace_closed` event holds a UUID, a reason, and the envelope
/// (`review_workspace_reserve_tests` checks the bound).
pub(super) const REVIEW_CLOSE_RESERVE_BYTES: usize = 512;

/// Why a review closed. Recorded in the control journal and, as text, in the
/// session journal's `review.closed` event.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewCloseReason {
    /// The operator chose **Remove review…**.
    Removed,
    /// The host the review is bound to was removed.
    HostRemoved,
    /// The bound host record no longer matches the review's binding.
    HostChanged,
}

impl ReviewCloseReason {
    /// The stable spelling the session journal and the wire use.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Removed => "removed",
            Self::HostRemoved => "host_removed",
            Self::HostChanged => "host_changed",
        }
    }
}

/// One review workspace record. Configuration, never a capability.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewWorkspace {
    #[serde(deserialize_with = "deserialize_workspace_id")]
    id: WorkspaceId,
    directory: DirectoryRecord,
    host_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    closed: Option<ReviewCloseReason>,
}

impl ReviewWorkspace {
    /// The review's identifier, which is also its workspace identifier.
    pub const fn id(&self) -> WorkspaceId {
        self.id
    }

    /// The identifier of the review host record the review is bound to.
    pub const fn host_id(&self) -> Uuid {
        self.host_id
    }

    /// Whether the review has not been closed.
    pub const fn is_active(&self) -> bool {
        self.closed.is_none()
    }

    /// Why the review closed, if it did.
    pub const fn closed(&self) -> Option<ReviewCloseReason> {
        self.closed
    }

    pub(crate) const fn directory(&self) -> &DirectoryRecord {
        &self.directory
    }
}

/// Where a closed review's folder stands.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ReviewFolderState {
    /// There is no folder: nothing is left to delete.
    Gone,
    /// The folder is the one the record names, at its place, and may be
    /// deleted.
    Present(PathBuf),
    /// Something else is at the review's place. It is never deleted.
    Changed,
}

impl PermissionSet {
    /// The fixed preferences of a review workspace (`docs/reviews.md`).
    ///
    /// Model tools are on, `read` and `write` are `allow` with every file-write
    /// tool unrestricted here (the file layer limits writes to `scratch/` by
    /// path), and execution, Git, web fetch, host services, and task
    /// networking are denied.
    pub fn review_workspace() -> Self {
        use crate::policy::{Access, WriteToolAccess};
        Self {
            read: Access::Allow,
            write: Access::Allow,
            execute: Access::Deny,
            task_network: Access::Deny,
            model_tools: true,
            host_services: Access::Deny,
            web_fetch: Access::Deny,
            git: Access::Deny,
            write_tools: WriteToolAccess::default(),
        }
    }
}

impl ControlSnapshot {
    /// The recorded review workspaces, open and closed, in creation order.
    pub fn review_workspaces(&self) -> &[ReviewWorkspace] {
        &self.review_workspaces
    }

    fn active_review_count(&self) -> usize {
        self.review_workspaces
            .iter()
            .filter(|review| review.is_active())
            .count()
    }
}

impl ControlStore {
    /// The recorded review workspaces, open and closed.
    pub fn review_workspaces(&self) -> &[ReviewWorkspace] {
        &self.snapshot.review_workspaces
    }

    /// The review workspace with this identifier, open or closed.
    pub fn review_workspace(&self, id: WorkspaceId) -> Option<&ReviewWorkspace> {
        self.snapshot
            .review_workspaces
            .iter()
            .find(|review| review.id == id)
    }

    /// The review workspace a recorded session UUID names, open or closed. The
    /// recorded UUID only selects an existing record, as for a registration.
    pub fn review_workspace_for(&self, recorded: Uuid) -> Option<&ReviewWorkspace> {
        self.snapshot
            .review_workspaces
            .iter()
            .find(|review| *review.id.as_uuid() == recorded)
    }

    /// The open reviews bound to the review host with this identifier. The
    /// host's removal record names exactly these, and a confirmation counts
    /// them.
    pub fn reviews_bound_to_review_host(&self, host_id: Uuid) -> Vec<Uuid> {
        self.snapshot
            .review_workspaces
            .iter()
            .filter(|review| review.is_active() && review.host_id == host_id)
            .map(|review| *review.id.as_uuid())
            .collect()
    }

    /// The folder that holds every review folder, which may not exist yet.
    ///
    /// # Errors
    ///
    /// The data directory is not current.
    pub fn review_folder_root(&self) -> Result<PathBuf, ControlError> {
        self.ensure_healthy()?;
        if !self.data_directory.is_current()? {
            return Err(ControlError::DirectoryChanged);
        }
        Ok(self.data_directory.live_path()?.join(REVIEWS_DIRECTORY))
    }

    /// Whether another review may start for this host: the host is recorded,
    /// fewer than [`MAX_ACTIVE_REVIEWS`] reviews are open, and the journal has
    /// room to record the review's creation and, later, its closing.
    ///
    /// # Errors
    ///
    /// [`ControlError::UnknownReviewHost`] or [`ControlError::ReviewRefused`].
    pub fn check_review_may_start(&self, host_id: Uuid) -> Result<(), ControlError> {
        self.ensure_healthy()?;
        if !self
            .snapshot
            .review_hosts
            .iter()
            .any(|status| status.id() == host_id)
        {
            return Err(ControlError::UnknownReviewHost);
        }
        if self.snapshot.active_review_count() >= MAX_ACTIVE_REVIEWS {
            return Err(ControlError::ReviewRefused(
                "too many reviews are open; remove one first",
            ));
        }
        // A closed review keeps its record, so the record cap ends reviews for
        // good once it is reached; say so before a fetch, not after it.
        if self.snapshot.review_workspaces.len() >= MAX_REVIEW_RECORDS {
            return Err(ControlError::LimitReached);
        }
        // Creation, one close record, and the store binding the first scratch
        // edit records, beside the reserves `append` keeps.
        if self
            .entries
            .len()
            .saturating_add(4)
            .saturating_add(self.snapshot.active_review_count())
            .saturating_add(self.snapshot.review_hosts.len())
            .saturating_add(self.snapshot.skills.len())
            > super::MAX_EVENTS
        {
            return Err(ControlError::LimitReached);
        }
        Ok(())
    }

    /// Record the review workspace for a folder whose fetch finished.
    ///
    /// `id` names a direct child of the review folder root. The record does
    /// not change the settings revision, so a review that starts or closes
    /// never invalidates another window's pending change.
    ///
    /// # Errors
    ///
    /// The host is unknown or removed, the folder is not where core puts a
    /// review, or a limit was reached.
    pub fn create_review_workspace(
        &mut self,
        id: WorkspaceId,
        host_id: Uuid,
    ) -> Result<ReviewWorkspace, ControlError> {
        self.check_review_may_start(host_id)?;
        let expected = self.review_folder_root()?.join(id.as_uuid().to_string());
        let directory = DirectoryRecord::capture(&expected)?;
        // The record holds the canonical path, so a folder reached through a
        // link, or not a direct child of the root, differs here.
        if directory.live_path()? != expected {
            return Err(ControlError::DirectoryChanged);
        }
        let review = ReviewWorkspace {
            id,
            directory,
            host_id,
            closed: None,
        };
        self.append(
            Action::ReviewWorkspaceCreated {
                review: review.clone(),
            },
            self.revision(),
        )?;
        Ok(review)
    }

    /// Record that a review closed, with the reason, and drop its checkpoint
    /// folder record. From this record on, no binding, turn start, or tool
    /// dispatch for the review is admitted.
    ///
    /// # Errors
    ///
    /// [`ControlError::UnknownWorkspace`] for an unknown review and
    /// [`ControlError::ReviewClosed`] for one already closed.
    pub fn close_review_workspace(
        &mut self,
        id: WorkspaceId,
        reason: ReviewCloseReason,
    ) -> Result<(), ControlError> {
        self.ensure_healthy()?;
        let review = self
            .review_workspace(id)
            .ok_or(ControlError::UnknownWorkspace)?;
        if !review.is_active() {
            return Err(ControlError::ReviewClosed);
        }
        if reason == ReviewCloseReason::HostRemoved {
            // Only the host's removal record closes a review for that reason.
            return Err(ControlError::Invalid(
                "a review closes for a removed host only in the host's removal record",
            ));
        }
        self.append(
            Action::ReviewWorkspaceClosed {
                review_id: id,
                reason,
            },
            self.revision(),
        )
    }

    /// Require the review to be open, under the lock the caller holds.
    ///
    /// # Errors
    ///
    /// [`ControlError::ReviewClosed`] for a closed review and
    /// [`ControlError::UnknownWorkspace`] for an identifier that is no review.
    pub fn require_active_review(&self, id: WorkspaceId) -> Result<&ReviewWorkspace, ControlError> {
        self.ensure_healthy()?;
        let review = self
            .review_workspace(id)
            .ok_or(ControlError::UnknownWorkspace)?;
        if review.is_active() {
            Ok(review)
        } else {
            Err(ControlError::ReviewClosed)
        }
    }

    /// The review's own folder path, derived from the data root and the
    /// identifier, never from text a host or a model supplied.
    ///
    /// # Errors
    ///
    /// The data directory is not current.
    pub fn review_folder_path(&self, id: WorkspaceId) -> Result<PathBuf, ControlError> {
        Ok(self.review_folder_root()?.join(id.as_uuid().to_string()))
    }

    /// The preferences that decide a session's model tool calls: a registered
    /// workspace's saved ones, or an open review workspace's fixed ones.
    /// `None` for an unknown id and for a closed review, so nothing is
    /// admitted for either.
    pub fn session_tool_permissions(&self, id: WorkspaceId) -> Option<PermissionSet> {
        match self.review_workspace(id) {
            Some(review) => review.is_active().then(PermissionSet::review_workspace),
            None => self.workspace(id).map(|workspace| workspace.permissions()),
        }
    }

    /// The workspace identifier a session's recorded workspace UUID selects
    /// for tools and skills: an open review's, or a registered workspace's.
    /// `None` for a closed review, so nothing is offered or admitted for it,
    /// and for an unknown UUID. The recorded UUID only selects a record.
    pub fn session_scope_id(&self, recorded: Uuid) -> Option<WorkspaceId> {
        match self.review_workspace_for(recorded) {
            Some(review) => review.is_active().then_some(review.id),
            None => self
                .registered_workspace(recorded)
                .map(super::WorkspaceRegistration::id),
        }
    }

    /// Where a closed review's folder stands, for the removal that follows
    /// the closing record. Nothing is changed.
    ///
    /// # Errors
    ///
    /// [`ControlError::UnknownWorkspace`] for an unknown review and
    /// [`ControlError::ReviewRefused`] for one that is still open.
    pub fn closed_review_folder(&self, id: WorkspaceId) -> Result<ReviewFolderState, ControlError> {
        self.ensure_healthy()?;
        let review = self
            .review_workspace(id)
            .ok_or(ControlError::UnknownWorkspace)?;
        if review.is_active() {
            return Err(ControlError::ReviewRefused(
                "the review is still open, so its folder is not removed",
            ));
        }
        let expected = self.review_folder_path(id)?;
        match DirectoryRecord::capture(&expected) {
            Ok(current) if current == review.directory => Ok(ReviewFolderState::Present(expected)),
            Ok(_) => Ok(ReviewFolderState::Changed),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Ok(ReviewFolderState::Gone)
            }
            Err(error) => Err(error.into()),
        }
    }

    /// The preferences of an open review workspace, owned by itself.
    pub(super) fn review_scope_permissions(
        &self,
        scope: WorkspaceId,
    ) -> Option<(WorkspaceId, PermissionSet)> {
        let review = self.review_workspace(scope)?;
        review
            .is_active()
            .then(|| (review.id, PermissionSet::review_workspace()))
    }

    /// Recheck that an open review's folder is where its record says: the
    /// direct child `<data root>/reviews-v1/<id>` with its recorded identity,
    /// reached without a link in between.
    pub(super) fn check_review_directory(
        &self,
        review: &ReviewWorkspace,
    ) -> Result<(), ControlError> {
        self.ensure_healthy()?;
        if !review.is_active() {
            return Err(ControlError::ReviewClosed);
        }
        let expected = self
            .review_folder_root()?
            .join(review.id.as_uuid().to_string());
        let current = match DirectoryRecord::capture(&expected) {
            Ok(current) => current,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(ControlError::DirectoryChanged);
            }
            Err(error) => return Err(error.into()),
        };
        if current != review.directory {
            return Err(ControlError::DirectoryChanged);
        }
        Ok(())
    }

    /// The directory records the file layer opens for a review: the review
    /// folder's own record, and the review folder root captured now as the
    /// anchor the broker walks from.
    pub(super) fn review_file_scope(
        &self,
        review: &ReviewWorkspace,
    ) -> Result<FileScope, ControlError> {
        self.check_review_directory(review)?;
        Ok(FileScope {
            root: DirectoryRecord::capture(&self.review_folder_root()?)?,
            workspace: review.directory.clone(),
        })
    }

    /// Refuse a model write that is not inside `scratch/` of a review.
    ///
    /// Any scope that is not a review passes. The path must name something
    /// inside `scratch/`, and every component must be a plain name; the
    /// broker's own checks still follow. The comparison is exact on every
    /// platform, so `Scratch` is refused where it would be a different folder.
    ///
    /// # Errors
    ///
    /// [`ControlError::ReviewRefused`].
    pub(crate) fn check_review_write_path(
        &self,
        scope: WorkspaceId,
        path: &Path,
    ) -> Result<(), ControlError> {
        if self.review_workspace(scope).is_none() {
            return Ok(());
        }
        let mut components = path.components();
        let inside = matches!(
            components.next(),
            Some(Component::Normal(name)) if name == SCRATCH_DIRECTORY
        ) && components.clone().next().is_some()
            && components.all(|component| matches!(component, Component::Normal(_)));
        if inside {
            Ok(())
        } else {
            Err(ControlError::ReviewRefused(
                "a review session can write only inside scratch",
            ))
        }
    }

    /// Refuse a directory that is the review folder root, inside it, or that
    /// contains it. Registering a workspace and granting a folder call this,
    /// beside the application-storage rule that already covers it.
    pub(super) fn check_not_review_folder(
        &self,
        directory: &DirectoryRecord,
    ) -> Result<(), ControlError> {
        refuse_review_folder_overlap(self.review_folder_root(), directory)
    }
}

/// The rule of [`ControlStore::check_not_review_folder`] given the review
/// folder root, or the reason it could not be found. A security check fails
/// closed: a root that cannot be found refuses the directory with that reason,
/// and never lets it pass.
fn refuse_review_folder_overlap(
    root: Result<PathBuf, ControlError>,
    directory: &DirectoryRecord,
) -> Result<(), ControlError> {
    let root = root?;
    let overlap = ControlError::ReviewRefused(
        "a workspace or granted folder cannot contain or lie inside a review folder",
    );
    let record = match DirectoryRecord::capture(&root) {
        Ok(record) => record,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            // The first review creates the root. Nothing can lie inside a folder
            // that is not there, but a directory that contains the folder it
            // will be created in would contain it too, so the check is made
            // against that folder, which must be there: a root whose holder
            // cannot be found either refuses with that reason.
            let holder = root.parent().ok_or(ControlError::DirectoryChanged)?;
            let holder = DirectoryRecord::capture(holder)?;
            return if directory.contains(&holder)? {
                Err(overlap)
            } else {
                Ok(())
            };
        }
        Err(error) => return Err(error.into()),
    };
    if record.contains(directory)? || directory.contains(&record)? {
        return Err(overlap);
    }
    Ok(())
}

/// The events and bytes the open reviews keep free so each can be closed.
pub(super) fn closing_reserve(snapshot: &ControlSnapshot) -> (usize, usize) {
    let events = snapshot.active_review_count();
    (events, events.saturating_mul(REVIEW_CLOSE_RESERVE_BYTES))
}

/// Close every open review bound to a removed host, in the host's removal
/// record. The record must name exactly those reviews.
pub(super) fn close_for_removed_host(
    state: &mut ControlSnapshot,
    host_id: Uuid,
    named: &[Uuid],
) -> Result<(), ControlError> {
    let mut bound: Vec<Uuid> = state
        .review_workspaces
        .iter()
        .filter(|review| review.is_active() && review.host_id == host_id)
        .map(|review| *review.id.as_uuid())
        .collect();
    let mut named = named.to_vec();
    bound.sort_unstable();
    named.sort_unstable();
    if bound != named || named.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(ControlError::Invalid(
            "a review host removal must name exactly the host's open reviews",
        ));
    }
    for review in &mut state.review_workspaces {
        if review.is_active() && review.host_id == host_id {
            review.closed = Some(ReviewCloseReason::HostRemoved);
        }
    }
    state.workspace_stores.retain(|status| {
        !bound
            .iter()
            .any(|review| review == status.workspace_id.as_uuid())
    });
    Ok(())
}

/// Validate and apply one review workspace action during replay or append
/// preflight. Replay checks shape and bounds; the filesystem cannot be replayed.
pub(super) fn apply(state: &mut ControlSnapshot, action: &Action) -> Result<(), ControlError> {
    match action {
        Action::ReviewWorkspaceCreated { review } => {
            let invalid = review.closed.is_some()
                || !valid_uuid(*review.id.as_uuid())
                || !review.directory.validate_shape()
                || state.review_workspaces.len() >= MAX_REVIEW_RECORDS
                || state.active_review_count() >= MAX_ACTIVE_REVIEWS
                || state
                    .review_workspaces
                    .iter()
                    .any(|existing| existing.id == review.id)
                || state
                    .workspaces
                    .iter()
                    .any(|workspace| workspace.id == review.id)
                || state
                    .granted_folders
                    .iter()
                    .any(|folder| folder.id() == review.id)
                || !state
                    .review_hosts
                    .iter()
                    .any(|status| status.id() == review.host_id);
            if invalid {
                return Err(ControlError::Invalid(
                    "invalid or duplicate review workspace record",
                ));
            }
            state.review_workspaces.push(review.clone());
        }
        Action::ReviewWorkspaceClosed { review_id, reason } => {
            let review = state
                .review_workspaces
                .iter_mut()
                .find(|review| review.id == *review_id && review.is_active())
                .ok_or(ControlError::Invalid(
                    "closing an unknown or already closed review",
                ))?;
            if *reason == ReviewCloseReason::HostRemoved {
                return Err(ControlError::Invalid(
                    "a review closes for a removed host only in the host's removal record",
                ));
            }
            review.closed = Some(*reason);
            let closed = *review_id;
            state
                .workspace_stores
                .retain(|status| status.workspace_id != closed);
        }
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests;
