//! The Azure DevOps Services and Azure DevOps Server adapter.
//!
//! Request shapes follow Microsoft's REST reference, version 7.1, and have not
//! run against a real host (ADR-0145). Every path below is relative to the
//! host's REST base (`https://dev.azure.com/<organization>` for Services, the
//! operator's base URL up to the collection for Server), and the client adds
//! `api-version=7.1` to each request. Both kinds take the same requests: the
//! reference documents no difference between them. The contract records that
//! Server serves `api-version=7.1` from release 2022.1; Microsoft's
//! versioning page lists Server 2022 only up to 7.0.
//!
//! | Fact | Request | Documentation |
//! | --- | --- | --- |
//! | Pull request | `GET {project}/_apis/git/repositories/{repository}/pullrequests/{id}` | [get pull request](https://learn.microsoft.com/en-us/rest/api/azure/devops/git/pull-requests/get-pull-request?view=azure-devops-rest-7.1) |
//! | Merge base and head | `GET .../pullRequests/{id}/iterations`, the highest `id`: `commonRefCommit` and `sourceRefCommit` | [list iterations](https://learn.microsoft.com/en-us/rest/api/azure/devops/git/pull-request-iterations/list?view=azure-devops-rest-7.1) |
//! | Changed files | `GET .../pullRequests/{id}/iterations/{iteration}/changes?$top=500&$skip=N&$compareTo=0` | [iteration changes](https://learn.microsoft.com/en-us/rest/api/azure/devops/git/pull-request-iteration-changes/get?view=azure-devops-rest-7.1) |
//! | Head tree | `GET {project}/_apis/git/repositories/{repository}/items?scopePath=/&recursionLevel=Full&versionDescriptor.version={commit}&versionDescriptor.versionType=commit` | [list items](https://learn.microsoft.com/en-us/rest/api/azure/devops/git/items/list?view=azure-devops-rest-7.1) |
//! | One file | `GET {project}/_apis/git/repositories/{repository}/items?path=/{path}&versionDescriptor.version={commit}&versionDescriptor.versionType=commit&download=true`, `Accept: application/octet-stream` | [get item](https://learn.microsoft.com/en-us/rest/api/azure/devops/git/items/get?view=azure-devops-rest-7.1) |
//! | Rate limits | `429` with `Retry-After`; see below | [rate limits](https://learn.microsoft.com/en-us/azure/devops/integrate/concepts/rate-limits?view=azure-devops) |
//!
//! # Choices the documentation settles
//!
//! - **Base commit.** The iteration changes resource compares an iteration
//!   with `$compareTo=0`, which "indicates the comparison is made against the
//!   common commit between the source and target branches"; an iteration
//!   names that commit as `commonRefCommit`. The adapter takes `commonRefCommit`
//!   and `sourceRefCommit` from one iteration, the highest `id`, and lists the
//!   changes of that same iteration, so the base, the head, and the file list
//!   describe one state of the pull request. The pull request's own
//!   `lastMergeSourceCommit` is not used: it is the head at the last merge
//!   attempt, which can lag behind the latest iteration.
//! - **Paths.** A change entry's `item.path` and a tree entry's `path` start
//!   with `/`. The adapter removes that one slash, so a stored path is
//!   repository-relative, and adds it back to build a request.
//! - **Folders.** An entry with `isFolder: true` (or `gitObjectType: tree`) is
//!   no file and is left out of the change list and the tree.
//! - **Forks.** `forkSource.repository` names the repository that holds the
//!   head commit, by its `project.name` and `name`. The target repository is
//!   `repository`. A fork is a different repository, so the head side is read
//!   from it.
//!
//! # What the documentation does not settle
//!
//! Each of these is an assumption, listed in ADR-0145 as unverified:
//!
//! - Whether the pull request resource accepts the repository's name in place
//!   of its id. The get-pull-request page says "repository ID"; the iterations
//!   and items pages say "ID or name", and the address names a repository.
//! - Which `changeType` values a Git pull request iteration lists. The enum
//!   has fourteen values, most of them from Team Foundation version control.
//!   The adapter knows `add`, `edit`, `delete`, `rename`, `undelete`,
//!   `sourceRename`, `targetRename`, and the modifier `encoding`; any other
//!   text is a malformed response.
//! - That a rename is listed once, at its new path, with `originalPath` set,
//!   and that an entry with `sourceRename` (the old path) may be left out.
//! - That `undelete` means the file is new relative to the merge base.
//! - That a query key that starts with `$` (`$top`) reaches the host as
//!   `%24top`, which the client's form encoding makes of it.
//! - That `download=true` with `Accept: application/octet-stream` returns the
//!   file's bytes and not its metadata, and what the host answers for a
//!   folder, a link, or a submodule. The adapter refuses an answer that is
//!   JSON metadata or a zip.
//! - That the items list holds the whole tree in one answer. The reference
//!   shows no paging and no limit. An answer over the client's 8 MiB JSON
//!   limit gives an empty, incomplete listing.
//! - That an invalid or expired token is answered `203` with a sign-in page,
//!   as community reports say, and not `401`. A `203` is reported as
//!   `review_host_unauthorized`, because its HTML must never become a file.
//! - Whether `isSymLink` is set on a symbolic link's tree entry, and whether
//!   the entry's bytes are the link's target. Without the flag a link is
//!   fetched as a file whose text is its target.
//! - Whether the pull request, a fork's `repository.project`, and a deleted
//!   fork's `forkSource.repository` have the shape described here.
//!
//! # Rate limits
//!
//! Azure DevOps Services delays a user's requests by up to 30 seconds when its
//! consumption is high, and answers `429` when it blocks them. A `429` is
//! retried by the request sender after its `Retry-After`. The same page says
//! `Retry-After` and `X-RateLimit-*` are also sent with a `200` before delays
//! start; the sender ignores a header on a success, so the adapter does not
//! slow down ahead of a delay. The page describes these limits for Services
//! only; whether Server limits or delays requests is not documented.

