//! The endpoint a review host records, and the rule that validates it.
//!
//! A self-hosted base URL is parsed from its raw text, never normalised
//! first: the URL parser resolves `..` segments and percent escapes, which
//! would make a text the rule refuses look acceptable. The rule runs when an
//! endpoint is recorded, when a journal is replayed (through
//! [`ReviewHostEndpoint::from_record`]), and wherever a value is built from
//! text, so no recorded endpoint is one the command would refuse.

use std::fmt;

use reqwest::Url;

use super::ReviewHostKind;

/// The longest base URL, in bytes.
pub const MAX_BASE_URL_BYTES: usize = 256;
/// The longest Azure DevOps organization, in bytes.
pub const MAX_ORGANIZATION_BYTES: usize = 50;
/// The longest review host name, in bytes.
const MAX_NAME_BYTES: usize = 32;
/// The most path segments a base URL's prefix has.
const MAX_PATH_SEGMENTS: usize = 8;
/// The longest path segment, in bytes.
const MAX_SEGMENT_BYTES: usize = 64;
/// The longest DNS name and label, in bytes (RFC 1035).
const MAX_HOST_BYTES: usize = 253;
const MAX_LABEL_BYTES: usize = 63;

/// Why an endpoint was refused. Each reason is a fixed text that never
/// repeats the input.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EndpointRefusal {
    /// The kind needs a base URL and none was given.
    BaseUrlRequired,
    /// The kind has a fixed origin and takes no base URL.
    BaseUrlNotAllowed,
    /// The kind needs an organization and none was given.
    OrganizationRequired,
    /// Only an Azure DevOps host records an organization.
    OrganizationNotAllowed,
    /// The text is empty.
    Empty,
    /// The text is longer than [`MAX_BASE_URL_BYTES`].
    TooLong,
    /// The text has a space, control, backslash, percent, or non-ASCII
    /// character.
    InvalidCharacter,
    /// The scheme is not `https`.
    NotHttps,
    /// The URL has user information.
    UserInformation,
    /// The URL has a query or a fragment.
    QueryOrFragment,
    /// The URL ends with a slash.
    TrailingSlash,
    /// The host is an IP literal.
    IpLiteral,
    /// The host is `localhost`, a `.local` name, or has one label.
    LocalName,
    /// The host is not a DNS name.
    InvalidHost,
    /// The port is not 1 to 65535.
    InvalidPort,
    /// The path prefix is not made of portable segments.
    InvalidPath,
    /// An Azure DevOps Server base URL must end with the collection.
    CollectionRequired,
    /// The organization is not 1 to 50 letters, digits, or hyphens that start
    /// and end with a letter or digit.
    InvalidOrganization,
}

impl EndpointRefusal {
    /// The fixed reason.
    pub const fn reason(self) -> &'static str {
        match self {
            Self::BaseUrlRequired => "this kind needs a base URL",
            Self::BaseUrlNotAllowed => "this kind has a fixed address and takes no base URL",
            Self::OrganizationRequired => "this kind needs an organization",
            Self::OrganizationNotAllowed => {
                "only an Azure DevOps Services host has an organization"
            }
            Self::Empty => "the value is empty",
            Self::TooLong => "the base URL is too long",
            Self::InvalidCharacter => {
                "the base URL must be ASCII without spaces, control characters, backslashes, or percent escapes"
            }
            Self::NotHttps => "the base URL must start with https://",
            Self::UserInformation => "the base URL must not have user information",
            Self::QueryOrFragment => "the base URL must not have a query or a fragment",
            Self::TrailingSlash => "the base URL must not end with a slash",
            Self::IpLiteral => "the base URL must name a DNS host, not an IP address",
            Self::LocalName => {
                "the host must be a DNS name with at least two labels, not localhost or a .local name"
            }
            Self::InvalidHost => "the host is not a valid DNS name",
            Self::InvalidPort => "the port must be 1 to 65535",
            Self::InvalidPath => {
                "the path prefix must have at most 8 segments of letters, digits, dots, hyphens, and underscores"
            }
            Self::CollectionRequired => {
                "an Azure DevOps Server base URL must end with the collection"
            }
            Self::InvalidOrganization => {
                "an organization is 1 to 50 letters, digits, or hyphens that start and end with a letter or digit"
            }
        }
    }
}

impl fmt::Display for EndpointRefusal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.reason())
    }
}

impl std::error::Error for EndpointRefusal {}

