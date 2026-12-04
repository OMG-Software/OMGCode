//! The GitHub and GitHub Enterprise Server adapter.
//!
//! Request shapes follow GitHub's REST documentation and have not run against
//! a real host (ADR-0144):
//!
//! | Fact | Request |
//! | --- | --- |
//! | Pull request | `GET repos/{owner}/{repo}/pulls/{number}` |
//! | Merge base | `GET repos/{owner}/{repo}/compare/{base}...{head}?per_page=1`, `merge_base_commit.sha` |
//! | Changed files | `GET repos/{owner}/{repo}/pulls/{number}/files?per_page=100&page=N` |
//! | Tree | `GET repos/{owner}/{repo}/git/trees/{commit}?recursive=1` |
//! | One entry, when the tree is unavailable | `GET repos/{owner}/{repo}/contents/{path}?ref={commit}`, for its `sha`, `type`, and `size` |
//! | One file | `GET repos/{owner}/{repo}/git/blobs/{sha}` with `application/vnd.github.raw+json` |
//!
//! The contents API is never used to read a file's bytes, because it can
//! redirect for large files. A blob's address is its object name, so the
//! request names nothing the model typed: an on-demand fetch first matches the
//! path against the stored tree listing.

use std::collections::HashMap;

use serde::Deserialize;

use super::adapter::{
    ChangedList, Commits, Fetched, HostHttp, PullRequestInfo, RawFile, ReviewAdapter, Side,
    TreeListing, valid_commit, valid_repository,
};
use super::error::ReviewError;
use super::model::{FileStatus, MAX_VERSION_BYTES};
use crate::review_host::{BodyLimit, RequestRefusal, ReviewHostError, ReviewRequest};

/// The most changed files one page of the file list holds.
const FILES_PER_PAGE: usize = 100;
/// The most pages one fetch reads; with the page size this bounds the list at
/// the review's 1,000 files.
const MAX_FILE_PAGES: usize = 10;
/// The media type that makes a blob request return the file's own bytes.
const RAW_MEDIA_TYPE: &str = "application/vnd.github.raw+json";
/// The most bytes a link's target may take.
const MAX_LINK_BYTES: u64 = 4096;

/// How the adapter finds the object name of a path.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Lookup {
    /// Read the commit's whole tree once and look paths up in it; use the
    /// contents API only for a path a truncated tree does not list.
    Tree,
    /// Ask the contents API for each path. An on-demand fetch uses this, so
    /// one call never reads a whole repository's tree.
    Contents,
}

/// What kind of entry a tree or contents answer names.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum EntryKind {
    File,
    Link,
    Submodule,
}

/// One entry of a commit: its object name, kind, and size when known.
#[derive(Clone, Debug)]
struct Located {
    sha: String,
    kind: EntryKind,
    size: Option<u64>,
    /// The target, when the answer already carries it.
    target: Option<String>,
}

enum TreeState {
    Loaded {
        entries: HashMap<String, Located>,
        /// File-like entry paths in the host's order.
        order: Vec<String>,
        truncated: bool,
    },
    /// The host's answer was too large to read.
    Unavailable,
}

/// The adapter for one pull request.
pub struct GitHubAdapter<'a> {
    http: HostHttp<'a>,
    owner: String,
    repo: String,
    number: u64,
    lookup: Lookup,
    trees: HashMap<(String, String), TreeState>,
}

impl<'a> GitHubAdapter<'a> {
    /// An adapter for pull request `number` of `owner/repo`.
    pub fn new(
        http: HostHttp<'a>,
        owner: &str,
        repo: &str,
        number: u64,
        lookup: Lookup,
    ) -> Self {
        Self {
            http,
            owner: owner.to_owned(),
            repo: repo.to_owned(),
            number,
            lookup,
            trees: HashMap::new(),
        }
    }

    fn split(full_name: &str) -> Result<(&str, &str), ReviewError> {
        if !valid_repository(full_name) {
            return Err(ReviewError::Malformed);
        }
        full_name.split_once('/').ok_or(ReviewError::Malformed)
    }