use std::collections::HashMap;

use serde::Deserialize;
use serde::de::DeserializeOwned;

use super::adapter::{
    BlobBytes, ChangedList, Commits, Fetched, HostHttp, PullRequestInfo, RawFile, ReviewAdapter,
    Side, TreeListing, valid_commit,
};
use super::error::ReviewError;
use super::model::FileStatus;
use super::url::MAX_SEGMENT_BYTES;
use crate::review_host::{
    BodyLimit, RequestRefusal, ReviewHostError, ReviewRequest, ReviewResponse,
};

/// The most change entries one request asks for. The reference allows 2,000.
const CHANGES_PER_PAGE: usize = 500;
/// The most pages of changes one fetch reads, folders included. With the page
/// size this bounds the list at 5,000 entries and 10 requests.
const MAX_CHANGE_PAGES: usize = 10;
/// The media type that asks for a file's bytes and not its metadata.
const OCTET_STREAM: &str = "application/octet-stream";
/// The most bytes a link's target may take.
const MAX_LINK_BYTES: usize = 4096;
/// The most bytes of a `changeType` text that are read.
const MAX_CHANGE_TYPE_BYTES: usize = 128;
/// The UTF-8 byte order mark that a response may start with.
const BYTE_ORDER_MARK: &[u8] = b"\xEF\xBB\xBF";

/// Whether `text` is a project or repository name the adapter sends: 1 to 255
/// bytes, not `.` or `..`, with no `/`, backslash, control character,
/// bidirectional override or isolate, or line or paragraph separator. This is
/// the rule the address parser applies to a decoded segment, so a name that
/// survived parsing is accepted here.
fn valid_name(text: &str) -> bool {
    let unsafe_character = |character: char| {
        matches!(character, '/' | '\\')
            || character.is_control()
            || matches!(
                character,
                '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{2028}' | '\u{2029}'
            )
    };
    !text.is_empty()
        && text.len() <= MAX_SEGMENT_BYTES
        && text != "."
        && text != ".."
        && !text.chars().any(unsafe_character)
}

