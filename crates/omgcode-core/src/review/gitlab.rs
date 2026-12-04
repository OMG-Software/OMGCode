//! The GitLab and self-managed GitLab adapter.
//!
//! Request shapes follow GitLab's REST documentation, read on 2026-12-04 from
//! the `doc/` folder of GitLab's `master` branch, and have not run against a
//! real host (ADR-0145). A project is named by its URL-encoded path, which the
//! request builder sends as one segment (`group%2Fsub%2Fproject`), as the
//! documentation asks:
//!
//! | Fact | Request | Documentation |
//! | --- | --- | --- |
//! | Merge request | `GET projects/{path}/merge_requests/{iid}` | <https://docs.gitlab.com/api/merge_requests/#retrieve-a-merge-request> |
//! | Source project (a fork, or the target when `references.full` is missing) | `GET projects/{id}` | <https://docs.gitlab.com/api/projects/#retrieve-a-project> |
//! | Changed files | `GET projects/{path}/merge_requests/{iid}/diffs?per_page=20&page=N` | <https://docs.gitlab.com/api/merge_requests/#list-merge-request-diffs> |
//! | Head tree | `GET projects/{path}/repository/tree?recursive=true&ref={commit}&per_page=100&pagination=keyset`, then `page_token=T` or `page=N` | <https://docs.gitlab.com/api/repositories/#list-all-repository-trees-in-a-project> |
//! | One file | `GET projects/{path}/repository/files/{file path}/raw?ref={commit}` | <https://docs.gitlab.com/api/repository_files/#retrieve-a-raw-file-from-a-repository> |
//!
//! Encoding and paging: <https://docs.gitlab.com/api/rest/#namespaced-paths>,
//! <https://docs.gitlab.com/api/rest/#pagination>.
//!
//! Choices the documentation settles:
//!
//! - The `changes` endpoint is deprecated since GitLab 15.7 and scheduled for
//!   removal in API v5, and the deprecation names `diffs` as its replacement,
//!   so the changed files come from `diffs`. It sends each file's `old_path`,
//!   `new_path`, `a_mode`, `b_mode`, `new_file`, `renamed_file`, and
//!   `deleted_file`. The documentation does not say which release added it;
//!   a host without it answers 404 and the review fails with
//!   `review_host_not_found` (unverified for hosts older than 15.7).
//! - A `diffs` page carries each file's patch, which the adapter never uses
//!   and the client reads under its 8 MiB limit. A page therefore holds 20
//!   files, GitLab's default, not 100. The documented patch limit is 200 KB
//!   (500 KB at most) and is called the size of "the entire diff", which does
//!   not say whether it is per file or per merge request; at 20 files a page
//!   stays below the client's limit unless an administrator raised it.
//! - The documentation recommends keyset pagination for large collections and
//!   offers it for the repository tree (GitLab 17.1 and later). The adapter
//!   asks for it. A host that ignores `pagination=keyset` answers with offset
//!   pages, and the adapter follows those by page number.
//! - GitLab sends a `Link` header with `rel="next"` for the next page, and the
//!   client keeps it. A host-supplied URL is never requested: only the page
//!   token or number is read out of it, and the request is rebuilt from the
//!   adapter's own segments. The client drops a `Link` header over 1,024
//!   bytes. Without a header, a full page of the file list is followed by
//!   another request, and a full page of the tree ends the listing as
//!   incomplete, because it cannot name the next page.
//!
//! What the documentation does not settle is marked **unverified** in the
//! comments below.

use std::collections::HashMap;

use serde::Deserialize;
use serde_json::Value;

use super::adapter::{
    BlobBytes, ChangedList, Commits, Fetched, HostHttp, PullRequestInfo, RawFile, ReviewAdapter,
    Side, TreeListing, valid_commit,
};
use super::error::ReviewError;
use super::model::{DiffRefs, FileStatus, ReportedPaths};
use super::url::{MAX_PROJECT_PATH_BYTES, MAX_PROJECT_SEGMENTS, MAX_SEGMENT_BYTES};
use crate::review_host::{BodyLimit, RequestRefusal, ReviewHostError, ReviewRequest};

