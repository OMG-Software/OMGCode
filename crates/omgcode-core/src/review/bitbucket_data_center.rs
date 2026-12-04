//! The Bitbucket Data Center adapter.
//!
//! Request shapes follow Atlassian's Bitbucket Data Center REST documentation
//! (version 10.5, <https://developer.atlassian.com/server/bitbucket/rest/v1005/>),
//! read from its OpenAPI specification on 2026-12-04, and have not run against
//! a real host (ADR-0145). The REST base is `<base>/rest/api/1.0`, and
//! `{repo}` is `projects/{KEY}/repos/{slug}`:
//!
//! | Fact | Request | Documentation |
//! | --- | --- | --- |
//! | Pull request | `GET {repo}/pull-requests/{id}` | [pull requests](https://developer.atlassian.com/server/bitbucket/rest/v1005/api-group-pull-requests/) |
//! | Base commit | `GET {repo}/pull-requests/{id}/merge-base` | the same group |
//! | Changed files | `GET {repo}/pull-requests/{id}/changes?limit=N&withComments=false` | the same group |
//! | Head tree | `GET {repo}/files?at={commit}&start=N&limit=1000` | [repository](https://developer.atlassian.com/server/bitbucket/rest/v1005/api-group-repository/) |
//! | One file | `GET {repo}/raw/{path}?at={commit}` | the same group |
//!
//! A personal repository is addressed as the project `~{user}`, which the
//! documentation names as the personal project key (`projects/~johnsmith/repos`).
//! The manifest's repository text for it is `~{user}/{slug}`.
//!
//! Choices the documentation does not settle, all unverified:
//!
//! - **Base commit.** The contract names the pull request's merge-base
//!   resource, which the documentation describes as the best common ancestor
//!   of the latest commits of the source and target branches. Atlassian's
//!   issue BSERV-14428 lists release 8.16.0 as the fix; the resource is not in
//!   the 7.21 documentation. An older instance is expected to answer `404`,
//!   and `204` means no common ancestor. Both end the step with
//!   [`MERGE_BASE_CODE`]: the adapter never falls back to the target branch's
//!   tip or to any other commit. Whether the resource reads the pull request's
//!   own refs for a merged or declined pull request is not documented.
//! - **Changes are not paged.** The documentation says the changes resource
//!   "is currently not paged", ignores `start`, and truncates at the request's
//!   limit or an internal maximum, whichever is smaller; that maximum is not
//!   given. The adapter sends one request with the review's limit, and a page
//!   that is not the last (`isLastPage` false) makes the list partial. It never
//!   asks for `nextPageStart`, which would repeat the same page.
//! - **Paths.** A change's `path` and `srcPath` are read as their `toString`
//!   text. For `DELETE` the documentation does not say whether the removed
//!   file is `path` or `srcPath`; the adapter reads `path`.
//! - **Submodules.** A change's `nodeType` is `FILE`, `DIRECTORY`, or
//!   `SUBMODULE`, so a submodule change is told apart without a request, and
//!   its commit is read from `contentId` (head) or `fromContentId` (base) when
//!   that is a full hash. The documentation does not say that the field holds
//!   the submodule's commit. A path that the change list did not name (an
//!   on-demand fetch) is read as a file.
//! - **Symbolic links** are not told apart: no listing, change, or raw answer
//!   documents a link type, so a link's target text is stored as a file.
//! - **Git LFS** files are stored as the pointer text the repository holds.
//! - **Rate limits.** An instance may rate limit and answers `429`; the
//!   documentation names no `Retry-After` or `X-RateLimit-*` header for it.

use std::collections::HashMap;

use serde::Deserialize;

use super::adapter::{
    ChangedList, Commits, Fetched, HostHttp, PullRequestInfo, RawFile, ReviewAdapter, Side,
    TreeListing, valid_commit, valid_repository,
};
use super::error::ReviewError;
use super::model::FileStatus;
use super::url::PullRequestRef;
use crate::review_host::{BodyLimit, RequestRefusal, ReviewHostError, ReviewRequest};