    fn request(
        segments: &[&str],
        limit: BodyLimit,
    ) -> Result<ReviewRequest, ReviewError> {
        ReviewRequest::get(segments, limit).map_err(refused)
    }

    fn ensure_tree(&mut self, repository: &str, commit: &str) -> Result<(), ReviewError> {
        let key = (repository.to_owned(), commit.to_owned());
        if self.trees.contains_key(&key) {
            return Ok(());
        }
        let (owner, repo) = Self::split(repository)?;
        let request = Self::request(
            &["repos", owner, repo, "git", "trees", commit],
            BodyLimit::Json,
        )?
        .with_query("recursive", "1")
        .map_err(refused)?;
        let state = match self.http.get_json::<TreeJson>(&request) {
            Ok(json) => {
                let mut entries = HashMap::new();
                let mut order = Vec::new();
                for item in json.tree {
                    let kind = match (item.kind.as_str(), item.mode.as_str()) {
                        ("blob", "120000") => EntryKind::Link,
                        ("blob", _) => EntryKind::File,
                        ("commit", _) => EntryKind::Submodule,
                        _ => continue,
                    };
                    if !valid_commit(&item.sha) {
                        return Err(ReviewError::Malformed);
                    }
                    order.push(item.path.clone());
                    entries.insert(
                        item.path,
                        Located {
                            sha: item.sha,
                            kind,
                            size: item.size,
                            target: None,
                        },
                    );
                }
                TreeState::Loaded {
                    entries,
                    order,
                    truncated: json.truncated.unwrap_or(false),
                }
            }
            Err(ReviewError::Host(ReviewHostError::ResponseTooLarge)) => TreeState::Unavailable,
            Err(error) => return Err(error),
        };
        self.trees.insert(key, state);
        Ok(())
    }

    fn locate(
        &mut self,
        repository: &str,
        commit: &str,
        path: &str,
    ) -> Result<Located, ReviewError> {
        if self.lookup == Lookup::Tree {
            self.ensure_tree(repository, commit)?;
            if let Some(TreeState::Loaded {
                entries, truncated, ..
            }) = self.trees.get(&(repository.to_owned(), commit.to_owned()))
            {
                if let Some(found) = entries.get(path) {
                    return Ok(found.clone());
                }
                if !*truncated {
                    return Err(ReviewError::Status(404));
                }
            }
        }
        self.locate_by_contents(repository, commit, path)
    }

    fn locate_by_contents(
        &mut self,
        repository: &str,
        commit: &str,
        path: &str,
    ) -> Result<Located, ReviewError> {
        let (owner, repo) = Self::split(repository)?;
        let mut segments = vec!["repos", owner, repo, "contents"];
        segments.extend(path.split('/'));
        let request = Self::request(&segments, BodyLimit::Json)?
            .with_query("ref", commit)
            .map_err(refused)?;
        let response = self.http.get(&request)?;
        let value: serde_json::Value =
            serde_json::from_slice(response.body()).map_err(|_| ReviewError::Malformed)?;
        let content: ContentJson = serde_json::from_value(value).map_err(|_| {
            // A directory answers with an array, which is no file.
            ReviewError::Status(404)
        })?;
        if !valid_commit(&content.sha) {
            return Err(ReviewError::Malformed);
        }
        let kind = match content.kind.as_str() {
            "file" => EntryKind::File,
            "symlink" => EntryKind::Link,
            "submodule" => EntryKind::Submodule,
            _ => return Err(ReviewError::Status(404)),
        };
        Ok(Located {
            sha: content.sha,
            kind,
            size: content.size,
            target: content.target,
        })
    }

    fn blob(&mut self, repository: &str, sha: &str) -> Result<super::adapter::BlobBytes, ReviewError> {
        let (owner, repo) = Self::split(repository)?;
        let request = Self::request(
            &["repos", owner, repo, "git", "blobs", sha],
            BodyLimit::File,
        )?
        .with_accept(RAW_MEDIA_TYPE)
        .map_err(refused)?;
        let response = self.http.get(&request)?;
        if response.exceeds_file_limit() {
            return Ok(super::adapter::BlobBytes::TooLarge);
        }
        Ok(super::adapter::BlobBytes::Bytes(response.into_body()))
    }
}