/// The changed files one `diffs` page asks for.
const FILES_PER_PAGE: usize = 20;
/// The most `diffs` pages one fetch reads: with the page size, a list of 1,000
/// files and the one more that shows whether the host has more.
const MAX_FILE_PAGES: usize = 60;
/// The tree entries one page asks for, GitLab's maximum.
const TREE_PER_PAGE: usize = 100;
/// The most tree pages one fetch reads: 25,000 entries, which is more paths
/// than the 1 MiB `pr/tree.txt` holds for the paths of a typical repository.
const MAX_TREE_PAGES: usize = 250;
/// The most bytes a link's target may take.
const MAX_LINK_BYTES: usize = 4096;
/// The longest page token or number read out of a `Link` header.
const MAX_CURSOR_BYTES: usize = 128;
/// The most changes GitLab counts: above it `changes_count` is the string
/// `"1000+"`.
const CHANGES_COUNT_CAP: usize = 1_000;

/// The mode GitLab gives a symbolic link.
const MODE_LINK: &str = "120000";
/// The mode GitLab gives a submodule.
const MODE_SUBMODULE: &str = "160000";

/// Whether `text` is a plausible GitLab project path: 2 to 20 segments that
/// are 1 to 255 bytes of letters, digits, `.`, `_`, and `-`, and neither `.`
/// nor `..`, in at most 1,024 bytes.
///
/// GitLab's own rules are stricter (a segment cannot start with `-`), and the
/// address parser accepts any text that has no separator or control
/// character; this is the shape the adapter sends and records.
pub fn valid_project_path(text: &str) -> bool {
    let segments: Vec<&str> = text.split('/').collect();
    text.len() <= MAX_PROJECT_PATH_BYTES
        && (2..=MAX_PROJECT_SEGMENTS).contains(&segments.len())
        && segments.iter().all(|segment| {
            (1..=MAX_SEGMENT_BYTES).contains(&segment.len())
                && *segment != "."
                && *segment != ".."
                && segment
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
        })
}

/// What the adapter learned about an entry that is not a regular file.
#[derive(Clone, Debug, Eq, PartialEq)]
enum Known {
    /// A symbolic link.
    Link,
    /// A submodule, with its commit when the host told it.
    Submodule(Option<String>),
}

/// Where the next page of a tree listing starts.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum Cursor {
    /// A keyset page token.
    Token(String),
    /// An offset page number.
    Page(u32),
}

/// What follows a page of a tree listing.
enum Next {
    /// The host said this was the last page.
    Done,
    /// Another page, which the adapter requests itself.
    Follow(Cursor),
    /// There is another page, but nothing safe to request it with.
    Stuck,
}

/// The adapter for one merge request.
pub struct GitLabAdapter<'a> {
    http: HostHttp<'a>,
    project_path: String,
    iid: u64,
    /// Whether `changes_count` said `"N+"`: the host counts more changes than
    /// it will list.
    changes_capped: bool,
    /// The links and submodules the diffs and the tree named, by commit and
    /// path. The raw endpoint gives the bytes of a link's target as if it were
    /// a file, and says nothing of a submodule.
    known: HashMap<(String, String), Known>,
}

impl<'a> GitLabAdapter<'a> {
    /// An adapter for merge request `iid` of the project at `project_path`
    /// (`group/subgroup/project`).
    pub fn new(http: HostHttp<'a>, project_path: &str, iid: u64) -> Self {
        Self {
            http,
            project_path: project_path.to_owned(),
            iid,
            changes_capped: false,
            known: HashMap::new(),
        }
    }

    fn request(segments: &[&str], limit: BodyLimit) -> Result<ReviewRequest, ReviewError> {
        ReviewRequest::get(segments, limit).map_err(refused)
    }

    fn with_pairs(
        mut request: ReviewRequest,
        pairs: &[(&str, &str)],
    ) -> Result<ReviewRequest, ReviewError> {
        for (key, value) in pairs {
            request = request.with_query(key, value).map_err(refused)?;
        }
        Ok(request)
    }

    /// The path of the project with this identifier, as the host names it.
    fn project_path_of(&mut self, id: u64) -> Result<String, ReviewError> {
        let id_text = id.to_string();
        let request = Self::request(&["projects", &id_text], BodyLimit::Json)?;
        let project: ProjectJson = self.http.get_json(&request)?;
        if project.id.is_some_and(|reported| reported != id)
            || !valid_project_path(&project.path_with_namespace)
        {
            return Err(ReviewError::Malformed);
        }
        Ok(project.path_with_namespace)
    }

