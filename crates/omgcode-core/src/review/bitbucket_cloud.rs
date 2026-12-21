//! The Bitbucket Cloud adapter.
//!
//! Request shapes follow Atlassian's Bitbucket Cloud REST documentation, read
//! from its OpenAPI specification (<https://api.bitbucket.org/swagger.json>)
//! on 2026-12-04, and have not run against a real host (ADR-0145). The REST
//! base is `https://api.bitbucket.org/2.0`, and `{repo}` is `{workspace}/{slug}`:
//!
//! | Fact | Request | Documentation |
//! | --- | --- | --- |
//! | Pull request | `GET repositories/{repo}/pullrequests/{id}` | [get a pull request](https://developer.atlassian.com/cloud/bitbucket/rest/api-group-pullrequests/#api-repositories-workspace-repo-slug-pullrequests-pull-request-id-get) |
//! | Full head commit, only when the pull request gives a short hash | `GET repositories/{source repo}/commit/{hash}` | [get a commit](https://developer.atlassian.com/cloud/bitbucket/rest/api-group-commits/#api-repositories-workspace-repo-slug-commit-commit-get) |
//! | Base commit | `GET repositories/{repo}/merge-base/{head}..{destination}` | [get the common ancestor](https://developer.atlassian.com/cloud/bitbucket/rest/api-group-commits/#api-repositories-workspace-repo-slug-merge-base-revspec-get) |
//! | Changed files | `GET repositories/{source repo}/diffstat/{head}..{base}?pagelen=500&topic=false[&page=N]` | [diffstat of two commits](https://developer.atlassian.com/cloud/bitbucket/rest/api-group-commits/#api-repositories-workspace-repo-slug-diffstat-spec-get) |
//! | Head tree | `GET repositories/{repo}/src/{commit}?max_depth=10&pagelen=100[&page=N]` | [get a file or directory](https://developer.atlassian.com/cloud/bitbucket/rest/api-group-source/#api-repositories-workspace-repo-slug-src-commit-path-get) |
//! | One entry's kind and size | `GET repositories/{repo}/src/{commit}/{path}?format=meta` | the same resource |
//! | One file | `GET repositories/{repo}/src/{commit}/{path}` | the same resource |
//!
//! Choices the documentation does not settle, all unverified:
//!
//! - **Base commit.** The pull request's own diff is the source commit against
//!   the merge base of the source and destination commits (the documentation
//!   of the repository diffstat's `topic` parameter). The adapter asks the
//!   merge-base resource of the target repository for that commit and has no
//!   fallback: a failing request fails the step. For a fork the resource may
//!   not know the fork's commit; the answer is then a `404`, not a guess.
//! - **Short hashes.** The pull request's commit hashes are documented as at
//!   least 7 hexadecimal characters, so a short one is resolved once, in the
//!   repository it belongs to, and must give a full hash that starts with it.
//! - **The diffstat.** The pull request's own diffstat is documented only as
//!   a redirect to a repository diffstat "with the revspec that corresponds
//!   to the pull request", and the client follows no redirect (ADR-0177). The
//!   adapter asks the repository diffstat itself, in the source repository,
//!   for the two commits the versions are read at: the head commit, then the
//!   base commit (the documented order, the opposite of `git diff`), with
//!   `topic=false` for a plain two-commit diff. The base is the merge base of
//!   the head, so the source repository holds both commits, and the list is
//!   the pull request's own diff. For a merged pull request the host's own
//!   list can differ; for an open one or a fork that is unverified
//!   (ADR-0177). The adapter still checks that the page the host answers is
//!   the page it asked for and never loops on one page.
//! - **The root listing.** The documentation asks for a trailing slash on the
//!   root listing (`src/{commit}/`), and a request cannot end in an empty
//!   segment, so the adapter asks for `src/{commit}`. A `404` or a `555` (the
//!   documented timeout of a deep listing) ends the listing as incomplete and
//!   the review goes on without a head tree.
//! - **Links and submodules.** A `format=meta` answer lists `attributes`,
//!   which the documentation defines as `link`, `executable`, `subrepository`,
//!   `binary`, and `lfs`, so each version costs a `format=meta` request before
//!   its raw request. The contents of a `link` file are its target and those of
//!   a `subrepository` file are the submodule's commit.
//! - **Git LFS.** A raw request for an LFS file is documented as a redirect to
//!   another origin, which the client refuses. The adapter refuses an `lfs`
//!   file before asking, with [`LFS_CODE`].
//!
//! The pagination links the host sends (`next`) are data: the adapter reads
//! only the `page` value out of one, checks it is a plain token, and rebuilds
//! the request from its own segments, so a link never names where the token
//! goes.