/// A review host's validated endpoint.
///
/// The recorded fields are canonical: the host is lower case, the default
/// port is dropped, and an organization is lower case. Two endpoints are equal
/// exactly when they name the same kind, base URL, and organization, which is
/// the rule that two hosts cannot share an endpoint.
#[derive(Clone, Debug)]
pub struct ReviewHostEndpoint {
    kind: ReviewHostKind,
    base_url: Option<String>,
    organization: Option<String>,
    rest_base: Url,
    web_roots: Vec<String>,
}

impl PartialEq for ReviewHostEndpoint {
    fn eq(&self, other: &Self) -> bool {
        self.kind == other.kind
            && self.base_url == other.base_url
            && self.organization == other.organization
    }
}

impl Eq for ReviewHostEndpoint {}

impl ReviewHostEndpoint {
    /// Validate and normalise an endpoint typed by the operator.
    ///
    /// A cloud kind takes neither argument, `azure_devops` takes the
    /// organization, and every self-hosted kind takes the base URL.
    ///
    /// # Errors
    ///
    /// The first rule the input breaks.
    pub fn new(
        kind: ReviewHostKind,
        base_url: Option<&str>,
        organization: Option<&str>,
    ) -> Result<Self, EndpointRefusal> {
        let (base, organization) = if kind.takes_organization() {
            if base_url.is_some() {
                return Err(EndpointRefusal::BaseUrlNotAllowed);
            }
            let text = organization.ok_or(EndpointRefusal::OrganizationRequired)?;
            (None, Some(normalize_organization(text)?))
        } else if kind.is_self_hosted() {
            if organization.is_some() {
                return Err(EndpointRefusal::OrganizationNotAllowed);
            }
            let text = base_url.ok_or(EndpointRefusal::BaseUrlRequired)?;
            let canonical = normalize_base_url(text)?;
            if kind == ReviewHostKind::AzureDevOpsServer && canonical.segments == 0 {
                return Err(EndpointRefusal::CollectionRequired);
            }
            (Some(canonical.text), None)
        } else {
            if base_url.is_some() {
                return Err(EndpointRefusal::BaseUrlNotAllowed);
            }
            if organization.is_some() {
                return Err(EndpointRefusal::OrganizationNotAllowed);
            }
            (None, None)
        };
        let rest_text = rest_base_text(kind, base.as_deref(), organization.as_deref());
        let rest_base = Url::parse(&rest_text).map_err(|_| EndpointRefusal::InvalidHost)?;
        let web_roots = web_roots(kind, base.as_deref(), organization.as_deref());
        Ok(Self {
            kind,
            base_url: base,
            organization,
            rest_base,
            web_roots,
        })
    }

    /// Rebuild an endpoint from journal fields, which must already be
    /// canonical. A record that only passes after normalising is refused, so
    /// replay accepts no spelling the command would not have written.
    ///
    /// # Errors
    ///
    /// The refusal [`ReviewHostEndpoint::new`] gives, or
    /// [`EndpointRefusal::InvalidCharacter`] for a field that is valid but not
    /// canonical.
    pub fn from_record(
        kind: ReviewHostKind,
        base_url: Option<&str>,
        organization: Option<&str>,
    ) -> Result<Self, EndpointRefusal> {
        let endpoint = Self::new(kind, base_url, organization)?;
        if endpoint.base_url.as_deref() != base_url
            || endpoint.organization.as_deref() != organization
        {
            return Err(EndpointRefusal::InvalidCharacter);
        }
        Ok(endpoint)
    }

    /// The host's kind.
    pub const fn kind(&self) -> ReviewHostKind {
        self.kind
    }

    /// The canonical base URL of a self-hosted kind.
    pub fn base_url(&self) -> Option<&str> {
        self.base_url.as_deref()
    }

    /// The lower-case organization of an Azure DevOps Services host.
    pub fn organization(&self) -> Option<&str> {
        self.organization.as_deref()
    }

    /// The URL every request path is appended to. Its path has no trailing
    /// slash.
    pub const fn rest_base(&self) -> &Url {
        &self.rest_base
    }

    /// The REST origin as `scheme://host[:port]`: the one origin a token is
    /// ever sent to.
    pub fn rest_origin(&self) -> String {
        self.rest_base.origin().ascii_serialization()
    }

    /// The web addresses a pull request URL of this host starts with, each
    /// without a trailing slash.
    pub fn web_roots(&self) -> &[String] {
        &self.web_roots
    }

