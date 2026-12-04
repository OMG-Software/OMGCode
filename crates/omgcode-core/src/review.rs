//! Pull request reviews: the pure parsers, the host adapters, the fetch that
//! fills a review folder, and the two tools a review session adds
//! ([reviews](../../../docs/reviews.md)).
//!
//! Everything a host or a pull request says is untrusted. Parsing and path
//! checks come first and refuse rather than rewrite, a fetch writes only
//! through the file broker's anchored exclusive create, and nothing here sends
//! a request except through [`crate::review_host::ReviewHostClient`], which
//! holds the token and the address policy.

pub mod adapter;
pub mod adapters;
pub mod azure_devops;
pub mod bitbucket_cloud;
pub mod bitbucket_data_center;
pub mod budget;
pub mod context;
pub mod diff;
pub mod error;
pub mod fetch;
pub mod folder;
pub mod github;
pub mod gitlab;
pub mod model;
pub mod path;
pub mod start;
pub mod summary;
pub mod tools;
pub mod url;

#[cfg(test)]
mod azure_devops_tests;
#[cfg(test)]
mod bitbucket_cloud_tests;
#[cfg(test)]
mod bitbucket_data_center_tests;
#[cfg(test)]
mod fetch_tests;
#[cfg(test)]
mod github_tests;
#[cfg(test)]
mod gitlab_tests;
#[cfg(test)]
pub(crate) mod start_tests;
#[cfg(test)]
pub(crate) mod test_host;
#[cfg(test)]
mod tools_tests;
