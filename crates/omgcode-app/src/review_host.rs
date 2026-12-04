//! Review host operations the trusted CLI and the desktop `settings` window
//! share (ADR-0143).
//!
//! Removing a host is one operation in three ordered steps, and this is the
//! only place that performs it:
//!
//! 1. one control-journal record removes the host, ends its token binding, and
//!    names every review bound to it;
//! 2. the control lock is released and [`close_reviews`] closes those reviews;
//! 3. only then is the token's native item deleted.
//!
//! A crash after step 1 leaves an item no record names, which nothing sends. A
//! crash before it leaves the host and its token as they were.

use std::ops::Deref;
use std::path::Path;

use omgcode_core::control::{
    ControlError, ControlStore, CredentialStore, ReviewHostCredentialError, ReviewHostRemoval,
};
use uuid::Uuid;

use crate::review_close::{ReviewRemoval, ReviewTurns, UnseenTurns, finish_closing};

/// A removed review host, and what finishing the closing of its reviews left.
///
/// It derefs to the [`ReviewHostRemoval`] the journal and the native store
/// produced. A review in [`Self::incomplete`] is closed but still has its
/// folder: the host's removal is complete, and the review's own removal is the
/// retry.
#[derive(Debug)]
#[must_use]
pub struct ReviewHostRemoved {
    removal: ReviewHostRemoval,
    /// One entry for each review the removal closed, in the order of
    /// [`ReviewHostRemoval::closed_reviews`].
    pub reviews: Vec<ReviewRemoval>,
}

impl ReviewHostRemoved {
    /// The closed reviews whose folder could not be deleted, which a later
    /// removal of the review retries.
    #[must_use]
    pub fn incomplete(&self) -> Vec<Uuid> {
        self.reviews
            .iter()
            .filter(|review| review.code().is_some())
            .map(|review| review.review_id)
            .collect()
    }
}

impl Deref for ReviewHostRemoved {
    type Target = ReviewHostRemoval;

    fn deref(&self) -> &ReviewHostRemoval {
        &self.removal
    }
}

/// Remove the named review host and its token. The reviews bound to it are
/// closed, and every one of their folders is left for the desktop application
/// to delete: this caller cannot see a turn that runs there, so each is listed
/// in [`ReviewHostRemoved::incomplete`].
///
/// The native store is opened first, so an unavailable or locked store refuses
/// the command before anything is recorded. An item that cannot be deleted is
/// returned in [`ReviewHostRemoval::orphan`], and a review folder that is not
/// deleted in [`ReviewHostRemoved::incomplete`], never as an error that
/// hides the recorded removal.
///
/// # Errors
///
/// A stale `revision`, an unknown name, an unreadable journal, or an
/// unavailable credential store, all before anything is recorded.
pub fn remove_review_host(
    data_root: &Path,
    name: &str,
    revision: u64,
) -> Result<ReviewHostRemoved, ReviewHostCredentialError> {
    // The desktop application may be running a turn of a review this closes, in
    // another process the CLI cannot see or stop, so no folder is deleted here.
    remove_review_host_with(data_root, name, revision, &UnseenTurns)
}

/// [`remove_review_host`], with the caller's way to stop the turns of the
/// reviews the removal closes (the desktop service stops its own).
///
/// # Errors
///
/// As [`remove_review_host`].
pub fn remove_review_host_with(
    data_root: &Path,
    name: &str,
    revision: u64,
    turns: &dyn ReviewTurns,
) -> Result<ReviewHostRemoved, ReviewHostCredentialError> {
    let credentials = CredentialStore::open(data_root)?;
    let mut store =
        ControlStore::open_existing_waiting(data_root)?.ok_or(ControlError::UnknownReviewHost)?;
    let unbound = store.unbind_review_host(name, revision);
    // The record is written, or refused. Release the journal before anything
    // slower runs, so a closing review is never stalled behind this lock.
    drop(store);
    let unbinding = match unbound {
        Ok(unbinding) => unbinding,
        Err(error) => {
            // A journal write whose outcome is uncertain may have removed the
            // host, so the starts that hold its token end; any other refusal
            // recorded nothing and ends none.
            if matches!(error, ReviewHostCredentialError::RemovalUncertain { .. }) {
                turns.host_unbound();
            }
            return Err(error);
        }
    };
    // The record is written: a start in flight holds the token of a host that is
    // gone, and ends now rather than at its next request.
    turns.host_unbound();
    // The record also closed the host's reviews, so nothing starts or
    // dispatches for them. Their turns end and their folders go before the
    // token's item is deleted, so a review still reading with the token ends
    // first. A folder that cannot be deleted stays with its closed review,
    // whose session can retry the removal; it never blocks the host's, and the
    // caller is told which ones stayed.
    let reviews = finish_closing(data_root, unbinding.closed_reviews(), turns);
    Ok(ReviewHostRemoved {
        removal: unbinding.finish(&credentials),
        reviews,
    })
}

#[cfg(test)]
mod tests;