/// Whether `text` is `<project>/<repository>`, the form this adapter records
/// for a repository, with two valid names.
pub fn valid_repository(text: &str) -> bool {
    text.split_once('/')
        .is_some_and(|(project, repository)| valid_name(project) && valid_name(repository))
}

/// Whether two names are the same repository or project: Azure DevOps ignores
/// case in both.
fn same_name(left: &str, right: &str) -> bool {
    left.to_lowercase() == right.to_lowercase()
}

/// The kind of tree entry that a path alone cannot tell apart from a file.
#[derive(Clone, Debug)]
enum Exotic {
    /// A submodule; the text is its commit.
    Submodule(String),
    /// A symbolic link.
    Link,
}

/// The entries of one head tree that are not plain files.
struct HeadEntries {
    repository: String,
    commit: String,
    exotic: HashMap<String, Exotic>,
}

/// The iteration that the base, the head, and the change list come from.
#[derive(Clone, Debug)]
struct Iteration {
    id: u32,
    base_commit: String,
    head_commit: String,
}

/// The adapter for one pull request.
pub struct AzureDevOpsAdapter<'a> {
    http: HostHttp<'a>,
    project: String,
    repository: String,
    id: u64,
    iteration: Option<Iteration>,
    head: Option<HeadEntries>,
}

impl<'a> AzureDevOpsAdapter<'a> {
    /// An adapter for pull request `id` of `repository` in `project`.
    pub fn new(http: HostHttp<'a>, project: &str, repository: &str, id: u64) -> Self {
        Self {
            http,
            project: project.to_owned(),
            repository: repository.to_owned(),
            id,
            iteration: None,
            head: None,
        }
    }

    fn request(segments: &[&str], limit: BodyLimit) -> Result<ReviewRequest, ReviewError> {
        ReviewRequest::get(segments, limit).map_err(refused)
    }

    fn with_pairs(
        request: ReviewRequest,
        pairs: &[(&str, &str)],
    ) -> Result<ReviewRequest, ReviewError> {
        pairs.iter().try_fold(request, |request, (key, value)| {
            request.with_query(key, value).map_err(refused)
        })
    }

    /// `<project>/<repository>` as the address named it, after checking both.
    fn target(&self) -> Result<String, ReviewError> {
        if !valid_name(&self.project) || !valid_name(&self.repository) {
            return Err(ReviewError::Malformed);
        }
        Ok(format!("{}/{}", self.project, self.repository))
    }

    fn split(repository: &str) -> Result<(&str, &str), ReviewError> {
        if !valid_repository(repository) {
            return Err(ReviewError::Malformed);
        }
        repository.split_once('/').ok_or(ReviewError::Malformed)
    }

    /// Send `request` and return the answer, which must be a plain `200`.
    ///
    /// A `203` is what Azure DevOps Services is reported to answer for a token
    /// it does not accept, with a sign-in page as the body, so it is a refusal
    /// and never content.
    fn send(&mut self, request: &ReviewRequest) -> Result<ReviewResponse, ReviewError> {
        let response = self.http.get(request)?;
        match response.status() {
            200 => Ok(response),
            203 => Err(ReviewError::Status(401)),
            _ => Err(ReviewError::Malformed),
        }
    }

    fn json<T: DeserializeOwned>(&mut self, request: &ReviewRequest) -> Result<T, ReviewError> {
        let response = self.send(request)?;
        serde_json::from_slice(without_byte_order_mark(response.body()))
            .map_err(|_| ReviewError::Malformed)
    }