use std::collections::HashSet;

use reqwest::Url;
use serde::Deserialize;

use super::adapter::{
    ChangedList, Commits, Fetched, HostHttp, PullRequestInfo, RawFile, ReviewAdapter, Side,
    TreeListing, valid_commit, valid_repository,
};
use super::error::ReviewError;
use super::model::{FileStatus, MAX_VERSION_BYTES};
use super::url::PullRequestRef;
use crate::review_host::{BodyLimit, RequestRefusal, ReviewHostError, ReviewRequest};

/// The code of a version that is a Git LFS object, which the host serves from
/// another origin.
pub const LFS_CODE: &str = "review_host_lfs_unsupported";
const LFS_TEXT: &str = "the file is a Git LFS object that the host serves from another origin";

/// The page size asked of the diffstat: its documented default.
const DIFFSTAT_PAGELEN: &str = "500";
/// The most diffstat pages one fetch reads.
const MAX_DIFFSTAT_PAGES: usize = 40;
/// The page size asked of a directory listing: its documented maximum.
const TREE_PAGELEN: &str = "100";
/// How deep one listing recurses.
const TREE_MAX_DEPTH: usize = 10;
/// The most listing requests one head tree takes.
const MAX_TREE_REQUESTS: usize = 100;
/// The most bytes a link's target may take.
const MAX_LINK_BYTES: u64 = 4096;
/// The most bytes a submodule's commit may take.
const MAX_SUBMODULE_BYTES: usize = 256;
/// The longest page token read out of a pagination link.
const MAX_PAGE_TOKEN_BYTES: usize = 128;
/// The longest state text.
const MAX_STATE_BYTES: usize = 32;
/// The shortest and longest abbreviated hash.
const SHORT_HASH_BYTES: std::ops::RangeInclusive<usize> = 7..=64;
/// The media type of a raw file request.
const ANY_MEDIA_TYPE: &str = "*/*";

/// The adapter for one pull request.
pub struct BitbucketCloudAdapter<'a> {
    http: HostHttp<'a>,
    workspace: String,
    repository: String,
    id: u64,
}

impl<'a> BitbucketCloudAdapter<'a> {
    /// An adapter for pull request `id` of `workspace/repository`.
    pub fn new(http: HostHttp<'a>, workspace: &str, repository: &str, id: u64) -> Self {
        Self {
            http,
            workspace: workspace.to_owned(),
            repository: repository.to_owned(),
            id,
        }
    }

    fn target(&self) -> String {
        format!("{}/{}", self.workspace, self.repository)
    }

    /// The full hash of a commit the pull request named, resolving a short one
    /// in the repository it belongs to.
    fn full_commit(&mut self, repository: &str, reported: &str) -> Result<String, ReviewError> {
        if valid_commit(reported) {
            return Ok(reported.to_owned());
        }
        if !is_abbreviation(reported) {
            return Err(ReviewError::Malformed);
        }
        let (workspace, name) = split_repository(repository)?;
        let request = build(
            &["repositories", workspace, name, "commit", reported],
            BodyLimit::Json,
            &[],
            None,
        )?;
        let commit: CommitJson = self.http.get_json(&request)?;
        if valid_commit(&commit.hash) && commit.hash.starts_with(reported) {
            Ok(commit.hash)
        } else {
            Err(ReviewError::Malformed)
        }
    }