impl ReviewAdapter for GitHubAdapter<'_> {
    fn pull_request(&mut self) -> Result<PullRequestInfo, ReviewError> {
        let number = self.number.to_string();
        let request = Self::request(
            &["repos", &self.owner, &self.repo, "pulls", &number],
            BodyLimit::Json,
        )?;
        let pull: PullJson = self.http.get_json(&request)?;
        let target = format!("{}/{}", self.owner, self.repo);
        let reported_target = pull
            .base
            .repo
            .as_ref()
            .map_or(target.as_str(), |repo| repo.full_name.as_str());
        // The address named the repository; a host that answers with another
        // one is not the pull request the operator typed.
        if !reported_target.eq_ignore_ascii_case(&target) {
            return Err(ReviewError::Malformed);
        }
        let source = match &pull.head.repo {
            Some(repo) => {
                if !valid_repository(&repo.full_name) {
                    return Err(ReviewError::Malformed);
                }
                repo.full_name.clone()
            }
            // A deleted fork: its commits stay reachable through the target.
            None => target.clone(),
        };
        if !valid_commit(&pull.base.sha) || !valid_commit(&pull.head.sha) {
            return Err(ReviewError::Malformed);
        }
        let range = format!("{}...{}", pull.base.sha, pull.head.sha);
        let compare = Self::request(
            &["repos", &self.owner, &self.repo, "compare", &range],
            BodyLimit::Json,
        )?
        .with_query("per_page", "1")
        .map_err(refused)?;
        let compared: CompareJson = self.http.get_json(&compare)?;
        if !valid_commit(&compared.merge_base_commit.sha) {
            return Err(ReviewError::Malformed);
        }
        let state = if pull.merged.unwrap_or(false) {
            "merged".to_owned()
        } else {
            pull.state.unwrap_or_default()
        };
        Ok(PullRequestInfo {
            title: pull.title.unwrap_or_default(),
            description: pull.body.unwrap_or_default(),
            author: pull
                .user
                .and_then(|user| user.login)
                .unwrap_or_default(),
            state,
            target_repository: target,
            source_repository: source,
            base_commit: compared.merge_base_commit.sha,
            head_commit: pull.head.sha,
            total_files: pull.changed_files,
            diff_refs: None,
        })
    }

    fn changed_files(
        &mut self,
        info: &PullRequestInfo,
        limit: usize,
    ) -> Result<ChangedList, ReviewError> {
        let number = self.number.to_string();
        let mut list = ChangedList::default();
        for page in 1..=MAX_FILE_PAGES {
            let page_text = page.to_string();
            let request = Self::request(
                &["repos", &self.owner, &self.repo, "pulls", &number, "files"],
                BodyLimit::Json,
            )?
            .with_query("per_page", &FILES_PER_PAGE.to_string())
            .map_err(refused)?
            .with_query("page", &page_text)
            .map_err(refused)?;
            let files: Vec<FileJson> = self.http.get_json(&request)?;
            let full_page = files.len() >= FILES_PER_PAGE;
            for file in files {
                if list.files.len() >= limit {
                    list.more = true;
                    return Ok(list);
                }
                list.files.push(raw_file(file)?);
            }
            if !full_page {
                return Ok(list);
            }
        }
        // Every page was full: the host may list more.
        list.more = info
            .total_files
            .is_none_or(|total| usize::try_from(total).unwrap_or(usize::MAX) > list.files.len());
        Ok(list)
    }

    fn head_tree(&mut self, commits: &Commits, limit: usize) -> Result<TreeListing, ReviewError> {
        self.ensure_tree(&commits.source_repository, &commits.head_commit)?;
        match self
            .trees
            .get(&(commits.source_repository.clone(), commits.head_commit.clone()))
        {
            Some(TreeState::Loaded {
                order, truncated, ..
            }) => Ok(TreeListing {
                paths: order.iter().take(limit).cloned().collect(),
                complete: !*truncated && order.len() <= limit,
            }),
            _ => Ok(TreeListing::default()),
        }
    }

    fn fetch_version(
        &mut self,
        commits: &Commits,
        side: Side,
        path: &str,
    ) -> Result<Fetched, ReviewError> {
        let (repository, commit) = commits.of(side);
        let (repository, commit) = (repository.to_owned(), commit.to_owned());
        let located = self.locate(&repository, &commit, path)?;
        match located.kind {
            EntryKind::Submodule => Ok(Fetched::Submodule(located.sha)),
            EntryKind::Link => {
                if let Some(target) = located.target {
                    return Ok(Fetched::Link(target));
                }
                if located.size.is_some_and(|size| size > MAX_LINK_BYTES) {
                    return Ok(Fetched::TooLarge);
                }
                match self.blob(&repository, &located.sha)? {
                    super::adapter::BlobBytes::Bytes(bytes) => Ok(Fetched::Link(
                        String::from_utf8_lossy(&bytes[..bytes.len().min(MAX_LINK_BYTES as usize)])
                            .into_owned(),
                    )),
                    super::adapter::BlobBytes::TooLarge => Ok(Fetched::TooLarge),
                }
            }
            EntryKind::File => {
                if located.size.is_some_and(|size| size > MAX_VERSION_BYTES) {
                    return Ok(Fetched::TooLarge);
                }
                match self.blob(&repository, &located.sha)? {
                    super::adapter::BlobBytes::Bytes(bytes) => Ok(Fetched::Bytes(bytes)),
                    super::adapter::BlobBytes::TooLarge => Ok(Fetched::TooLarge),
                }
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

fn raw_file(file: FileJson) -> Result<RawFile, ReviewError> {
    let previous = file.previous_filename;
    let (status, old_path, new_path) = match file.status.as_str() {
        "added" => (FileStatus::Added, None, Some(file.filename)),
        "removed" => (FileStatus::Removed, Some(file.filename), None),
        "modified" => (
            FileStatus::Modified,
            Some(file.filename.clone()),
            Some(file.filename),
        ),
        "changed" | "unchanged" => (
            FileStatus::ModeChanged,
            Some(file.filename.clone()),
            Some(file.filename),
        ),
        "renamed" => (FileStatus::Renamed, previous, Some(file.filename)),
        "copied" => (FileStatus::Copied, previous, Some(file.filename)),
        _ => return Err(ReviewError::Malformed),
    };
    if matches!(status, FileStatus::Renamed | FileStatus::Copied) && old_path.is_none() {
        return Err(ReviewError::Malformed);
    }
    Ok(RawFile {
        status,
        old_path,
        new_path,
    })
}

#[derive(Deserialize)]
struct PullJson {
    title: Option<String>,
    body: Option<String>,
    state: Option<String>,
    merged: Option<bool>,
    user: Option<UserJson>,
    base: RefJson,
    head: RefJson,
    changed_files: Option<u32>,
}

#[derive(Deserialize)]
struct UserJson {
    login: Option<String>,
}

#[derive(Deserialize)]
struct RefJson {
    sha: String,
    repo: Option<RepoJson>,
}

#[derive(Deserialize)]
struct RepoJson {
    full_name: String,
}

#[derive(Deserialize)]
struct CompareJson {
    merge_base_commit: CommitJson,
}

#[derive(Deserialize)]
struct CommitJson {
    sha: String,
}

#[derive(Deserialize)]
struct FileJson {
    filename: String,
    status: String,
    previous_filename: Option<String>,
}

#[derive(Deserialize)]
struct TreeJson {
    tree: Vec<TreeItem>,
    truncated: Option<bool>,
}

#[derive(Deserialize)]
struct TreeItem {
    path: String,
    mode: String,
    #[serde(rename = "type")]
    kind: String,
    sha: String,
    size: Option<u64>,
}

#[derive(Deserialize)]
struct ContentJson {
    #[serde(rename = "type")]
    kind: String,
    sha: String,
    size: Option<u64>,
    target: Option<String>,
}
