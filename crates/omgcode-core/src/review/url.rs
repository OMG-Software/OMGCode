//! The pull request URL the operator types.
//!
//! The operator types the address in the **New Review** dialog. Core matches
//! it against the web origins of the registered review hosts (scheme, host,
//! port, and path prefix), then reads the rest by the form of the matching
//! host's kind ([`docs/reviews.md`](../../../../docs/reviews.md), "PR URL").
//! Parsing sends no request and trusts nothing but the host records.
//!
//! The text is parsed as typed, never through a URL library that would resolve
//! `..` segments, strip control characters, turn a backslash into a slash, or
//! decode a percent escape before the rules see it:
//!
//! - The address is `https`, at most [`MAX_URL_BYTES`] bytes of visible ASCII
//!   (a non-ASCII name must be percent-encoded), with no backslash, no user
//!   information, and no query. A query is refused on purpose: no accepted
//!   form needs one, and a refusal keeps the rule simple. A fragment is
//!   ignored.
//! - The host is compared ignoring ASCII case, and an explicit default port
//!   equals none.
//! - A segment is percent-decoded exactly once. A decoded segment that is not
//!   UTF-8, is empty, `.`, or `..`, is longer than [`MAX_SEGMENT_BYTES`], or
//!   holds `/`, `\`, a control character, a bidirectional override or isolate,
//!   or a line or paragraph separator refuses the whole address. A segment
//!   that survives is kept as decoded text and is not checked against any
//!   provider's name grammar.
//! - A number is 1 to 10 decimal digits without a sign or a leading zero, so
//!   it is never zero.
//!
//! When more than one registered host matches, the host whose origin has the
//! longest path prefix wins, and a tie between different hosts is refused as
//! ambiguous. No host documents its web URL grammar: the forms below come from
//! observed addresses and must be checked against a real pull request before
//! an adapter relies on them.

use std::fmt;

use uuid::Uuid;

use crate::review_host::{ReviewHostEndpoint, ReviewHostKind};

/// The longest address, in bytes.
pub const MAX_URL_BYTES: usize = 2_048;
/// The longest decoded path segment, in bytes.
pub const MAX_SEGMENT_BYTES: usize = 255;
/// The longest GitLab project path, in bytes.
pub const MAX_PROJECT_PATH_BYTES: usize = 1_024;
/// The most segments of a GitLab project path.
pub const MAX_PROJECT_SEGMENTS: usize = 20;
/// The most digits of a pull request number.
const MAX_NUMBER_DIGITS: usize = 10;
/// The one view segment that may follow the number.
const VIEW_SEGMENTS: [&str; 5] = ["files", "commits", "diffs", "overview", "diff"];

/// A registered review host, as far as URL matching needs it.
#[derive(Clone, Copy, Debug)]
pub struct UrlHost<'a> {
    /// The host record's immutable identifier.
    pub id: Uuid,
    /// The host's name, for the caller's messages. Matching never reads it.
    pub name: &'a str,
    /// The kind, which decides the form the address must have.
    pub kind: ReviewHostKind,
    /// The validated endpoint, which gives the web origins to match. An
    /// endpoint of another kind than `kind` matches nothing.
    pub endpoint: &'a ReviewHostEndpoint,
}

/// The pull request an address names, by the form of its host's kind.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PullRequestRef {
    /// GitHub and GitHub Enterprise Server: `/<owner>/<repo>/pull/<number>`.
    GitHub {
        /// The owner, as decoded text.
        owner: String,
        /// The repository, as decoded text.
        repo: String,
        /// The pull request number.
        number: u64,
    },
    /// GitLab and self-managed GitLab:
    /// `/<group>[/<subgroup>…]/<project>/-/merge_requests/<iid>`.
    GitLab {
        /// The segments before `/-/`, decoded and joined with `/`
        /// (`group/sub/project`). It has at least two segments.
        project_path: String,
        /// The merge request's project-scoped identifier.
        iid: u64,
    },
    /// Azure DevOps Services and Server:
    /// `/<project>/_git/<repo>/pullrequest/<id>`.
    AzureDevOps {
        /// The project, as decoded text.
        project: String,
        /// The repository, as decoded text.
        repository: String,
        /// The pull request identifier.
        id: u64,
    },
    /// Bitbucket Cloud: `/<workspace>/<repo>/pull-requests/<id>`.
    BitbucketCloud {
        /// The workspace, as decoded text.
        workspace: String,
        /// The repository, as decoded text.
        repository: String,
        /// The pull request identifier.
        id: u64,
    },
    /// Bitbucket Data Center:
    /// `/projects/<KEY>/repos/<slug>/pull-requests/<id>` or
    /// `/users/<user>/repos/<slug>/pull-requests/<id>`.
    BitbucketDataCenter {
        /// The project key, or the user slug of a personal repository.
        project: String,
        /// The repository slug.
        repository: String,
        /// Whether the address has the `/users/` form of a personal
        /// repository.
        personal: bool,
        /// The pull request identifier.
        id: u64,
    },
}