    /// The raw bytes of one entry and whether the host called them too large.
    fn raw(&mut self, segments: &[&str]) -> Result<(Vec<u8>, bool), ReviewError> {
        let request = build(segments, BodyLimit::File, &[], Some(ANY_MEDIA_TYPE))?;
        let response = self.http.get(&request)?;
        let too_large = response.exceeds_file_limit();
        Ok((response.into_body(), too_large))
    }
}

impl ReviewAdapter for BitbucketCloudAdapter<'_> {
    fn pull_request(&mut self) -> Result<PullRequestInfo, ReviewError> {
        let target = self.target();
        if !valid_repository(&target) {
            return Err(ReviewError::Malformed);
        }
        let id = self.id.to_string();
        let request = build(
            &[
                "repositories",
                &self.workspace,
                &self.repository,
                "pullrequests",
                &id,
            ],
            BodyLimit::Json,
            &[],
            None,
        )?;
        let pull: PullJson = self.http.get_json(&request)?;
        if pull.id.is_some_and(|reported| reported != self.id) {
            return Err(ReviewError::Malformed);
        }
        // The address named the repository; a host that answers with another
        // one is not the pull request the operator typed.
        let reported_target = pull
            .destination
            .repository
            .as_ref()
            .map_or(target.as_str(), |repo| repo.full_name.as_str());
        if !reported_target.eq_ignore_ascii_case(&target) {
            return Err(ReviewError::Malformed);
        }
        let source = match &pull.source.repository {
            Some(repo) => {
                if !valid_repository(&repo.full_name) {
                    return Err(ReviewError::Malformed);
                }
                if repo.full_name.eq_ignore_ascii_case(&target) {
                    target.clone()
                } else {
                    repo.full_name.clone()
                }
            }
            // A deleted fork: nothing documents where its commits are kept, so
            // the target is asked, and a version it lacks fails on its own.
            None => target.clone(),
        };
        let reported_head = pull.source.commit.ok_or(ReviewError::Malformed)?.hash;
        let destination = pull.destination.commit.ok_or(ReviewError::Malformed)?.hash;
        if !is_abbreviation(&destination) {
            return Err(ReviewError::Malformed);
        }
        let head = self.full_commit(&source, &reported_head)?;

        let range = format!("{head}..{destination}");
        let merge_base = build(
            &[
                "repositories",
                &self.workspace,
                &self.repository,
                "merge-base",
                &range,
            ],
            BodyLimit::Json,
            &[],
            None,
        )?;
        let base: CommitJson = self.http.get_json(&merge_base)?;
        if !valid_commit(&base.hash) {
            return Err(ReviewError::Malformed);
        }
        Ok(PullRequestInfo {
            title: pull.title.unwrap_or_default(),
            description: pull
                .summary
                .and_then(|summary| summary.raw)
                .or(pull.description)
                .unwrap_or_default(),
            author: pull
                .author
                .and_then(|author| author.display_name)
                .unwrap_or_default(),
            state: state_text(pull.state)?,
            target_repository: target,
            source_repository: source,
            base_commit: base.hash,
            head_commit: head,
            total_files: None,
            diff_refs: None,
        })
    }

    fn changed_files(
        &mut self,
        info: &PullRequestInfo,
        limit: usize,
    ) -> Result<ChangedList, ReviewError> {
        let (workspace, name) = split_repository(&info.source_repository)?;
        if !valid_commit(&info.head_commit) || !valid_commit(&info.base_commit) {
            return Err(ReviewError::Malformed);
        }
        // The documented order: the commit with the changes, then the one it
        // is compared to.
        let spec = format!("{}..{}", info.head_commit, info.base_commit);
        let mut list = ChangedList::default();
        let mut token: Option<String> = None;
        for _ in 0..MAX_DIFFSTAT_PAGES {
            let mut query = vec![("pagelen", DIFFSTAT_PAGELEN), ("topic", "false")];
            if let Some(token) = &token {
                query.push(("page", token.as_str()));
            }
            let request = build(
                &["repositories", workspace, name, "diffstat", &spec],
                BodyLimit::Json,
                &query,
                None,
            )?;
            let page: DiffstatPage = self.http.get_json(&request)?;
            expect_page(page.page, token.as_deref())?;
            for entry in page.values {
                if list.files.len() >= limit {
                    list.more = true;
                    return Ok(list);
                }
                list.files.push(raw_file(entry)?);
            }
            let Some(next) = page.next else {
                return Ok(list);
            };
            let following = page_token(&next)?;
            if list.files.len() >= limit {
                list.more = true;
                return Ok(list);
            }
            if token.as_deref() == Some(following.as_str()) {
                // The host named the page it just gave.
                return Err(ReviewError::Malformed);
            }
            token = Some(following);
        }
        // The page cap came first: the host lists more.
        list.more = true;
        Ok(list)
    }

    fn head_tree(&mut self, commits: &Commits, limit: usize) -> Result<TreeListing, ReviewError> {
        let (workspace, name) = split_repository(&commits.source_repository)?;
        let commit = &commits.head_commit;
        if !valid_commit(commit) {
            return Err(ReviewError::Malformed);
        }
        let depth = TREE_MAX_DEPTH.to_string();
        let mut paths: Vec<String> = Vec::new();
        let mut directories: Vec<String> = Vec::new();
        let mut complete = true;
        let mut token: Option<String> = None;
        let mut finished = false;
        for _ in 0..MAX_TREE_REQUESTS {
            let mut query = vec![("max_depth", depth.as_str()), ("pagelen", TREE_PAGELEN)];
            if let Some(token) = &token {
                query.push(("page", token.as_str()));
            }
            let request = build(
                &["repositories", workspace, name, "src", commit],
                BodyLimit::Json,
                &query,
                None,
            )?;
            let page: TreePage = match self.http.get_json(&request) {
                Ok(page) => page,
                // A listing the host cannot give (see the module's notes on the
                // root listing, and 555 for a listing that timed out).
                Err(ReviewError::Status(404 | 555)) => {
                    complete = false;
                    finished = true;
                    break;
                }
                Err(error) => return Err(error),
            };
            expect_page(page.page, token.as_deref())?;
            for entry in page.values {
                match entry.kind.as_str() {
                    "commit_file" => {
                        if paths.len() >= limit {
                            complete = false;
                        } else {
                            paths.push(entry.path);
                        }
                    }
                    "commit_directory" => directories.push(entry.path),
                    _ => {}
                }
            }
            let Some(next) = page.next else {
                finished = true;
                break;
            };
            if !complete {
                // The entry limit was reached; the rest is not read.
                finished = true;
                break;
            }
            let following = page_token(&next)?;
            if token.as_deref() == Some(following.as_str()) {
                return Err(ReviewError::Malformed);
            }
            token = Some(following);
        }
        // The request cap came first, so the host lists more.
        if !finished {
            complete = false;
        }
        // A directory with no listed file below it was not listed to its
        // depth: the recursion stopped, or a request failed.
        let mut parents: HashSet<&str> = HashSet::new();
        for path in &paths {
            for (index, _) in path.match_indices('/') {
                if let Some(parent) = path.get(..index) {
                    parents.insert(parent);
                }
            }
        }
        if directories
            .iter()
            .any(|directory| !parents.contains(directory.as_str()))
        {
            complete = false;
        }
        Ok(TreeListing { paths, complete })
    }

    fn fetch_version(
        &mut self,
        commits: &Commits,
        side: Side,
        path: &str,
    ) -> Result<Fetched, ReviewError> {
        let (repository, commit) = commits.of(side);
        let (workspace, name) = split_repository(repository)?;
        if !valid_commit(commit) {
            return Err(ReviewError::Malformed);
        }
        let mut segments = vec!["repositories", workspace, name, "src", commit];
        segments.extend(path.split('/'));

        let meta_request = build(&segments, BodyLimit::Json, &[("format", "meta")], None)?;
        let meta: MetaJson = self.http.get_json(&meta_request)?;
        match meta.kind.as_str() {
            "commit_file" => {}
            // A directory is no file at this commit.
            "commit_directory" => return Err(ReviewError::Status(404)),
            _ => return Err(ReviewError::Malformed),
        }
        let attributes = meta
            .attributes
            .map(Attributes::into_names)
            .unwrap_or_default();
        let has = |name: &str| attributes.iter().any(|attribute| attribute == name);
        if has("lfs") {
            return Err(ReviewError::Refused(LFS_CODE, LFS_TEXT));
        }
        if has("subrepository") {
            let (bytes, _) = self.raw(&segments)?;
            let text = String::from_utf8_lossy(&bytes).trim().to_owned();
            if bytes.len() > MAX_SUBMODULE_BYTES || !valid_commit(&text) {
                return Err(ReviewError::Malformed);
            }
            return Ok(Fetched::Submodule(text));
        }
        if has("link") {
            if meta.size.is_some_and(|size| size > MAX_LINK_BYTES) {
                return Ok(Fetched::TooLarge);
            }
            let (bytes, _) = self.raw(&segments)?;
            if u64::try_from(bytes.len()).is_ok_and(|length| length > MAX_LINK_BYTES) {
                return Ok(Fetched::TooLarge);
            }
            return Ok(Fetched::Link(String::from_utf8_lossy(&bytes).into_owned()));
        }
        if meta.size.is_some_and(|size| size > MAX_VERSION_BYTES) {
            return Ok(Fetched::TooLarge);
        }
        let (bytes, too_large) = self.raw(&segments)?;
        if too_large {
            Ok(Fetched::TooLarge)
        } else {
            Ok(Fetched::Bytes(bytes))
        }
    }

    fn requests_sent(&self) -> u32 {
        self.http.sent()
    }
}

