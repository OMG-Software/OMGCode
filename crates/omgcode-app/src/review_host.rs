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

use std::path::Path;

use omgcode_core::control::{
    ControlError, ControlStore, CredentialStore, ReviewHostCredentialError, ReviewHostRemoval,
};
use uuid::Uuid;

/// Remove the named review host and its token.
///
/// The native store is opened first, so an unavailable or locked store refuses
/// the command before anything is recorded. An item that cannot be deleted is
/// returned in [`ReviewHostRemoval::orphan`], never as an error that hides the
/// recorded removal.
///
/// # Errors
///
/// A stale `revision`, an unknown name, an unreadable journal, or an
/// unavailable credential store, all before anything is recorded.
pub fn remove_review_host(
    data_root: &Path,
    name: &str,
    revision: u64,
) -> Result<ReviewHostRemoval, ReviewHostCredentialError> {
    let credentials = CredentialStore::open(data_root)?;
    let mut store =
        ControlStore::open_existing_waiting(data_root)?.ok_or(ControlError::UnknownReviewHost)?;
    let unbinding = store.unbind_review_host(name, revision)?;
    // The record is written. Release the journal before anything slower runs,
    // so a closing review is never stalled behind this lock.
    drop(store);
    close_reviews(unbinding.closed_reviews());
    Ok(unbinding.finish(&credentials))
}

/// Close the reviews a host removal recorded.
///
/// This is the hook for the review folder increment: it runs after the removal
/// record is written and before the token's item is deleted, so a review that
/// is still reading with the token ends first. No review exists until review
/// folders do, so the record always names none.
fn close_reviews(closed: &[Uuid]) {
    debug_assert!(
        closed.is_empty(),
        "a removal names a review that nothing closes"
    );
}

#[cfg(test)]
mod tests;