    /// The latest iteration of the pull request, read once.
    fn latest_iteration(&mut self) -> Result<Iteration, ReviewError> {
        if let Some(found) = &self.iteration {
            return Ok(found.clone());
        }
        self.target()?;
        let id = self.id.to_string();
        let request = Self::request(
            &[
                &self.project,
                "_apis",
                "git",
                "repositories",
                &self.repository,
                "pullRequests",
                &id,
                "iterations",
            ],
            BodyLimit::Json,
        )?;
        let list: IterationsJson = self.json(&request)?;
        // The pull request's own order is not relied on: the highest id is the
        // latest.
        let latest = list
            .value
            .into_iter()
            .max_by_key(|iteration| iteration.id)
            .ok_or(ReviewError::Malformed)?;
        let commit = |reference: Option<CommitJson>| {
            reference
                .map(|reference| reference.commit_id)
                .filter(|commit| valid_commit(commit))
                .ok_or(ReviewError::Malformed)
        };
        let iteration = Iteration {
            id: latest.id,
            base_commit: commit(latest.common_ref_commit)?,
            head_commit: commit(latest.source_ref_commit)?,
        };
        if iteration.id == 0 {
            return Err(ReviewError::Malformed);
        }
        self.iteration = Some(iteration.clone());
        Ok(iteration)
    }

    fn changes_request(&self, iteration: u32, skip: u64) -> Result<ReviewRequest, ReviewError> {
        let id = self.id.to_string();
        let iteration = iteration.to_string();
        let request = Self::request(
            &[
                &self.project,
                "_apis",
                "git",
                "repositories",
                &self.repository,
                "pullRequests",
                &id,
                "iterations",
                &iteration,
                "changes",
            ],
            BodyLimit::Json,
        )?;
        Self::with_pairs(
            request,
            &[
                ("$top", &CHANGES_PER_PAGE.to_string()),
                ("$skip", &skip.to_string()),
                ("$compareTo", "0"),
            ],
        )
    }

    /// One file's bytes at `commit`, at most 1 MiB.
    fn bytes(
        &mut self,
        repository: &str,
        commit: &str,
        path: &str,
    ) -> Result<BlobBytes, ReviewError> {
        let (project, name) = Self::split(repository)?;
        let rooted = format!("/{path}");
        let request = Self::request(
            &[project, "_apis", "git", "repositories", name, "items"],
            BodyLimit::File,
        )?;
        let request = Self::with_pairs(
            request,
            &[
                ("path", &rooted),
                ("versionDescriptor.version", commit),
                ("versionDescriptor.versionType", "commit"),
                ("download", "true"),
            ],
        )?
        .with_accept(OCTET_STREAM)
        .map_err(refused)?;
        let response = self.send(&request)?;
        if answers_with_metadata(&response) {
            return Err(ReviewError::Malformed);
        }
        if response.exceeds_file_limit() {
            return Ok(BlobBytes::TooLarge);
        }
        Ok(BlobBytes::Bytes(response.into_body()))
    }

    /// The target of the symbolic link at `path`.
    fn link(&mut self, repository: &str, commit: &str, path: &str) -> Result<Fetched, ReviewError> {
        match self.bytes(repository, commit, path)? {
            BlobBytes::Bytes(bytes) if bytes.len() <= MAX_LINK_BYTES => {
                Ok(Fetched::Link(String::from_utf8_lossy(&bytes).into_owned()))
            }
            BlobBytes::Bytes(_) | BlobBytes::TooLarge => Ok(Fetched::TooLarge),
        }
    }
}

