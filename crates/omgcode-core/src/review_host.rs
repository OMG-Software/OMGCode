//! Review hosts: the code hosts that pull request reviews read from
//! ([`docs/reviews.md`](../../../docs/reviews.md), ADR-0143).
//!
//! A review host is an operator-recorded connection to one code host: a name,
//! a [`ReviewHostKind`], an endpoint, and one token in protected OS storage.
//! The journal side lives in `control::review_host`. This module holds what
//! needs no journal:
//!
//! - [`ReviewHostEndpoint`], the one validated shape of a recorded endpoint,
//!   with the REST base, REST origin, and web origins each kind derives from
//!   it. The rule that validates a self-hosted base URL runs when the endpoint
//!   is recorded, when a journal is replayed, and whenever a value is built
//!   from text, so no endpoint exists that the command would refuse.
//! - [`ReviewHostClient`], the HTTPS client a fetch adapter sends through. It
//!   builds every URL from the recorded REST base plus path segments the
//!   caller gives, so a request cannot name another origin. It sends the token
//!   only to the REST origin, follows no redirect to another origin, pins the
//!   connection to the addresses its policy checked, and bounds every
//!   response.
//!
//! Nothing here fetches a pull request. No adapter has run against a real
//! host, and no host is claimed to work.

mod authorization;
mod client;
mod endpoint;

pub use authorization::{MAX_TOKEN_BYTES, TokenRefusal, validate_review_token};
pub use client::{
    BodyLimit, CONNECT_TIMEOUT, MAX_FILE_BYTES, MAX_IN_FLIGHT, MAX_JSON_BYTES, MAX_REDIRECTS,
    REQUEST_DEADLINE, RedirectRefusal, RequestRefusal, ReviewHostClient, ReviewHostError,
    ReviewRequest, ReviewResponse,
};
pub use endpoint::{
    EndpointRefusal, MAX_BASE_URL_BYTES, MAX_ORGANIZATION_BYTES, ReviewHostEndpoint,
    valid_review_host_name,
};
use serde::{Deserialize, Serialize};

/// The code hosts a review can read from.
///
/// The spelling is stored in the control journal, so a journal that records a
/// review host cannot be read by a build that predates the kind.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
pub enum ReviewHostKind {
    /// `github.com`.
    #[serde(rename = "github")]
    GitHub,
    /// GitHub Enterprise Server at an operator-typed base URL.
    #[serde(rename = "github_enterprise")]
    GitHubEnterprise,
    /// `gitlab.com`.
    #[serde(rename = "gitlab")]
    GitLab,
    /// A self-managed GitLab at an operator-typed base URL.
    #[serde(rename = "gitlab_self_managed")]
    GitLabSelfManaged,
    /// Azure DevOps Services, in one organization.
    #[serde(rename = "azure_devops")]
    AzureDevOps,
    /// Azure DevOps Server at an operator-typed base URL that ends with the
    /// collection.
    #[serde(rename = "azure_devops_server")]
    AzureDevOpsServer,
    /// Bitbucket Cloud.
    #[serde(rename = "bitbucket_cloud")]
    BitbucketCloud,
    /// Bitbucket Data Center at an operator-typed base URL.
    #[serde(rename = "bitbucket_data_center")]
    BitbucketDataCenter,
}

/// How a host expects its token in a request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TokenScheme {
    /// `Authorization: Bearer <token>`.
    Bearer,
    /// `PRIVATE-TOKEN: <token>`.
    PrivateToken,
    /// `Authorization: Basic <base64(":" + token)>`: an empty user name.
    BasicEmptyUser,
    /// `Authorization: Basic <base64(username + ":" + token)>`, for a Git
    /// Credential Manager token whose username the host checks (ADR-0149).
    BasicWithUser,
}

impl ReviewHostKind {
    /// Every kind, cloud hosts first within each family, in the order the
    /// contract's table lists them.
    pub const ALL: [Self; 8] = [
        Self::GitHub,
        Self::GitHubEnterprise,
        Self::GitLab,
        Self::GitLabSelfManaged,
        Self::AzureDevOps,
        Self::AzureDevOpsServer,
        Self::BitbucketCloud,
        Self::BitbucketDataCenter,
    ];

    /// The stored and typed spelling.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::GitHub => "github",
            Self::GitHubEnterprise => "github_enterprise",
            Self::GitLab => "gitlab",
            Self::GitLabSelfManaged => "gitlab_self_managed",
            Self::AzureDevOps => "azure_devops",
            Self::AzureDevOpsServer => "azure_devops_server",
            Self::BitbucketCloud => "bitbucket_cloud",
            Self::BitbucketDataCenter => "bitbucket_data_center",
        }
    }

    /// The kind with this exact spelling, if any.
    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == text)
    }

    /// A short name for a confirmation or a list.
    pub const fn label(self) -> &'static str {
        match self {
            Self::GitHub => "GitHub",
            Self::GitHubEnterprise => "GitHub Enterprise Server",
            Self::GitLab => "GitLab",
            Self::GitLabSelfManaged => "GitLab (self-managed)",
            Self::AzureDevOps => "Azure DevOps Services",
            Self::AzureDevOpsServer => "Azure DevOps Server",
            Self::BitbucketCloud => "Bitbucket Cloud",
            Self::BitbucketDataCenter => "Bitbucket Data Center",
        }
    }

    /// Whether the operator types the host's base URL. Only such a host may
    /// resolve to a private address.
    pub const fn is_self_hosted(self) -> bool {
        matches!(
            self,
            Self::GitHubEnterprise
                | Self::GitLabSelfManaged
                | Self::AzureDevOpsServer
                | Self::BitbucketDataCenter
        )
    }

    /// Whether the host records an organization instead of a base URL.
    pub const fn takes_organization(self) -> bool {
        matches!(self, Self::AzureDevOps)
    }

    /// The username Git's HTTPS sign-in sends with a pasted token when the
    /// operator typed none (ADR-0149): the one each provider documents for
    /// tokens, or an empty one where any name is accepted.
    pub const fn default_git_username(self) -> &'static str {
        match self {
            Self::GitHub | Self::GitHubEnterprise => "x-access-token",
            Self::GitLab | Self::GitLabSelfManaged => "oauth2",
            Self::BitbucketCloud | Self::BitbucketDataCenter => "x-token-auth",
            Self::AzureDevOps | Self::AzureDevOpsServer => "",
        }
    }

    /// How the REST client sends a token Git Credential Manager returned
    /// (ADR-0149). GCM's GitHub, GitLab, and Bitbucket tokens are OAuth
    /// access tokens, which those hosts take as `Bearer`; an Azure DevOps
    /// token is sent as Git sends it, Basic with GCM's username.
    pub const fn credential_manager_scheme(self) -> TokenScheme {
        match self {
            Self::AzureDevOps | Self::AzureDevOpsServer => TokenScheme::BasicWithUser,
            Self::GitHub
            | Self::GitHubEnterprise
            | Self::GitLab
            | Self::GitLabSelfManaged
            | Self::BitbucketCloud
            | Self::BitbucketDataCenter => TokenScheme::Bearer,
        }
    }

    /// How the host expects its token.
    pub const fn token_scheme(self) -> TokenScheme {
        match self {
            Self::GitHub
            | Self::GitHubEnterprise
            | Self::BitbucketCloud
            | Self::BitbucketDataCenter => TokenScheme::Bearer,
            Self::GitLab | Self::GitLabSelfManaged => TokenScheme::PrivateToken,
            Self::AzureDevOps | Self::AzureDevOpsServer => TokenScheme::BasicEmptyUser,
        }
    }
}

#[cfg(test)]
mod tests;