    /// The query parameter every request carries, if the kind has one.
    pub const fn fixed_query(&self) -> Option<(&'static str, &'static str)> {
        match self.kind {
            ReviewHostKind::AzureDevOps | ReviewHostKind::AzureDevOpsServer => {
                Some(("api-version", "7.1"))
            }
            _ => None,
        }
    }

    /// A short description for a list or a confirmation: the kind and what
    /// distinguishes the host, never a token.
    pub fn describe(&self) -> String {
        match (&self.organization, &self.base_url) {
            (Some(organization), _) => {
                format!("{} organization {organization}", self.kind.label())
            }
            (None, Some(base)) => format!("{} at {base}", self.kind.label()),
            (None, None) => self.kind.label().to_owned(),
        }
    }
}

/// Whether `name` is a valid host name: 1 to 32 characters of `[a-z0-9-]`
/// that start with a letter or digit.
pub fn valid_review_host_name(name: &str) -> bool {
    name.len() <= MAX_NAME_BYTES
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        && name
            .bytes()
            .next()
            .is_some_and(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
}

fn normalize_organization(text: &str) -> Result<String, EndpointRefusal> {
    if text.is_empty() {
        return Err(EndpointRefusal::Empty);
    }
    let lower = text.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let alphanumeric = |byte: &u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
    let inner = |byte: &u8| alphanumeric(byte) || *byte == b'-';
    if lower.len() > MAX_ORGANIZATION_BYTES
        || !bytes.iter().all(inner)
        || !bytes.first().is_some_and(alphanumeric)
        || !bytes.last().is_some_and(alphanumeric)
    {
        return Err(EndpointRefusal::InvalidOrganization);
    }
    Ok(lower)
}

/// A canonical base URL and how many path segments it has.
struct CanonicalBase {
    text: String,
    segments: usize,
}

fn normalize_base_url(text: &str) -> Result<CanonicalBase, EndpointRefusal> {
    if text.is_empty() {
        return Err(EndpointRefusal::Empty);
    }
    if text.len() > MAX_BASE_URL_BYTES {
        return Err(EndpointRefusal::TooLong);
    }
    if text.contains(['?', '#']) {
        return Err(EndpointRefusal::QueryOrFragment);
    }
    if !text.bytes().all(|byte| (0x21..=0x7e).contains(&byte)) || text.contains(['\\', '%']) {
        return Err(EndpointRefusal::InvalidCharacter);
    }
    let scheme = b"https://";
    let prefix = text.as_bytes().get(..scheme.len()).unwrap_or_default();
    if !prefix.eq_ignore_ascii_case(scheme) {
        return Err(EndpointRefusal::NotHttps);
    }
    let rest = text.get(scheme.len()..).unwrap_or_default();
    let (authority, path) = rest.find('/').map_or((rest, ""), |index| {
        (
            rest.get(..index).unwrap_or_default(),
            rest.get(index..).unwrap_or_default(),
        )
    });
    if authority.contains('@') {
        return Err(EndpointRefusal::UserInformation);
    }
    let (host, port) = split_authority(authority)?;
    let host = normalize_host(host)?;
    let segments = check_path(path)?;
    let mut canonical = format!("https://{host}");
    if let Some(port) = port {
        canonical.push(':');
        canonical.push_str(&port.to_string());
    }
    canonical.push_str(path);
    Ok(CanonicalBase {
        text: canonical,
        segments,
    })
}

/// Split `host[:port]`. The default port 443 is dropped. A bracketed host is
/// an IPv6 literal.
fn split_authority(authority: &str) -> Result<(&str, Option<u16>), EndpointRefusal> {
    if authority.starts_with('[') {
        return Err(EndpointRefusal::IpLiteral);
    }
    let Some((host, port)) = authority.rsplit_once(':') else {
        return Ok((authority, None));
    };
    if port.is_empty() || port.len() > 5 || !port.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(EndpointRefusal::InvalidPort);
    }
    let number: u16 = port.parse().map_err(|_| EndpointRefusal::InvalidPort)?;
    if number == 0 {
        return Err(EndpointRefusal::InvalidPort);
    }
    Ok((host, (number != 443).then_some(number)))
}

