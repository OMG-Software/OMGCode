//! Why a review step failed. Each reason has a stable code, and none carries
//! text from a host, a path, a URL, or the token.

use std::borrow::Cow;

use thiserror::Error;

use crate::review_host::ReviewHostError;

/// A failed review step.
#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
pub enum ReviewError {
    /// The client failed before a status arrived.
    #[error("the review host request failed: {}", .0.code())]
    Host(ReviewHostError),
    /// The host answered with a status the step cannot use. A 401, 403, or 404
    /// says what it usually means for a token, because a host answers a
    /// private repository that the token cannot see with 404, not 401.
    #[error("{}", status_text(*.0))]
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

/// What the operator is told about a 401.
pub(crate) const UNAUTHORIZED_TEXT: &str = "the review host refused the token (status 401): it is wrong, expired, or revoked; set a new token for the account, or log it in again, in Settings > System > Source control";
/// What the operator is told about a 403.
pub(crate) const FORBIDDEN_TEXT: &str = "the review host refused access (status 403): the token lacks a scope the review needs, or the repository's organization has not approved or authorized it";
/// What the operator is told about a 404. GitHub, GitLab, and Bitbucket answer
/// a private repository that the token cannot see as if it did not exist.
pub(crate) const NOT_FOUND_TEXT: &str = "the review host answered 404: the pull request does not exist, or the token cannot see its repository (a private repository the token has no access to answers 404)";

/// The text of a status. It holds no text from the host.
fn status_text(status: u16) -> Cow<'static, str> {
    match status {
        401 => Cow::Borrowed(UNAUTHORIZED_TEXT),
        403 => Cow::Borrowed(FORBIDDEN_TEXT),
        404 => Cow::Borrowed(NOT_FOUND_TEXT),
        other => Cow::Owned(format!("the review host answered with status {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_access_status_says_it_is_about_the_token_and_others_give_the_number() {
        let unauthorized = ReviewError::Status(401).to_string();
        assert!(unauthorized.contains("status 401"), "{unauthorized}");
        assert!(unauthorized.contains("refused the token"), "{unauthorized}");
        let forbidden = ReviewError::Status(403).to_string();
        assert!(forbidden.contains("status 403"), "{forbidden}");
        assert!(forbidden.contains("lacks a scope"), "{forbidden}");
        let missing = ReviewError::Status(404).to_string();
        assert!(missing.contains("404"), "{missing}");
        assert!(missing.contains("cannot see its repository"), "{missing}");
        assert_eq!(
            ReviewError::Status(418).to_string(),
            "the review host answered with status 418"
        );
        // The codes are unchanged.
        assert_eq!(ReviewError::Status(401).code(), "review_host_unauthorized");
        assert_eq!(ReviewError::Status(403).code(), "review_host_forbidden");
        assert_eq!(ReviewError::Status(404).code(), "review_host_not_found");
    }
}
