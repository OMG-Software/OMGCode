//! Which adapter serves which host kind. Every recorded kind has one: GitHub
//! and GitHub Enterprise Server, GitLab and GitLab self-managed, Azure DevOps
//! Services and Server, Bitbucket Cloud, and Bitbucket Data Center. A kind
//! asked to read an address of another kind's form is refused with
//! `review_host_kind_unsupported` before anything is created. No adapter has
//! run against a real host.

use super::adapter::{HostHttp, ReviewAdapter};
use super::azure_devops::{self, AzureDevOpsAdapter};
use super::bitbucket_cloud::{self, BitbucketCloudAdapter};
use super::bitbucket_data_center::{self, BitbucketDataCenterAdapter};
use super::error::ReviewError;
use super::github::{GitHubAdapter, Lookup};
use super::gitlab::{GitLabAdapter, valid_project_path};
use super::url::PullRequestRef;
use crate::review_host::ReviewHostKind;

/// The stable code for a kind without an adapter.
pub const UNSUPPORTED_CODE: &str = "review_host_kind_unsupported";
const UNSUPPORTED_TEXT: &str = "no adapter reads pull requests from this kind of host yet";

/// Whether the kind has an adapter for the address's form. Sends nothing.
///
/// # Errors
///
/// [`ReviewError::Refused`] with [`UNSUPPORTED_CODE`] when it has none.
pub fn supports(kind: ReviewHostKind, pull_request: &PullRequestRef) -> Result<(), ReviewError> {
    match (kind, pull_request) {
        (
            ReviewHostKind::GitHub | ReviewHostKind::GitHubEnterprise,
            PullRequestRef::GitHub { .. },
        ) => Ok(()),
        (
            ReviewHostKind::AzureDevOps | ReviewHostKind::AzureDevOpsServer,
            PullRequestRef::AzureDevOps { .. },
        )
        | (
            ReviewHostKind::GitLab | ReviewHostKind::GitLabSelfManaged,
            PullRequestRef::GitLab { .. },
        ) => Ok(()),
        (ReviewHostKind::BitbucketCloud, PullRequestRef::BitbucketCloud { .. })
        | (ReviewHostKind::BitbucketDataCenter, PullRequestRef::BitbucketDataCenter { .. }) => {
            Ok(())
        }
        _ => Err(ReviewError::Refused(UNSUPPORTED_CODE, UNSUPPORTED_TEXT)),
    }
}

/// An adapter for the pull request an address named.
///
/// # Errors
///
/// [`ReviewError::Refused`] with [`UNSUPPORTED_CODE`] when the kind has no
/// adapter, or when the address names a pull request of another kind.
pub fn adapter_for<'a>(
    kind: ReviewHostKind,
    http: HostHttp<'a>,
    pull_request: &PullRequestRef,
    lookup: Lookup,
) -> Result<Box<dyn ReviewAdapter + 'a>, ReviewError> {
    match (kind, pull_request) {
        (
            ReviewHostKind::GitHub | ReviewHostKind::GitHubEnterprise,
            PullRequestRef::GitHub {
                owner,
                repo,
                number,
            },
        ) => Ok(Box::new(GitHubAdapter::new(
            http, owner, repo, *number, lookup,
        ))),
        (
            ReviewHostKind::AzureDevOps | ReviewHostKind::AzureDevOpsServer,
            PullRequestRef::AzureDevOps {
                project,
                repository,
                id,
            },
        ) => Ok(Box::new(AzureDevOpsAdapter::new(
            http, project, repository, *id,
        ))),
        (
            ReviewHostKind::GitLab | ReviewHostKind::GitLabSelfManaged,
            PullRequestRef::GitLab { project_path, iid },
        ) => Ok(Box::new(GitLabAdapter::new(http, project_path, *iid))),
        (
            ReviewHostKind::BitbucketCloud,
            PullRequestRef::BitbucketCloud {
                workspace,
                repository,
                id,
            },
        ) => Ok(Box::new(BitbucketCloudAdapter::new(
            http, workspace, repository, *id,
        ))),
        (
            ReviewHostKind::BitbucketDataCenter,
            PullRequestRef::BitbucketDataCenter {
                project,
                repository,
                personal,
                id,
            },
        ) => Ok(Box::new(BitbucketDataCenterAdapter::new(
            http, project, repository, *personal, *id,
        ))),
        _ => Err(ReviewError::Refused(UNSUPPORTED_CODE, UNSUPPORTED_TEXT)),
    }
}

/// The number a pull request is known by.
pub const fn pull_request_number(pull_request: &PullRequestRef) -> u64 {
    match pull_request {
        PullRequestRef::GitHub { number, .. } => *number,
        PullRequestRef::GitLab { iid, .. } => *iid,
        PullRequestRef::AzureDevOps { id, .. }
        | PullRequestRef::BitbucketCloud { id, .. }
        | PullRequestRef::BitbucketDataCenter { id, .. } => *id,
    }
}

/// The pull request a manifest records, in the form its host kind names it.
///
/// # Errors
///
/// [`ReviewError::Malformed`] for a repository name that the kind's form does
/// not admit.
pub fn pull_request_of(
    kind: ReviewHostKind,
    target_repository: &str,
    number: u64,
) -> Result<PullRequestRef, ReviewError> {
    match kind {
        ReviewHostKind::GitHub | ReviewHostKind::GitHubEnterprise => {
            let (owner, repo) = target_repository
                .split_once('/')
                .ok_or(ReviewError::Malformed)?;
            Ok(PullRequestRef::GitHub {
                owner: owner.to_owned(),
                repo: repo.to_owned(),
                number,
            })
        }
        ReviewHostKind::AzureDevOps | ReviewHostKind::AzureDevOpsServer => {
            if !azure_devops::valid_repository(target_repository) {
                return Err(ReviewError::Malformed);
            }
            let (project, repository) = target_repository
                .split_once('/')
                .ok_or(ReviewError::Malformed)?;
            Ok(PullRequestRef::AzureDevOps {
                project: project.to_owned(),
                repository: repository.to_owned(),
                id: number,
            })
        }
        ReviewHostKind::GitLab | ReviewHostKind::GitLabSelfManaged => {
            if !valid_project_path(target_repository) {
                return Err(ReviewError::Malformed);
            }
            Ok(PullRequestRef::GitLab {
                project_path: target_repository.to_owned(),
                iid: number,
            })
        }
        ReviewHostKind::BitbucketCloud => {
            bitbucket_cloud::pull_request_ref(target_repository, number)
        }
        ReviewHostKind::BitbucketDataCenter => {
            bitbucket_data_center::pull_request_ref(target_repository, number)
        }
    }
}