    /// Record a link or a submodule that a mode names. The documentation calls
    /// `a_mode` and `b_mode` the file mode; Git's `120000` and `160000` are
    /// assumed (unverified).
    fn learn(
        &mut self,
        commit: &str,
        path: &str,
        mode: Option<&str>,
        diff: Option<&str>,
        tag: char,
    ) {
        let known = match mode {
            Some(MODE_LINK) => Known::Link,
            Some(MODE_SUBMODULE) => {
                Known::Submodule(diff.and_then(|text| subproject_commit(text, tag)))
            }
            _ => return,
        };
        self.known
            .insert((commit.to_owned(), path.to_owned()), known);
    }

    /// One entry of the `diffs` list as a changed file, and what its modes say.
    fn map_file(
        &mut self,
        entry: &DiffJson,
        info: &PullRequestInfo,
    ) -> Result<RawFile, ReviewError> {
        let old = entry.old_path.clone();
        let new = entry.new_path.clone();
        let (status, old_path, new_path) =
            match (entry.new_file, entry.renamed_file, entry.deleted_file) {
                (true, false, false) => (
                    FileStatus::Added,
                    None,
                    Some(new.ok_or(ReviewError::Malformed)?),
                ),
                (false, false, true) => (
                    FileStatus::Removed,
                    Some(old.ok_or(ReviewError::Malformed)?),
                    None,
                ),
                (false, renamed, false) => {
                    let status = if renamed {
                        FileStatus::Renamed
                    } else if mode_only(entry) {
                        FileStatus::ModeChanged
                    } else {
                        FileStatus::Modified
                    };
                    (
                        status,
                        Some(old.ok_or(ReviewError::Malformed)?),
                        Some(new.ok_or(ReviewError::Malformed)?),
                    )
                }
                _ => return Err(ReviewError::Malformed),
            };
        let diff = entry.diff.as_deref();
        if let Some(path) = old_path.as_deref().filter(|_| status.has_base()) {
            self.learn(&info.base_commit, path, entry.a_mode.as_deref(), diff, '-');
        }
        if let Some(path) = new_path.as_deref().filter(|_| status.has_head()) {
            self.learn(&info.head_commit, path, entry.b_mode.as_deref(), diff, '+');
        }
        Ok(RawFile {
            status,
            old_path,
            new_path,
            // GitLab's posting call takes both paths for every file, so the
            // pair is kept exactly as the host sent it.
            reported: Some(ReportedPaths {
                old_path: entry.old_path.clone(),
                new_path: entry.new_path.clone(),
            }),
        })
    }

    /// The bytes of one path at one commit.
    fn raw(&mut self, project: &str, commit: &str, path: &str) -> Result<BlobBytes, ReviewError> {
        let request = Self::request(
            &["projects", project, "repository", "files", path, "raw"],
            BodyLimit::File,
        )?
        .with_accept("*/*")
        .map_err(refused)?
        .with_query("ref", commit)
        .map_err(refused)?;
        let response = self.http.get(&request)?;
        if response.exceeds_file_limit() {
            return Ok(BlobBytes::TooLarge);
        }
        Ok(BlobBytes::Bytes(response.into_body()))
    }
}