impl ReviewAdapter for AzureDevOpsAdapter<'_> {
    fn pull_request(&mut self) -> Result<PullRequestInfo, ReviewError> {
        let target = self.target()?;
        let id = self.id.to_string();
        let request = Self::request(
            &[
                &self.project,
                "_apis",
                "git",
                "repositories",
                &self.repository,
                "pullrequests",
                &id,
            ],
            BodyLimit::Json,
        )?;
        let pull: PullJson = self.json(&request)?;
        if pull
            .pull_request_id
            .is_some_and(|reported| reported != self.id)
        {
            return Err(ReviewError::Malformed);
        }
        // The address named the repository; a host that answers with another
        // one is not the pull request the operator typed.
        let (project, repository) = names_of(pull.repository)?;
        if !same_name(&project, &self.project) || !same_name(&repository, &self.repository) {
            return Err(ReviewError::Malformed);
        }
        let source = match pull.fork_source.and_then(|fork| fork.repository) {
            Some(fork) => {
                let (project, repository) = names_of(fork)?;
                format!("{project}/{repository}")
            }
            // A fork the host no longer names: the target is the one
            // repository left to ask.
            None => target.clone(),
        };
        let state = state_of(pull.status.as_deref())?;
        let iteration = self.latest_iteration()?;
        let author = pull
            .created_by
            .and_then(|identity| {
                [identity.display_name, identity.unique_name]
                    .into_iter()
                    .flatten()
                    .find(|name| !name.is_empty())
            })
            .unwrap_or_default();
        Ok(PullRequestInfo {
            title: pull.title.unwrap_or_default(),
            description: pull.description.unwrap_or_default(),
            author,
            state,
            target_repository: target,
            source_repository: source,
            base_commit: iteration.base_commit,
            head_commit: iteration.head_commit,
            // The change list reports no count.
            total_files: None,
            diff_refs: None,
        })
    }

    fn changed_files(
        &mut self,
        info: &PullRequestInfo,
        limit: usize,
    ) -> Result<ChangedList, ReviewError> {
        let iteration = self.latest_iteration()?;
        // The list must describe the state the information came from.
        if info.base_commit != iteration.base_commit || info.head_commit != iteration.head_commit {
            return Err(ReviewError::Malformed);
        }
        let mut list = ChangedList::default();
        let mut skip = 0_u64;
        for _ in 0..MAX_CHANGE_PAGES {
            let request = self.changes_request(iteration.id, skip)?;
            let page: ChangesJson = self.json(&request)?;
            let ended = page.change_entries.is_empty();
            for entry in page.change_entries {
                let Some(file) = raw_file(entry)? else {
                    continue;
                };
                if list.files.len() >= limit {
                    list.more = true;
                    return Ok(list);
                }
                list.files.push(file);
            }
            match page.next_skip {
                // The host says there is no further page.
                None | Some(0) => return Ok(list),
                _ if ended => return Ok(list),
                // A next position that does not advance would repeat a page.
                Some(next) if next <= skip => return Err(ReviewError::Malformed),
                Some(next) => skip = next,
            }
        }
        // The page limit was reached and the host named another page.
        list.more = true;
        Ok(list)
    }

    fn head_tree(&mut self, commits: &Commits, limit: usize) -> Result<TreeListing, ReviewError> {
        let (repository, commit) = commits.of(Side::Head);
        if !valid_commit(commit) {
            return Err(ReviewError::Malformed);
        }
        let (project, name) = Self::split(repository)?;
        let request = Self::request(
            &[project, "_apis", "git", "repositories", name, "items"],
            BodyLimit::Json,
        )?;
        let request = Self::with_pairs(
            request,
            &[
                ("scopePath", "/"),
                ("recursionLevel", "Full"),
                ("versionDescriptor.version", commit),
                ("versionDescriptor.versionType", "commit"),
            ],
        )?;
        let items: ItemsJson = match self.json(&request) {
            Ok(items) => items,
            Err(ReviewError::Host(ReviewHostError::ResponseTooLarge)) => {
                self.head = None;
                return Ok(TreeListing::default());
            }
            Err(error) => return Err(error),
        };
        let mut listing = TreeListing {
            paths: Vec::new(),
            complete: true,
        };
        let mut exotic = HashMap::new();
        for item in items.value {
            if item.is_folder.unwrap_or(false) || item.git_object_type.as_deref() == Some("tree") {
                continue;
            }
            let path = unrooted(&item.path)?;
            let kind = match item.git_object_type.as_deref() {
                None | Some("blob") if item.is_sym_link.unwrap_or(false) => Some(Exotic::Link),
                None | Some("blob") => None,
                Some("commit") => match item.object_id {
                    Some(commit) if valid_commit(&commit) => Some(Exotic::Submodule(commit)),
                    _ => return Err(ReviewError::Malformed),
                },
                // Nothing else is a file-like entry of a tree.
                Some(_) => continue,
            };
            if listing.paths.len() >= limit {
                listing.complete = false;
                break;
            }
            if let Some(kind) = kind {
                exotic.insert(path.to_owned(), kind);
            }
            listing.paths.push(path.to_owned());
        }
        self.head = Some(HeadEntries {
            repository: repository.to_owned(),
            commit: commit.to_owned(),
            exotic,
        });
        Ok(listing)
    }

    fn fetch_version(
        &mut self,
        commits: &Commits,
        side: Side,
        path: &str,
    ) -> Result<Fetched, ReviewError> {
        let (repository, commit) = commits.of(side);
        if !valid_commit(commit) || path.is_empty() || path.starts_with('/') {
            return Err(ReviewError::Malformed);
        }
        let known = self
            .head
            .as_ref()
            .filter(|head| head.repository == repository && head.commit == commit)
            .and_then(|head| head.exotic.get(path))
            .cloned();
        match known {
            Some(Exotic::Submodule(target)) => Ok(Fetched::Submodule(target)),
            Some(Exotic::Link) => self.link(repository, commit, path),
            None => match self.bytes(repository, commit, path)? {
                BlobBytes::Bytes(bytes) => Ok(Fetched::Bytes(bytes)),
                BlobBytes::TooLarge => Ok(Fetched::TooLarge),
            },
        }
    }

    fn requests_sent(&self) -> u32 {
        self.http.sent()
    }
}

