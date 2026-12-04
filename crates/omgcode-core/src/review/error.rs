//! Why a review step failed. Each reason has a stable code, and none carries
//! text from a host, a path, a URL, or the token.

use thiserror::Error;

use crate::review_host::ReviewHostError;

/// A failed review step.
#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
pub enum ReviewError {
    /// The client failed before a status arrived.
    #[error("the review host request failed: {}", .0.code())]
    Host(ReviewHostError),
    /// The host answered with a status the step cannot use.
    #[error("the review host answered with status {0}")]
    Status(u16),
    /// The host kept asking the client to wait, or asked for too long a wait.
    #[error("the review host rate limit was reached")]
    RateLimited,
    /// The operator cancelled.
    #[error("the review was cancelled")]
    Cancelled,
    /// The fetch reached its request budget.
    #[error("the review's request budget is used up")]
    RequestBudget,
    /// The host's answer does not have the documented shape.
    #[error("the review host's response is not in the documented form")]
    Malformed,
    /// A fixed refusal, with its stable code.
    #[error("{1}")]
    Refused(&'static str, &'static str),
    /// The review folder could not be written or read.
    #[error("the review folder could not be used: {0}")]
    Folder(&'static str),
}

impl ReviewError {
    /// The stable code, which journals and the interface show.
    pub const fn code(self) -> &'static str {
        match self {
            Self::Host(error) => error.code(),
            Self::Status(401) => "review_host_unauthorized",
            Self::Status(403) => "review_host_forbidden",
            Self::Status(404) => "review_host_not_found",
            Self::Status(500..=599) => "review_host_server_error",
            Self::Status(_) => "review_host_status",
            Self::RateLimited => "review_host_rate_limited",
            Self::Cancelled => "review_cancelled",
            Self::RequestBudget => "review_request_budget",
            Self::Malformed => "review_host_response_invalid",
            Self::Refused(code, _) => code,
            Self::Folder(_) => "review_folder_failed",
        }
    }
}

impl From<ReviewHostError> for ReviewError {
    fn from(error: ReviewHostError) -> Self {
        match error {
            ReviewHostError::Cancelled => Self::Cancelled,
            other => Self::Host(other),
        }
    }
}
