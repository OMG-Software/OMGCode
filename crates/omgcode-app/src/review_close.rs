//! Finishing the closing of reviews (ADR-0144).
//!
//! The closing record in the control journal comes first: from it on, no turn
//! starts and no tool call dispatches for the review. Then, in this order:
//!
//! 1. every turn of the review's sessions is cancelled and joined, which also
//!    ends a fetch it started. Nothing of a review is deleted before its turns
//!    have ended, and when that is not observed within [`STOP_WAIT`] its folder
//!    is left, and only its own: another review of the same removal whose
//!    turns ended is finished;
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
use omgcode_core::review::tools::remove_ledger_files;
use uuid::Uuid;

/// How long closing waits for the review's turns to end.
pub const STOP_WAIT: Duration = Duration::from_secs(60);

/// The code of a closed review whose folder could not be fully deleted.
pub const REMOVAL_INCOMPLETE: &str = "review_removal_incomplete";

/// Cancels and joins the running turns of reviews. The desktop service stops
/// its own. A caller that cannot see the turns of another process must not
/// say that none runs: it answers `false` ([`UnseenTurns`]).
pub trait ReviewTurns {
    /// Cancel every running turn of the sessions of `reviews` and wait up to
    /// `wait`, for all of them together, for them to end. Returns the reviews
    /// of which no turn is left running, and none that was not given: a review
    /// that is left out keeps its folder, and the others are finished.
    fn stop(&self, reviews: &[Uuid], wait: Duration) -> Vec<Uuid>;

    /// Called once the removal of a review host is recorded, or may be (a
    /// journal write whose outcome is uncertain), before any turn is stopped
    /// and before the host's token is deleted. The desktop service ends the
    /// review starts in flight here, which hold the token of a host that is
    /// gone. A removal that was refused calls nothing, so it ends no start.
    fn host_unbound(&self) {}
}

/// A caller that knows no turn of these reviews runs, because it is the only
/// process that could run one and has none.
#[derive(Clone, Copy, Debug)]
pub struct NoTurns;

impl ReviewTurns for NoTurns {
    fn stop(&self, reviews: &[Uuid], _wait: Duration) -> Vec<Uuid> {
        reviews.to_vec()
    }
}

/// A caller that runs no review turn but cannot see another process's: the
/// trusted CLI, while the desktop application may be running a turn or a
/// `review_fetch_file` call in a review the CLI closes. It cannot stop those
/// and cannot observe that none runs, so it never reports the turns as ended:
/// the folders stay and the removal is reported as `review_removal_incomplete`,
/// which removing the review in the desktop application completes after it has
/// stopped its own turns.
#[derive(Clone, Copy, Debug)]
pub struct UnseenTurns;

impl ReviewTurns for UnseenTurns {
    fn stop(&self, _reviews: &[Uuid], _wait: Duration) -> Vec<Uuid> {
        Vec::new()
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
/// others. The turns of each review are judged on their own: a review whose
/// turns did not end keeps its folder, and the others lose theirs. A review
/// that is not closed is never touched.
pub fn finish_closing(
    data_root: &Path,
    reviews: &[Uuid],
    turns: &dyn ReviewTurns,
) -> Vec<ReviewRemoval> {
    let ended = if reviews.is_empty() {
        Vec::new()
    } else {
        turns.stop(reviews, STOP_WAIT)
    };
    reviews
        .iter()
        .map(|review| ReviewRemoval {
            review_id: *review,
            folder_deleted: ended.contains(review) && delete_review_folder(data_root, *review),
        })
        .collect()
}

/// Delete one closed review's folder and ledger files. `true` when no folder
/// and no ledger file is left; a ledger file that cannot be removed keeps the
/// removal incomplete so that a retry removes it.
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
    deleted && root.is_ok_and(|root| remove_ledger_files(&root, review))
}

#[cfg(test)]
mod tests;