impl ReviewAdapter for GitLabAdapter<'_> {
    fn pull_request(&mut self) -> Result<PullRequestInfo, ReviewError> {
        if !valid_project_path(&self.project_path) {
            return Err(ReviewError::Malformed);
        }
        let iid = self.iid.to_string();
        let request = Self::request(
            &["projects", &self.project_path, "merge_requests", &iid],
            BodyLimit::Json,
        )?;
        let merge_request: MergeRequestJson = self.http.get_json(&request)?;
        if merge_request
            .iid
            .is_some_and(|reported| reported != self.iid)
        {
            return Err(ReviewError::Malformed);
        }
        // `diff_refs` is empty until GitLab has computed the diff of a new
        // merge request, and a review cannot start without it.
        let refs = merge_request.diff_refs.ok_or(ReviewError::Malformed)?;
        let refs = DiffRefs {
            base_sha: refs.base_sha.ok_or(ReviewError::Malformed)?,
            start_sha: refs.start_sha.ok_or(ReviewError::Malformed)?,
            head_sha: refs.head_sha.ok_or(ReviewError::Malformed)?,
        };
        if ![&refs.base_sha, &refs.start_sha, &refs.head_sha]
            .into_iter()
            .all(|sha| valid_commit(sha))
        {
            return Err(ReviewError::Malformed);
        }

        // The address named the project; a host that answers with another one
        // is not the merge request the operator typed. The merge request says
        // its own project path in `references.full`; when it does not, the
        // project is read.
        let reported_target = match merge_request
            .references
            .and_then(|references| references.full)
        {
            Some(full) => full
                .rsplit_once('!')
                .filter(|(_, number)| *number == iid)
                .map(|(path, _)| path.to_owned())
                .ok_or(ReviewError::Malformed)?,
            None => self.project_path_of(merge_request.target_project_id)?,
        };
        if !valid_project_path(&reported_target)
            || !reported_target.eq_ignore_ascii_case(&self.project_path)
        {
            return Err(ReviewError::Malformed);
        }
        let target = self.project_path.clone();
        let source = match merge_request.source_project_id {
            Some(id) if id != merge_request.target_project_id => match self.project_path_of(id) {
                Ok(path) => path,
                // A deleted or unreadable fork: its commits stay reachable
                // through the target (unverified).
                Err(ReviewError::Status(404)) => target.clone(),
                Err(error) => return Err(error),
            },
            // No source project: GitLab clears it when the fork is deleted.
            _ => target.clone(),
        };

        let (total_files, capped) = count_of(merge_request.changes_count.as_ref());
        self.changes_capped = capped;
        let state = match merge_request.state.as_deref() {
            Some("opened") => "open".to_owned(),
            Some(other) => other.to_owned(),
            None => String::new(),
        };
        Ok(PullRequestInfo {
            title: merge_request.title.unwrap_or_default(),
            description: merge_request.description.unwrap_or_default(),
            author: merge_request
                .author
                .and_then(|user| user.username.or(user.name))
                .unwrap_or_default(),
            state,
            target_repository: target,
            source_repository: source,
            base_commit: refs.base_sha.clone(),
            head_commit: refs.head_sha.clone(),
            total_files,
            diff_refs: Some(refs),
        })
    }

    fn changed_files(
        &mut self,
        info: &PullRequestInfo,
        limit: usize,
    ) -> Result<ChangedList, ReviewError> {
        let iid = self.iid.to_string();
        let per_page = FILES_PER_PAGE.to_string();
        let mut list = ChangedList::default();
        for page in 1..=MAX_FILE_PAGES {
            let request = Self::with_pairs(
                Self::request(
                    &[
                        "projects",
                        &self.project_path,
                        "merge_requests",
                        &iid,
                        "diffs",
                    ],
                    BodyLimit::Json,
                )?,
                &[("per_page", &per_page), ("page", &page.to_string())],
            )?;
            let response = self.http.get(&request)?;
            let files: Vec<DiffJson> =
                serde_json::from_slice(response.body()).map_err(|_| ReviewError::Malformed)?;
            // The header says whether another page follows; without it, a
            // full page does.
            let more_pages = match response.header("link") {
                Some(header) => next_link(header).is_some(),
                None => files.len() >= FILES_PER_PAGE,
            };
            let empty = files.is_empty();
            for file in &files {
                if list.files.len() >= limit {
                    list.more = true;
                    return Ok(list);
                }
                list.files.push(self.map_file(file, info)?);
            }
            if empty || !more_pages {
                // The host counts more changes than it lists.
                list.more = self.changes_capped && list.files.len() <= CHANGES_COUNT_CAP;
                return Ok(list);
            }
        }
        // Every page said another follows.
        list.more = true;
        Ok(list)
    }

    fn head_tree(&mut self, commits: &Commits, limit: usize) -> Result<TreeListing, ReviewError> {
        let (project, commit) = (&commits.source_repository, &commits.head_commit);
        if !valid_project_path(project) || !valid_commit(commit) {
            return Err(ReviewError::Malformed);
        }
        let per_page = TREE_PER_PAGE.to_string();
        let mut listing = TreeListing::default();
        // The documentation names a branch or a tag for `ref`; a full commit
        // name is assumed to work (unverified).
        let mut cursor: Option<Cursor> = None;
        for _ in 0..MAX_TREE_PAGES {
            let mut request = Self::with_pairs(
                Self::request(
                    &["projects", project, "repository", "tree"],
                    BodyLimit::Json,
                )?,
                &[
                    ("recursive", "true"),
                    ("ref", commit),
                    ("per_page", &per_page),
                    ("pagination", "keyset"),
                ],
            )?;
            match &cursor {
                Some(Cursor::Token(token)) => {
                    request = request.with_query("page_token", token).map_err(refused)?;
                }
                Some(Cursor::Page(number)) => {
                    request = request
                        .with_query("page", &number.to_string())
                        .map_err(refused)?;
                }
                None => {}
            }
            let response = self.http.get(&request)?;
            let items: Vec<TreeItem> =
                serde_json::from_slice(response.body()).map_err(|_| ReviewError::Malformed)?;
            let next = match response.header("link") {
                Some(header) => match next_link(header) {
                    None => Next::Done,
                    Some(url) => match cursor_of(url) {
                        Some(next) if cursor.as_ref() != Some(&next) => Next::Follow(next),
                        _ => Next::Stuck,
                    },
                },
                // No header: the host is at its end, or the client dropped a
                // header over its limit, and a full page cannot tell which.
                None if items.len() >= TREE_PER_PAGE => Next::Stuck,
                None => Next::Done,
            };
            for item in items {
                let known = match (item.kind.as_str(), item.mode.as_deref()) {
                    ("blob", Some(MODE_LINK)) => Some(Known::Link),
                    ("blob", _) => None,
                    // A submodule is a `commit` entry whose object name is its
                    // commit (unverified: the documentation shows only `tree`
                    // and `blob` entries).
                    ("commit", _) => {
                        if !valid_commit(&item.id) {
                            return Err(ReviewError::Malformed);
                        }
                        Some(Known::Submodule(Some(item.id.clone())))
                    }
                    _ => continue,
                };
                if listing.paths.len() >= limit {
                    return Ok(listing);
                }
                if let Some(known) = known {
                    self.known
                        .insert((commit.clone(), item.path.clone()), known);
                }
                listing.paths.push(item.path);
            }
            match next {
                Next::Done => {
                    listing.complete = true;
                    return Ok(listing);
                }
                Next::Stuck => return Ok(listing),
                Next::Follow(next) => cursor = Some(next),
            }
        }
        Ok(listing)
    }

    fn fetch_version(
        &mut self,
        commits: &Commits,
        side: Side,
        path: &str,
    ) -> Result<Fetched, ReviewError> {
        let (project, commit) = commits.of(side);
        if !valid_project_path(project) || !valid_commit(commit) {
            return Err(ReviewError::Malformed);
        }
        let (project, commit) = (project.to_owned(), commit.to_owned());
        let known = self.known.get(&(commit.clone(), path.to_owned())).cloned();
        if let Some(Known::Submodule(found)) = known {
            // The raw endpoint has no answer for a submodule. The commit comes
            // from the tree or the diff, and is empty when neither gave it.
            return Ok(Fetched::Submodule(found.unwrap_or_default()));
        }
        match self.raw(&project, &commit, path)? {
            BlobBytes::TooLarge => Ok(Fetched::TooLarge),
            BlobBytes::Bytes(bytes) => {
                if known != Some(Known::Link) {
                    return Ok(Fetched::Bytes(bytes));
                }
                // The raw content of a link is assumed to be its target
                // (unverified).
                if bytes.len() > MAX_LINK_BYTES {
                    return Ok(Fetched::TooLarge);
                }
                Ok(Fetched::Link(String::from_utf8_lossy(&bytes).into_owned()))
            }
        }
    }

    fn requests_sent(&self) -> u32 {
        self.http.sent()
    }
}

