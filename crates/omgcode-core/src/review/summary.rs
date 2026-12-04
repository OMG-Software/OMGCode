//! The descriptive text of an open review, for the operator's own header.
//!
//! The title, author, and state are the host's own words, kept in `review.json`
//! and nowhere in the review's session journal. The operator's view reads them
//! once the control store is released, through the same checks a model tool
//! call makes: the review's folders are opened by their recorded identities
//! and creation times, and the file must be the manifest whose digest the
//! `review.started` event recorded. Nothing here grants access, and the caller
//! shows every string as inert text.

use super::folder::ReviewFolder;
use super::tools::{ToolRefusal, load_manifest};
use crate::control::{ControlError, ControlStore, FileScope};
use crate::policy::WorkspaceId;

/// The recorded folders of one open review, taken by [`summary_scope`] while
/// the control store is open, for [`read_summary`] after it is released.
pub struct SummaryScope {
    scope: FileScope,
}

/// What `review.json` says about the pull request, bounded by the manifest's
/// own limits and not yet escaped for display.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReviewSummary {
    /// The pull request's title.
    pub title: String,
    /// The author's name.
    pub author: String,
    /// The pull request's state.
    pub state: String,
}

/// Take the recorded folders of an open review.
///
/// # Errors
///
/// [`ControlError::UnknownWorkspace`] for an identifier that is no review,
/// [`ControlError::ReviewClosed`] for a closed one (its folder is going or
/// gone), or the control store's own refusal.
pub fn summary_scope(
    control: &ControlStore,
    review_id: WorkspaceId,
) -> Result<SummaryScope, ControlError> {
    match control.review_workspace(review_id) {
        Some(review) if review.is_active() => {}
        Some(_) => return Err(ControlError::ReviewClosed),
        None => return Err(ControlError::UnknownWorkspace),
    }
    Ok(SummaryScope {
        scope: control.file_scope(review_id)?,
    })
}

/// Read the title, author, and state of the review whose scope
/// [`summary_scope`] took, if `review.json` is still the manifest with
/// `expected_sha256`.
///
/// # Errors
///
/// A [`ToolRefusal`] with a fixed text when the folder is not where its record
/// says, or the manifest is missing, changed, or invalid.
pub fn read_summary(
    scope: &SummaryScope,
    expected_sha256: &str,
) -> Result<ReviewSummary, ToolRefusal> {
    let opened = crate::git_head::open_scope(&scope.scope).map_err(|_| ToolRefusal {
        code: "review_unavailable",
        text: "the review folder is not where its record says",
    })?;
    let folder = ReviewFolder::from_workspace(opened.workspace);
    let manifest = load_manifest(&folder, expected_sha256)?;
    Ok(ReviewSummary {
        title: manifest.title,
        author: manifest.author,
        state: manifest.state,
    })
}