fn refused(refusal: RequestRefusal) -> ReviewError {
    ReviewError::Host(ReviewHostError::Request(refusal))
}

fn without_byte_order_mark(body: &[u8]) -> &[u8] {
    body.strip_prefix(BYTE_ORDER_MARK).unwrap_or(body)
}

/// `/a/b` as `a/b`: the one leading slash removed and nothing else changed.
fn unrooted(path: &str) -> Result<&str, ReviewError> {
    match path.strip_prefix('/') {
        Some(rest) if !rest.is_empty() => Ok(rest),
        _ => Err(ReviewError::Malformed),
    }
}

/// The project and repository a repository record names.
fn names_of(repository: RepositoryJson) -> Result<(String, String), ReviewError> {
    let name = repository.name.ok_or(ReviewError::Malformed)?;
    let project = repository
        .project
        .and_then(|project| project.name)
        .ok_or(ReviewError::Malformed)?;
    if valid_name(&project) && valid_name(&name) {
        Ok((project, name))
    } else {
        Err(ReviewError::Malformed)
    }
}

/// The state in the words the other adapters use: `active` is open,
/// `abandoned` is closed, and `completed` is merged.
fn state_of(status: Option<&str>) -> Result<String, ReviewError> {
    match status {
        None => Ok(String::new()),
        Some("active") => Ok("open".to_owned()),
        Some("abandoned") => Ok("closed".to_owned()),
        Some("completed") => Ok("merged".to_owned()),
        Some(_) => Err(ReviewError::Malformed),
    }
}

/// Whether a file request was answered with something other than the file:
/// a zip, or the JSON description of an item.
fn answers_with_metadata(response: &ReviewResponse) -> bool {
    let content_type = response
        .header("content-type")
        .unwrap_or_default()
        .to_ascii_lowercase();
    if content_type.starts_with("application/zip") {
        return true;
    }
    if !content_type.starts_with("application/json") {
        return false;
    }
    match serde_json::from_slice::<serde_json::Value>(without_byte_order_mark(response.body())) {
        Ok(serde_json::Value::Object(object)) => {
            object.contains_key("gitObjectType")
                || object.contains_key("objectId")
                || (object.contains_key("count") && object.contains_key("value"))
        }
        _ => false,
    }
}

/// The flags of a `changeType`, which the host writes as comma-separated names.
#[derive(Default)]
struct ChangeFlags {
    add: bool,
    edit: bool,
    delete: bool,
    rename: bool,
    undelete: bool,
    source_rename: bool,
}