/// The pull request an address of a manifest's target repository names.
///
/// # Errors
///
/// [`ReviewError::Malformed`] when `target_repository` is not `workspace/slug`.
pub fn pull_request_ref(target_repository: &str, id: u64) -> Result<PullRequestRef, ReviewError> {
    let (workspace, repository) = split_repository(target_repository)?;
    Ok(PullRequestRef::BitbucketCloud {
        workspace: workspace.to_owned(),
        repository: repository.to_owned(),
        id,
    })
}

/// `workspace/slug`, each part checked as the shared repository rule does (1 to
/// 100 bytes of letters, digits, `.`, `_`, and `-`): Bitbucket Cloud's slugs use
/// the same alphabet.
fn split_repository(full_name: &str) -> Result<(&str, &str), ReviewError> {
    if !valid_repository(full_name) {
        return Err(ReviewError::Malformed);
    }
    full_name.split_once('/').ok_or(ReviewError::Malformed)
}

fn refused(refusal: RequestRefusal) -> ReviewError {
    ReviewError::Host(ReviewHostError::Request(refusal))
}

/// One `GET` from path segments and query pairs only.
fn build(
    segments: &[&str],
    limit: BodyLimit,
    query: &[(&str, &str)],
    accept: Option<&str>,
) -> Result<ReviewRequest, ReviewError> {
    let mut request = ReviewRequest::get(segments, limit).map_err(refused)?;
    for (key, value) in query {
        request = request.with_query(key, value).map_err(refused)?;
    }
    if let Some(media) = accept {
        request = request.with_accept(media).map_err(refused)?;
    }
    Ok(request)
}