/// The code of a pull request whose merge base the host did not give.
pub const MERGE_BASE_CODE: &str = "review_host_merge_base_unavailable";
const MERGE_BASE_TEXT: &str = "the host gave no merge base for the pull request";

/// The page size asked of the file listing.
const FILES_LIMIT: &str = "1000";
/// The most listing requests one head tree takes; with the page size this
/// bounds the listing at the review's 100,000 entries.
const MAX_TREE_REQUESTS: usize = 100;
/// The longest state text.
const MAX_STATE_BYTES: usize = 32;
/// The media type of a raw file request.
const ANY_MEDIA_TYPE: &str = "*/*";

/// The commits a submodule change names, by path, for each side.
#[derive(Default)]
struct Submodules {
    base: HashMap<String, String>,
    head: HashMap<String, String>,
}

/// The adapter for one pull request.
pub struct BitbucketDataCenterAdapter<'a> {
    http: HostHttp<'a>,
    /// The REST project key: `~{user}` for a personal repository.
    key: String,
    repository: String,
    id: u64,
    submodules: Submodules,
}

impl<'a> BitbucketDataCenterAdapter<'a> {
    /// An adapter for pull request `id` of repository `repository` in project
    /// `project`, or in the personal project of the user `project` when
    /// `personal` is set.
    pub fn new(
        http: HostHttp<'a>,
        project: &str,
        repository: &str,
        personal: bool,
        id: u64,
    ) -> Self {
        Self {
            http,
            key: if personal {
                format!("~{project}")
            } else {
                project.to_owned()
            },
            repository: repository.to_owned(),
            id,
            submodules: Submodules::default(),
        }
    }

    fn target(&self) -> String {
        format!("{}/{}", self.key, self.repository)
    }
}