fn normalize_host(host: &str) -> Result<String, EndpointRefusal> {
    if host.is_empty() {
        return Err(EndpointRefusal::InvalidHost);
    }
    let host = host.to_ascii_lowercase();
    if host.len() > MAX_HOST_BYTES {
        return Err(EndpointRefusal::InvalidHost);
    }
    let labels: Vec<&str> = host.split('.').collect();
    for label in &labels {
        let bytes = label.as_bytes();
        let valid = !bytes.is_empty()
            && bytes.len() <= MAX_LABEL_BYTES
            && bytes
                .iter()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'-')
            && bytes.first() != Some(&b'-')
            && bytes.last() != Some(&b'-');
        if !valid {
            return Err(EndpointRefusal::InvalidHost);
        }
    }
    // The URL parser reads a name whose last label is all digits as an IPv4
    // address, in any of its short or integer notations, so such a name is an
    // IP literal here too.
    let numeric_last = labels
        .last()
        .is_some_and(|label| label.bytes().all(|byte| byte.is_ascii_digit()));
    if numeric_last {
        return Err(EndpointRefusal::IpLiteral);
    }
    // The parser also reads a hexadecimal last label (`0x1`) as part of an
    // IPv4 address, which the check above does not see. Ask it directly, so
    // only what it reads as a domain name is a DNS name here.
    let parsed =
        Url::parse(&format!("https://{host}")).map_err(|_| EndpointRefusal::InvalidHost)?;
    if parsed.domain().is_none() {
        return Err(EndpointRefusal::IpLiteral);
    }
    if labels.len() < 2
        || host == "localhost"
        || host.ends_with(".localhost")
        || host.ends_with(".local")
    {
        return Err(EndpointRefusal::LocalName);
    }
    Ok(host)
}

/// Check a path prefix and return its segment count. An empty path is the
/// root; a lone slash or a trailing slash is refused.
fn check_path(path: &str) -> Result<usize, EndpointRefusal> {
    if path.is_empty() {
        return Ok(0);
    }
    if path.ends_with('/') {
        return Err(EndpointRefusal::TrailingSlash);
    }
    let body = path.strip_prefix('/').unwrap_or_default();
    let mut count = 0_usize;
    for segment in body.split('/') {
        let valid = !segment.is_empty()
            && segment.len() <= MAX_SEGMENT_BYTES
            && segment != "."
            && segment != ".."
            && segment
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'));
        if !valid {
            return Err(EndpointRefusal::InvalidPath);
        }
        count = count.saturating_add(1);
    }
    if count > MAX_PATH_SEGMENTS {
        return Err(EndpointRefusal::InvalidPath);
    }
    Ok(count)
}

/// The text of the REST base for validated parts.
fn rest_base_text(kind: ReviewHostKind, base: Option<&str>, organization: Option<&str>) -> String {
    let base = base.unwrap_or_default();
    match kind {
        ReviewHostKind::GitHub => "https://api.github.com".to_owned(),
        ReviewHostKind::GitHubEnterprise => format!("{base}/api/v3"),
        ReviewHostKind::GitLab => "https://gitlab.com/api/v4".to_owned(),
        ReviewHostKind::GitLabSelfManaged => format!("{base}/api/v4"),
        ReviewHostKind::AzureDevOps => {
            format!("https://dev.azure.com/{}", organization.unwrap_or_default())
        }
        ReviewHostKind::AzureDevOpsServer => base.to_owned(),
        ReviewHostKind::BitbucketCloud => "https://api.bitbucket.org/2.0".to_owned(),
        ReviewHostKind::BitbucketDataCenter => format!("{base}/rest/api/1.0"),
    }
}

fn web_roots(kind: ReviewHostKind, base: Option<&str>, organization: Option<&str>) -> Vec<String> {
    let base = base.unwrap_or_default();
    match kind {
        ReviewHostKind::GitHub => vec!["https://github.com".to_owned()],
        ReviewHostKind::GitLab => vec!["https://gitlab.com".to_owned()],
        ReviewHostKind::BitbucketCloud => vec!["https://bitbucket.org".to_owned()],
        ReviewHostKind::GitHubEnterprise
        | ReviewHostKind::GitLabSelfManaged
        | ReviewHostKind::AzureDevOpsServer
        | ReviewHostKind::BitbucketDataCenter => vec![base.to_owned()],
        ReviewHostKind::AzureDevOps => {
            let organization = organization.unwrap_or_default();
            vec![
                format!("https://dev.azure.com/{organization}"),
                format!("https://{organization}.visualstudio.com"),
            ]
        }
    }
}

#[cfg(test)]
mod tests;