fn refused(refusal: RequestRefusal) -> ReviewError {
    ReviewError::Host(ReviewHostError::Request(refusal))
}

/// A file whose mode changed and nothing else: the modes differ and the patch
/// is empty, which a collapsed or too-large diff also is (unverified).
fn mode_only(entry: &DiffJson) -> bool {
    matches!(
        (entry.a_mode.as_deref(), entry.b_mode.as_deref()),
        (Some(old), Some(new)) if old != new
    ) && entry.diff.as_deref() == Some("")
        && entry.collapsed != Some(true)
        && entry.too_large != Some(true)
}

/// The commit a submodule's patch names: the line `-Subproject commit <sha>`
/// for the base, `+Subproject commit <sha>` for the head.
pub(super) fn subproject_commit(diff: &str, tag: char) -> Option<String> {
    let prefix = format!("{tag}Subproject commit ");
    diff.lines()
        .find_map(|line| line.strip_prefix(prefix.as_str()))
        .map(str::trim)
        .filter(|commit| valid_commit(commit))
        .map(str::to_owned)
}

/// The number of changed files `changes_count` gives, and whether it said the
/// host counts more. GitLab documents a string: digits, `"1000+"` for a merge
/// request over the cap, and nothing yet for a new one.
pub(super) fn count_of(value: Option<&Value>) -> (Option<u32>, bool) {
    match value {
        Some(Value::String(text)) => {
            let text = text.trim();
            let digits = |part: &str| {
                !part.is_empty()
                    && part.len() <= 9
                    && part.bytes().all(|byte| byte.is_ascii_digit())
            };
            if let Some(stem) = text.strip_suffix('+') {
                (None, digits(stem))
            } else if digits(text) {
                (text.parse().ok(), false)
            } else {
                (None, false)
            }
        }
        Some(Value::Number(number)) => (
            number.as_u64().and_then(|count| u32::try_from(count).ok()),
            false,
        ),
        _ => (None, false),
    }
}