impl ReviewAdapter for BitbucketDataCenterAdapter<'_> {
    fn pull_request(&mut self) -> Result<PullRequestInfo, ReviewError> {
        let target = self.target();
        split_repository(&target)?;
        let id = self.id.to_string();
        let request = build(
            &[
                "projects",
                &self.key,
                "repos",
                &self.repository,
                "pull-requests",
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
        if let Some(repository) = &pull.to_ref.repository
            && !repository.full_name().eq_ignore_ascii_case(&target)
        {
            return Err(ReviewError::Malformed);
        }
        let source = match &pull.from_ref.repository {
            Some(repository) => {
                let name = repository.full_name();
                split_repository(&name)?;
                if name.eq_ignore_ascii_case(&target) {
                    target.clone()
                } else {
                    name
                }
            }
            // A deleted fork: nothing documents where its commits are kept, so
            // the target is asked, and a version it lacks fails on its own.
            None => target.clone(),
        };
        let head = pull.from_ref.latest_commit.ok_or(ReviewError::Malformed)?;
        if !valid_commit(&head) {
            return Err(ReviewError::Malformed);
        }

        let merge_base = build(
            &[
                "projects",
                &self.key,
                "repos",
                &self.repository,
                "pull-requests",
                &id,
                "merge-base",
            ],
            BodyLimit::Json,
            &[],
            None,
        )?;
        let base = match self.http.get(&merge_base) {
            Ok(response) if response.status() == 204 => {
                return Err(ReviewError::Refused(MERGE_BASE_CODE, MERGE_BASE_TEXT));
            }
            Ok(response) => serde_json::from_slice::<CommitJson>(response.body())
                .map_err(|_| ReviewError::Malformed)?,
            Err(ReviewError::Status(404)) => {
                return Err(ReviewError::Refused(MERGE_BASE_CODE, MERGE_BASE_TEXT));
            }
            Err(error) => return Err(error),
        };
        if !valid_commit(&base.id) {
            return Err(ReviewError::Malformed);
        }
        Ok(PullRequestInfo {
            title: pull.title.unwrap_or_default(),
            description: pull.description.unwrap_or_default(),
            author: pull
                .author
                .and_then(|participant| participant.user)
                .and_then(|user| user.display_name.or(user.name))
                .unwrap_or_default(),
            state: state_text(pull.state)?,
            target_repository: target,
            source_repository: source,
            base_commit: base.id,
            head_commit: head,
            total_files: None,
            diff_refs: None,
        })
    }

    fn changed_files(
        &mut self,
        _info: &PullRequestInfo,
        limit: usize,
    ) -> Result<ChangedList, ReviewError> {
        let id = self.id.to_string();
        let asked = limit.max(1).to_string();
        let request = build(
            &[
                "projects",
                &self.key,
                "repos",
                &self.repository,
                "pull-requests",
                &id,
                "changes",
            ],
            BodyLimit::Json,
            &[("limit", asked.as_str()), ("withComments", "false")],
            None,
        )?;
        let page: ChangesPage = self.http.get_json(&request)?;
        self.submodules = Submodules::default();
        // The resource is not paged: a page that is not the last one is all the
        // host will give.
        let mut list = ChangedList {
            files: Vec::new(),
            more: !page.is_last_page,
        };
        for change in page.values {
            let node = change.node_type.as_deref().unwrap_or("FILE");
            if node == "DIRECTORY" {
                continue;
            }
            if node != "FILE" && node != "SUBMODULE" {
                return Err(ReviewError::Malformed);
            }
            if list.files.len() >= limit {
                list.more = true;
                break;
            }
            let raw = raw_file(&change)?;
            if node == "SUBMODULE" {
                if let Some(path) = &raw.old_path {
                    self.submodules
                        .base
                        .insert(path.clone(), commit_text(change.from_content_id.as_deref()));
                }
                if let Some(path) = &raw.new_path {
                    self.submodules
                        .head
                        .insert(path.clone(), commit_text(change.content_id.as_deref()));
                }
            }
            list.files.push(raw);
        }
        Ok(list)
    }

    fn head_tree(&mut self, commits: &Commits, limit: usize) -> Result<TreeListing, ReviewError> {
        let (key, slug) = split_repository(&commits.source_repository)?;
        let commit = &commits.head_commit;
        if !valid_commit(commit) {
            return Err(ReviewError::Malformed);
        }
        let mut paths: Vec<String> = Vec::new();
        let mut start = 0_u64;
        for _ in 0..MAX_TREE_REQUESTS {
            let first = start.to_string();
            let request = build(
                &["projects", key, "repos", slug, "files"],
                BodyLimit::Json,
                &[
                    ("at", commit.as_str()),
                    ("start", first.as_str()),
                    ("limit", FILES_LIMIT),
                ],
                None,
            )?;
            let page: FilesPage = self.http.get_json(&request)?;
            for path in page.values {
                if paths.len() >= limit {
                    return Ok(TreeListing {
                        paths,
                        complete: false,
                    });
                }
                paths.push(path);
            }
            if page.is_last_page {
                return Ok(TreeListing {
                    paths,
                    complete: true,
                });
            }
            // The next page must start after this one, or the host would repeat
            // a page for ever.
            match page.next_page_start {
                Some(next) if next > start => start = next,
                _ => return Err(ReviewError::Malformed),
            }
        }
        // The request cap came first, so the host lists more.
        Ok(TreeListing {
            paths,
            complete: false,
        })
    }

    fn fetch_version(
        &mut self,
        commits: &Commits,
        side: Side,
        path: &str,
    ) -> Result<Fetched, ReviewError> {
        let (repository, commit) = commits.of(side);
        let (key, slug) = split_repository(repository)?;
        if !valid_commit(commit) {
            return Err(ReviewError::Malformed);
        }
        let submodules = match side {
            Side::Base => &self.submodules.base,
            Side::Head => &self.submodules.head,
        };
        if let Some(commit) = submodules.get(path) {
            return Ok(Fetched::Submodule(commit.clone()));
        }
        let mut segments = vec!["projects", key, "repos", slug, "raw"];
        segments.extend(path.split('/'));
        let request = build(
            &segments,
            BodyLimit::File,
            &[("at", commit)],
            Some(ANY_MEDIA_TYPE),
        )?;
        let response = self.http.get(&request)?;
        if response.exceeds_file_limit() {
            Ok(Fetched::TooLarge)
        } else {
            Ok(Fetched::Bytes(response.into_body()))
        }
    }

    fn requests_sent(&self) -> u32 {
        self.http.sent()
    }
}

/// The pull request that a manifest's target repository names: `KEY/slug`, or
/// `~user/slug` for a personal repository.
///
/// # Errors
///
/// [`ReviewError::Malformed`] when `target_repository` is neither.
pub fn pull_request_ref(target_repository: &str, id: u64) -> Result<PullRequestRef, ReviewError> {
    let (key, repository) = split_repository(target_repository)?;
    let (project, personal) = match key.strip_prefix('~') {
        Some(user) => (user, true),
        None => (key, false),
    };
    Ok(PullRequestRef::BitbucketDataCenter {
        project: project.to_owned(),
        repository: repository.to_owned(),
        personal,
        id,
    })
}

/// `KEY/slug` or `~user/slug`, each part 1 to 100 bytes of letters, digits, `.`,
/// `_`, and `-`, and neither `.` nor `..`. The key is returned as written,
/// with its `~`.
fn split_repository(text: &str) -> Result<(&str, &str), ReviewError> {
    let (key, slug) = text.split_once('/').ok_or(ReviewError::Malformed)?;
    let owner = key.strip_prefix('~').unwrap_or(key);
    if !valid_repository(&format!("{owner}/{slug}")) {
        return Err(ReviewError::Malformed);
    }
    Ok((key, slug))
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

/// A submodule's commit as a change gave it: a full hash, or no text.
fn commit_text(content_id: Option<&str>) -> String {
    content_id
        .filter(|id| valid_commit(id))
        .map(str::to_owned)
        .unwrap_or_default()
}

fn raw_file(change: &ChangeJson) -> Result<RawFile, ReviewError> {
    let path = change
        .path
        .as_ref()
        .map(|path| path.text.clone())
        .ok_or(ReviewError::Malformed)?;
    let source = change.src_path.as_ref().map(|path| path.text.clone());
    let (status, old_path, new_path) = match change.kind.as_str() {
        "ADD" => (FileStatus::Added, None, Some(path)),
        "DELETE" => (FileStatus::Removed, Some(path), None),
        "MODIFY" => (FileStatus::Modified, Some(path.clone()), Some(path)),
        "MOVE" => (
            FileStatus::Renamed,
            Some(source.ok_or(ReviewError::Malformed)?),
            Some(path),
        ),
        "COPY" => (
            FileStatus::Copied,
            Some(source.ok_or(ReviewError::Malformed)?),
            Some(path),
        ),
        // `UNKNOWN`, and any type the documentation does not list.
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
#[serde(rename_all = "camelCase")]
struct PullJson {
    id: Option<u64>,
    title: Option<String>,
    description: Option<String>,
    state: Option<String>,
    author: Option<ParticipantJson>,
    from_ref: RefJson,
    to_ref: RefJson,
}

#[derive(Deserialize)]
struct ParticipantJson {
    user: Option<UserJson>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UserJson {
    display_name: Option<String>,
    name: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RefJson {
    latest_commit: Option<String>,
    repository: Option<RepositoryJson>,
}

#[derive(Deserialize)]
struct RepositoryJson {
    slug: String,
    project: ProjectJson,
}

impl RepositoryJson {
    fn full_name(&self) -> String {
        format!("{}/{}", self.project.key, self.slug)
    }
}

#[derive(Deserialize)]
struct ProjectJson {
    key: String,
}

#[derive(Deserialize)]
struct CommitJson {
    id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChangesPage {
    values: Vec<ChangeJson>,
    is_last_page: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChangeJson {
    path: Option<PathJson>,
    src_path: Option<PathJson>,
    #[serde(rename = "type")]
    kind: String,
    node_type: Option<String>,
    content_id: Option<String>,
    from_content_id: Option<String>,
}

#[derive(Deserialize)]
struct PathJson {
    #[serde(rename = "toString")]
    text: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FilesPage {
    values: Vec<String>,
    is_last_page: bool,
    next_page_start: Option<u64>,
}