/// A parsed pull request address and the host that owns it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ParsedPullRequestUrl {
    /// The matching host record's identifier.
    pub host_id: Uuid,
    /// The pull request the address names.
    pub pull_request: PullRequestRef,
}

/// Why an address was refused. The reasons are fixed texts that never repeat
/// the address.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UrlRefusal {
    /// No registered host's web origin starts the address, or the rest is not
    /// a pull request form of that host's kind, or a rule above refused it.
    Unrecognised,
    /// More than one registered host matches the address equally well.
    Ambiguous,
}

impl UrlRefusal {
    /// The fixed reason.
    pub const fn reason(self) -> &'static str {
        match self {
            Self::Unrecognised => {
                "the address is not a pull request address of a recorded review host"
            }
            Self::Ambiguous => {
                "more than one source control account matches the address, and a review cannot choose between them yet; nothing was sent. Remove the extra account of this host to review it"
            }
        }
    }
}

impl fmt::Display for UrlRefusal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.reason())
    }
}

impl std::error::Error for UrlRefusal {}

/// Parse the address `text` against the registered `hosts`.
///
/// Surrounding white space is refused, not trimmed: the caller passes the text
/// as typed, and a pasted newline is not part of an address.
///
/// # Errors
///
/// [`UrlRefusal::Ambiguous`] when two different hosts match with the same
/// longest path prefix, and [`UrlRefusal::Unrecognised`] for everything else.
pub fn parse_pull_request_url(
    text: &str,
    hosts: &[UrlHost<'_>],
) -> Result<ParsedPullRequestUrl, UrlRefusal> {
    let url = SplitUrl::parse(text).ok_or(UrlRefusal::Unrecognised)?;
    let (host, prefix_segments) = choose_host(&url, hosts)?;
    let segments: Vec<&str> = url
        .segments
        .iter()
        .skip(prefix_segments)
        .map(String::as_str)
        .collect();
    let pull_request = parse_form(host.kind, &segments).ok_or(UrlRefusal::Unrecognised)?;
    Ok(ParsedPullRequestUrl {
        host_id: host.id,
        pull_request,
    })
}

/// An address split into its normalised authority and decoded path segments.
struct SplitUrl {
    /// `host` or `host:port`, with a lower-case host and no default port.
    authority: String,
    /// The decoded segments. A trailing slash adds none.
    segments: Vec<String>,
}

impl SplitUrl {
    fn parse(text: &str) -> Option<Self> {
        if text.len() > MAX_URL_BYTES {
            return None;
        }
        // The fragment is ignored, so it is neither checked nor kept.
        let address = text.split('#').next()?;
        let visible = address.bytes().all(|byte| (0x21..=0x7e).contains(&byte));
        if !visible || address.contains(['\\', '?']) {
            return None;
        }
        let scheme = "https://";
        if !address.get(..scheme.len())?.eq_ignore_ascii_case(scheme) {
            return None;
        }
        let rest = address.get(scheme.len()..)?;
        let (authority, path) = match rest.find('/') {
            Some(index) => (rest.get(..index)?, rest.get(index + 1..)?),
            None => (rest, ""),
        };
        Some(Self {
            authority: normalize_authority(authority)?,
            segments: decode_path(path)?,
        })
    }
}

/// `host` or `host:port` in lower case, without user information, an IP
/// literal's brackets, or the default port.
fn normalize_authority(authority: &str) -> Option<String> {
    if authority.is_empty() || authority.contains('@') || authority.starts_with('[') {
        return None;
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (authority, None),
    };
    if host.is_empty() {
        return None;
    }
    let host = host.to_ascii_lowercase();
    let Some(port) = port else {
        return Some(host);
    };
    if port.is_empty() || port.len() > 5 || !port.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    match port.parse::<u16>().ok()? {
        0 => None,
        443 => Some(host),
        number => Some(format!("{host}:{number}")),
    }
}

/// Split the path after its leading slash into decoded segments. One trailing
/// slash is allowed; an empty segment anywhere else is not.
fn decode_path(path: &str) -> Option<Vec<String>> {
    if path.is_empty() {
        return Some(Vec::new());
    }
    let mut parts: Vec<&str> = path.split('/').collect();
    if parts.len() > 1 && parts.last() == Some(&"") {
        parts.pop();
    }
    parts.into_iter().map(decode_segment).collect()
}

/// Percent-decode one segment exactly once and check the result.
fn decode_segment(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0_usize;
    while let Some(&byte) = bytes.get(index) {
        if byte == b'%' {
            let high = hex_value(*bytes.get(index + 1)?)?;
            let low = hex_value(*bytes.get(index + 2)?)?;
            decoded.push((high << 4) | low);
            index += 3;
        } else {
            decoded.push(byte);
            index += 1;
        }
    }
    let text = String::from_utf8(decoded).ok()?;
    let unsafe_character = |character: char| {
        matches!(character, '/' | '\\')
            || character.is_control()
            || matches!(
                character,
                '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{2028}' | '\u{2029}'
            )
    };
    let refused = text.is_empty()
        || text == "."
        || text == ".."
        || text.len() > MAX_SEGMENT_BYTES
        || text.chars().any(unsafe_character);
    (!refused).then_some(text)
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// The host whose web origin starts the address with the most path segments,
/// and that prefix's length in segments.
fn choose_host<'a>(
    url: &SplitUrl,
    hosts: &'a [UrlHost<'a>],
) -> Result<(&'a UrlHost<'a>, usize), UrlRefusal> {
    let mut best: Option<(usize, &UrlHost<'_>)> = None;
    let mut tied = false;
    for host in hosts {
        if host.endpoint.kind() != host.kind {
            continue;
        }
        for root in host.endpoint.web_roots() {
            let Some(length) = prefix_length(root, url) else {
                continue;
            };
            match best {
                Some((best_length, _)) if length < best_length => {}
                Some((best_length, winner)) if length == best_length => {
                    tied |= winner.id != host.id;
                }
                _ => {
                    best = Some((length, host));
                    tied = false;
                }
            }
        }
    }
    match best {
        Some(_) if tied => Err(UrlRefusal::Ambiguous),
        Some((length, host)) => Ok((host, length)),
        None => Err(UrlRefusal::Unrecognised),
    }
}

/// The number of path segments of `root` when it starts the address, at a
/// segment boundary and with the same scheme, host, and port.
///
/// A web root is canonical: `https://host[:port][/segment…]`, with a lower-case
/// host, no default port, and no trailing slash.
fn prefix_length(root: &str, url: &SplitUrl) -> Option<usize> {
    let rest = root.strip_prefix("https://")?;
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    if authority != url.authority {
        return None;
    }
    let prefix: Vec<&str> = if path.is_empty() {
        Vec::new()
    } else {
        path.split('/').collect()
    };
    let starts = prefix.len() <= url.segments.len()
        && url
            .segments
            .iter()
            .zip(&prefix)
            .all(|(segment, expected)| segment == expected);
    starts.then_some(prefix.len())
}

/// Read the segments after the host's origin as the form of `kind`.
fn parse_form(kind: ReviewHostKind, segments: &[&str]) -> Option<PullRequestRef> {
    match kind {
        ReviewHostKind::GitHub | ReviewHostKind::GitHubEnterprise => {
            let [owner, repo, "pull", number, tail @ ..] = segments else {
                return None;
            };
            view_tail(tail)?;
            Some(PullRequestRef::GitHub {
                owner: (*owner).to_owned(),
                repo: (*repo).to_owned(),
                number: parse_number(number)?,
            })
        }
        ReviewHostKind::GitLab | ReviewHostKind::GitLabSelfManaged => {
            let marker = segments.iter().position(|segment| *segment == "-")?;
            let (project, after) = segments.split_at(marker);
            let [_, "merge_requests", iid, tail @ ..] = after else {
                return None;
            };
            view_tail(tail)?;
            if project.len() < 2 || project.len() > MAX_PROJECT_SEGMENTS {
                return None;
            }
            let project_path = project.join("/");
            if project_path.len() > MAX_PROJECT_PATH_BYTES {
                return None;
            }
            Some(PullRequestRef::GitLab {
                project_path,
                iid: parse_number(iid)?,
            })
        }
        ReviewHostKind::AzureDevOps | ReviewHostKind::AzureDevOpsServer => {
            let [project, "_git", repository, "pullrequest", id, tail @ ..] = segments else {
                return None;
            };
            view_tail(tail)?;
            Some(PullRequestRef::AzureDevOps {
                project: (*project).to_owned(),
                repository: (*repository).to_owned(),
                id: parse_number(id)?,
            })
        }
        ReviewHostKind::BitbucketCloud => {
            let [workspace, repository, "pull-requests", id, tail @ ..] = segments else {
                return None;
            };
            view_tail(tail)?;
            Some(PullRequestRef::BitbucketCloud {
                workspace: (*workspace).to_owned(),
                repository: (*repository).to_owned(),
                id: parse_number(id)?,
            })
        }
        ReviewHostKind::BitbucketDataCenter => {
            let [
                scope @ ("projects" | "users"),
                project,
                "repos",
                repository,
                "pull-requests",
                id,
                tail @ ..,
            ] = segments
            else {
                return None;
            };
            view_tail(tail)?;
            Some(PullRequestRef::BitbucketDataCenter {
                project: (*project).to_owned(),
                repository: (*repository).to_owned(),
                personal: *scope == "users",
                id: parse_number(id)?,
            })
        }
    }
}

/// Accept no segment after the number, or one view segment.
fn view_tail(tail: &[&str]) -> Option<()> {
    match tail {
        [] => Some(()),
        [view] if VIEW_SEGMENTS.contains(view) => Some(()),
        _ => None,
    }
}

/// A decimal number of 1 to 10 digits that does not start with `0`: a
/// positive `u64` without a sign, an exponent, or a leading zero.
fn parse_number(text: &str) -> Option<u64> {
    let digits = text.bytes().all(|byte| byte.is_ascii_digit());
    if !digits || text.is_empty() || text.len() > MAX_NUMBER_DIGITS || text.starts_with('0') {
        return None;
    }
    text.parse().ok()
}

#[cfg(test)]
#[path = "url_tests.rs"]
mod tests;