/// The target of the `Link` entry whose `rel` is `next`. The text is data: the
/// adapter reads a page token or number out of it and never requests it.
pub(super) fn next_link(header: &str) -> Option<&str> {
    let mut rest = header;
    while let Some(start) = rest.find('<') {
        let after = rest.get(start + 1..)?;
        let end = after.find('>')?;
        let (url, tail) = (after.get(..end)?, after.get(end + 1..)?);
        let params_end = tail.find('<').unwrap_or(tail.len());
        // The comma that ends the entry is not part of its last parameter.
        let params = tail.get(..params_end)?.trim().trim_end_matches(',');
        if params.split(';').any(|param| {
            param.split_once('=').is_some_and(|(name, value)| {
                name.trim().eq_ignore_ascii_case("rel")
                    && value
                        .trim()
                        .trim_matches('"')
                        .split_whitespace()
                        .any(|rel| rel.eq_ignore_ascii_case("next"))
            })
        }) {
            return Some(url);
        }
        rest = tail.get(params_end..)?;
    }
    None
}

/// The page token or number a `next` link carries. A token is 1 to 128 bytes of
/// letters, digits, `-`, and `_`; a number is 1 to 6 digits and not zero.
/// Anything else, including an escape, is no cursor.
pub(super) fn cursor_of(url: &str) -> Option<Cursor> {
    let query = url.split_once('?')?.1.split('#').next()?;
    let (mut token, mut page) = (None, None);
    for pair in query.split('&') {
        match pair.split_once('=') {
            Some(("page_token", value)) => token = Some(value),
            Some(("page", value)) => page = Some(value),
            _ => {}
        }
    }
    if let Some(token) = token {
        let plain = (1..=MAX_CURSOR_BYTES).contains(&token.len())
            && token
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'));
        return plain.then(|| Cursor::Token(token.to_owned()));
    }
    let page = page?;
    let plain = (1..=6).contains(&page.len()) && page.bytes().all(|byte| byte.is_ascii_digit());
    plain
        .then(|| page.parse::<u32>().ok())
        .flatten()
        .filter(|number| *number > 0)
        .map(Cursor::Page)
}

#[derive(Deserialize)]
struct MergeRequestJson {
    iid: Option<u64>,
    title: Option<String>,
    description: Option<String>,
    state: Option<String>,
    author: Option<UserJson>,
    source_project_id: Option<u64>,
    target_project_id: u64,
    diff_refs: Option<DiffRefsJson>,
    /// A string on GitLab; read as any JSON value.
    changes_count: Option<Value>,
    references: Option<ReferencesJson>,
}

#[derive(Deserialize)]
struct UserJson {
    username: Option<String>,
    name: Option<String>,
}

#[derive(Deserialize)]
struct DiffRefsJson {
    base_sha: Option<String>,
    start_sha: Option<String>,
    head_sha: Option<String>,
}

#[derive(Deserialize)]
struct ReferencesJson {
    full: Option<String>,
}

#[derive(Deserialize)]
struct ProjectJson {
    id: Option<u64>,
    path_with_namespace: String,
}

#[derive(Deserialize)]
struct DiffJson {
    old_path: Option<String>,
    new_path: Option<String>,
    a_mode: Option<String>,
    b_mode: Option<String>,
    diff: Option<String>,
    collapsed: Option<bool>,
    too_large: Option<bool>,
    new_file: bool,
    renamed_file: bool,
    deleted_file: bool,
}

#[derive(Deserialize)]
struct TreeItem {
    id: String,
    path: String,
    #[serde(rename = "type")]
    kind: String,
    mode: Option<String>,
}