/// Whether `text` is 7 to 64 lowercase hexadecimal characters: a full hash or
/// an abbreviation of one.
fn is_abbreviation(text: &str) -> bool {
    SHORT_HASH_BYTES.contains(&text.len())
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// The state in lower case: 1 to 32 letters or underscores.
fn state_text(state: Option<String>) -> Result<String, ReviewError> {
    let Some(state) = state else {
        return Ok(String::new());
    };
    if state.is_empty()
        || state.len() > MAX_STATE_BYTES
        || !state
            .bytes()
            .all(|byte| byte.is_ascii_alphabetic() || byte == b'_')
    {
        return Err(ReviewError::Malformed);
    }
    Ok(state.to_ascii_lowercase())
}

/// The `page` value of a pagination link, which is data: nothing else of the
/// link is read, and the value must be a plain token.
fn page_token(link: &str) -> Result<String, ReviewError> {
    let url = Url::parse(link).map_err(|_| ReviewError::Malformed)?;
    let mut pages = url.query_pairs().filter(|(name, _)| name == "page");
    let (_, value) = pages.next().ok_or(ReviewError::Malformed)?;
    let plain = (1..=MAX_PAGE_TOKEN_BYTES).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~'));
    if pages.next().is_some() || !plain {
        return Err(ReviewError::Malformed);
    }
    Ok(value.into_owned())
}

/// Check that a page is the one the request asked for, when the host numbers
/// its pages: the first page is 1, and a numeric token names its own page.
fn expect_page(reported: Option<u64>, asked: Option<&str>) -> Result<(), ReviewError> {
    let expected = match asked {
        None => Some(1),
        Some(token) => token.parse::<u64>().ok(),
    };
    match (expected, reported) {
        (Some(expected), Some(reported)) if expected != reported => Err(ReviewError::Malformed),
        _ => Ok(()),
    }
}

fn raw_file(entry: DiffstatEntry) -> Result<RawFile, ReviewError> {
    let old = entry.old.map(|file| file.path);
    let new = entry.new.map(|file| file.path);
    let (status, old_path, new_path) = match (entry.status.as_str(), old, new) {
        ("added", _, Some(new)) => (FileStatus::Added, None, Some(new)),
        ("removed", Some(old), _) => (FileStatus::Removed, Some(old), None),
        ("modified", Some(old), Some(new)) => (FileStatus::Modified, Some(old), Some(new)),
        ("renamed", Some(old), Some(new)) => (FileStatus::Renamed, Some(old), Some(new)),
        _ => return Err(ReviewError::Malformed),
    };
    Ok(RawFile {
        status,
        old_path,
        new_path,
        reported: None,
    })
}

#[derive(Deserialize)]
struct PullJson {
    id: Option<u64>,
    title: Option<String>,
    description: Option<String>,
    summary: Option<SummaryJson>,
    state: Option<String>,
    author: Option<AuthorJson>,
    source: EndpointJson,
    destination: EndpointJson,
}

#[derive(Deserialize)]
struct SummaryJson {
    raw: Option<String>,
}

#[derive(Deserialize)]
struct AuthorJson {
    display_name: Option<String>,
}

#[derive(Deserialize)]
struct EndpointJson {
    repository: Option<RepositoryJson>,
    commit: Option<CommitJson>,
}

#[derive(Deserialize)]
struct RepositoryJson {
    full_name: String,
}

#[derive(Deserialize)]
struct CommitJson {
    hash: String,
}

#[derive(Deserialize)]
struct DiffstatPage {
    page: Option<u64>,
    next: Option<String>,
    values: Vec<DiffstatEntry>,
}

#[derive(Deserialize)]
struct DiffstatEntry {
    status: String,
    old: Option<DiffstatFile>,
    new: Option<DiffstatFile>,
}

#[derive(Deserialize)]
struct DiffstatFile {
    path: String,
}

#[derive(Deserialize)]
struct TreePage {
    page: Option<u64>,
    next: Option<String>,
    values: Vec<TreeEntry>,
}

#[derive(Deserialize)]
struct TreeEntry {
    #[serde(rename = "type")]
    kind: String,
    path: String,
}

#[derive(Deserialize)]
struct MetaJson {
    #[serde(rename = "type")]
    kind: String,
    size: Option<u64>,
    attributes: Option<Attributes>,
}

/// The documentation describes `attributes` as a list and its model as one
/// string, so both are read.
#[derive(Deserialize)]
#[serde(untagged)]
enum Attributes {
    One(String),
    Many(Vec<String>),
}

impl Attributes {
    fn into_names(self) -> Vec<String> {
        match self {
            Self::One(name) => vec![name],
            Self::Many(names) => names,
        }
    }
}