impl ChangeFlags {
    fn parse(text: &str) -> Result<Self, ReviewError> {
        if text.len() > MAX_CHANGE_TYPE_BYTES {
            return Err(ReviewError::Malformed);
        }
        let mut flags = Self::default();
        for name in text.split(',').map(str::trim) {
            let known = |expected: &str| name.eq_ignore_ascii_case(expected);
            if known("add") {
                flags.add = true;
            } else if known("edit") {
                flags.edit = true;
            } else if known("delete") {
                flags.delete = true;
            } else if known("rename") || known("targetRename") {
                flags.rename = true;
            } else if known("undelete") {
                flags.undelete = true;
            } else if known("sourceRename") {
                flags.source_rename = true;
            } else if !known("encoding") {
                return Err(ReviewError::Malformed);
            }
        }
        Ok(flags)
    }
}

/// One changed file, or `None` for an entry that is no file of the list.
fn raw_file(entry: ChangeJson) -> Result<Option<RawFile>, ReviewError> {
    let item = entry.item;
    if item.is_folder.unwrap_or(false) || item.git_object_type.as_deref() == Some("tree") {
        return Ok(None);
    }
    let flags = ChangeFlags::parse(&entry.change_type)?;
    // The old path of a rename: the new path has its own entry.
    if flags.source_rename {
        return Ok(None);
    }
    let path = unrooted(&item.path)?.to_owned();
    let (status, old_path, new_path) = if flags.rename {
        if flags.delete || flags.add || flags.undelete {
            return Err(ReviewError::Malformed);
        }
        let original = entry
            .original_path
            .as_deref()
            .ok_or(ReviewError::Malformed)
            .and_then(unrooted)?
            .to_owned();
        if original == path {
            (FileStatus::Modified, Some(path.clone()), Some(path))
        } else {
            (FileStatus::Renamed, Some(original), Some(path))
        }
    } else if flags.delete {
        if flags.add || flags.undelete {
            return Err(ReviewError::Malformed);
        }
        (FileStatus::Removed, Some(path), None)
    } else if flags.add || flags.undelete {
        (FileStatus::Added, None, Some(path))
    } else if flags.edit {
        (FileStatus::Modified, Some(path.clone()), Some(path))
    } else {
        return Err(ReviewError::Malformed);
    };
    Ok(Some(RawFile {
        status,
        old_path,
        new_path,
        reported: None,
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PullJson {
    pull_request_id: Option<u64>,
    title: Option<String>,
    description: Option<String>,
    status: Option<String>,
    created_by: Option<IdentityJson>,
    repository: RepositoryJson,
    fork_source: Option<ForkJson>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct IdentityJson {
    display_name: Option<String>,
    unique_name: Option<String>,
}

#[derive(Deserialize)]
struct RepositoryJson {
    name: Option<String>,
    project: Option<ProjectJson>,
}

#[derive(Deserialize)]
struct ProjectJson {
    name: Option<String>,
}

#[derive(Deserialize)]
struct ForkJson {
    repository: Option<RepositoryJson>,
}

#[derive(Deserialize)]
struct IterationsJson {
    value: Vec<IterationJson>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct IterationJson {
    id: u32,
    source_ref_commit: Option<CommitJson>,
    common_ref_commit: Option<CommitJson>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CommitJson {
    commit_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChangesJson {
    change_entries: Vec<ChangeJson>,
    next_skip: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChangeJson {
    change_type: String,
    item: ItemJson,
    original_path: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ItemJson {
    path: String,
    is_folder: Option<bool>,
    git_object_type: Option<String>,
}

#[derive(Deserialize)]
struct ItemsJson {
    value: Vec<ListedJson>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListedJson {
    path: String,
    is_folder: Option<bool>,
    git_object_type: Option<String>,
    object_id: Option<String>,
    is_sym_link: Option<bool>,
}
