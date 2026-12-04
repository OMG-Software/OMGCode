//! Finishing the closing of reviews (ADR-0144).
//!
//! The closing record in the control journal comes first: from it on, no turn
//! starts and no tool call dispatches for the review. Then, in this order:
//!
//! 1. every turn of the review's sessions is cancelled and joined, which also
//!    ends a fetch it started. Nothing is deleted before they have ended, and
//!    when that is not observed within [`STOP_WAIT`] the folder is left;
//! 2. the folder is deleted only if it is still the directory the review's
//!    record names, at its place. Something else at that place is never
//!    deleted;
//! 3. the review's fetch ledger is deleted with it.
//!
//! A review whose folder was not deleted stays closed, and the operator can
//! retry: **Remove review…** on its session runs these steps again.

use std::path::Path;
use std::time::Duration;

use omgcode_core::control::{ControlStore, ReviewFolderState};
use omgcode_core::policy::WorkspaceId;
use omgcode_core::review::folder::delete_folder;
use omgcode_core::review::tools::ledger_path;
use uuid::Uuid;

/// How long closing waits for the review's turns to end.
pub const STOP_WAIT: Duration = Duration::from_secs(60);

/// The code of a closed review whose folder could not be fully deleted.
pub const REMOVAL_INCOMPLETE: &str = "review_removal_incomplete";

/// Cancels and joins the running turns of reviews. The trusted CLI runs none,
/// so it stops nothing; the desktop service stops its own.
pub trait ReviewTurns {
    /// Cancel every running turn of the sessions of `reviews` and wait up to
    /// `wait` for them to end. `true` only when none is left running.
    fn stop(&self, reviews: &[Uuid], wait: Duration) -> bool;
}

/// The caller that has no turns.
#[derive(Clone, Copy, Debug)]
pub struct NoTurns;

impl ReviewTurns for NoTurns {
    fn stop(&self, _reviews: &[Uuid], _wait: Duration) -> bool {
        true
    }
}

/// What finishing one review's closing observed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReviewRemoval {
    /// The review.
    pub review_id: Uuid,
    /// Whether no folder is left: it was deleted, or there was none.
    pub folder_deleted: bool,
}

impl ReviewRemoval {
    /// The stable code of an incomplete removal, if it was one.
    #[must_use]
    pub const fn code(&self) -> Option<&'static str> {
        if self.folder_deleted {
            None
        } else {
            Some(REMOVAL_INCOMPLETE)
        }
    }
}

/// Stop the turns of the closed `reviews` and delete their folders.
///
/// Every review is attempted; one that cannot be finished does not stop the
/// others. A review that is not closed is never touched.
pub fn finish_closing(
    data_root: &Path,
    reviews: &[Uuid],
    turns: &dyn ReviewTurns,
) -> Vec<ReviewRemoval> {
    let stopped = reviews.is_empty() || turns.stop(reviews, STOP_WAIT);
    reviews
        .iter()
        .map(|review| ReviewRemoval {
            review_id: *review,
            folder_deleted: stopped && delete_review_folder(data_root, *review),
        })
        .collect()
}

/// Delete one closed review's folder and ledger. `true` when no folder is
/// left.
fn delete_review_folder(data_root: &Path, review: Uuid) -> bool {
    let Ok(id) = review.to_string().parse::<WorkspaceId>() else {
        return false;
    };
    let Ok(Some(store)) = ControlStore::open_existing_waiting(data_root) else {
        return false;
    };
    let state = store.closed_review_folder(id);
    let root = store.review_folder_root();
    drop(store);
    let deleted = match state {
        Ok(ReviewFolderState::Gone) => true,
        Ok(ReviewFolderState::Present(path)) => delete_folder(&path),
        Ok(ReviewFolderState::Changed) | Err(_) => false,
    };
    if deleted && let Ok(root) = root {
        let _ = std::fs::remove_file(ledger_path(&root, review));
    }
    deleted
}

#[cfg(test)]
mod tests;
