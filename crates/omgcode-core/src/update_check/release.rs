//! What a release says, read from GitHub's release JSON, `SHA256SUMS`, and
//! the host's `os-release` file (ADR-0162). Nothing here touches the network
//! or the file system; every input is untrusted text with its own bound.

use std::fmt;

use serde::Deserialize;

use super::UpdateError;

/// Prefix of every package name: `omgcode-<version>-<suffix>`.
const NAME_PREFIX: &str = "omgcode-";
/// The checksum file every release must carry.
pub(super) const SUMS_NAME: &str = "SHA256SUMS";
/// Longest package name accepted.
const MAX_NAME_BYTES: usize = 128;
/// Most assets one release may list.
const MAX_ASSETS: usize = 200;
/// Largest package offered. The current packages are tens of MiB.
pub const MAX_PACKAGE_BYTES: u64 = 512 * 1024 * 1024;
/// Largest `SHA256SUMS` read.
pub(super) const MAX_SUMS_BYTES: u64 = 64 * 1024;
/// Longest `ID` or `VERSION_ID` read from `os-release`.
const MAX_OS_FIELD_BYTES: usize = 32;
/// Largest number one version component may have.
const MAX_VERSION_COMPONENT: u32 = 999_999;

/// A `MAJOR.MINOR.PATCH` version with no prefix, suffix, or leading zero.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct PackageVersion {
    major: u32,
    minor: u32,
    patch: u32,
}

impl PackageVersion {
    /// Parse `MAJOR.MINOR.PATCH`. `None` for anything else, including a
    /// leading zero, a sign, a pre-release suffix, or a component above
    /// 999,999.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split('.');
        let major = component(parts.next()?)?;
        let minor = component(parts.next()?)?;
        let patch = component(parts.next()?)?;
        if parts.next().is_some() {
            return None;
        }
        Some(Self {
            major,
            minor,
            patch,
        })
    }

    /// This build's version, from the workspace package version. The
    /// workspace version is a plain `MAJOR.MINOR.PATCH`, which a test checks;
    /// a build with any other version gets `None` and no update check.
    #[must_use]
    pub fn current() -> Option<Self> {
        Self::parse(env!("CARGO_PKG_VERSION"))
    }
}

impl fmt::Display for PackageVersion {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

fn component(text: &str) -> Option<u32> {
    let well_formed = !text.is_empty()
        && text.len() <= 6
        && text.bytes().all(|byte| byte.is_ascii_digit())
        && (text == "0" || !text.starts_with('0'));
    if !well_formed {
        return None;
    }
    text.parse::<u32>()
        .ok()
        .filter(|value| *value <= MAX_VERSION_COMPONENT)
}

/// What a package is, from the end of its name.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PackageKind {
    /// `windows-…​.zip`: the Windows archive.
    WindowsArchive,
    /// `….tar.gz`: a Linux archive.
    LinuxArchive,
    /// `….rpm`.
    Rpm,
    /// `….deb`.
    Deb,
    /// `….pkg.tar.zst`: an Arch Linux package.
    ArchPackage,
}

impl PackageKind {
    fn of(suffix: &str) -> Option<Self> {
        if suffix.starts_with("windows-") {
            return suffix
                .strip_suffix(".zip")
                .filter(|target| !target.is_empty())
                .map(|_| Self::WindowsArchive);
        }
        [Self::LinuxArchive, Self::Rpm, Self::Deb, Self::ArchPackage]
            .into_iter()
            .find(|kind| {
                let extension = kind.extension();
                suffix.len() > extension.len() && suffix.ends_with(extension)
            })
    }

    /// The whole file extension of this kind, such as `.pkg.tar.zst`.
    const fn extension(self) -> &'static str {
        match self {
            Self::WindowsArchive => ".zip",
            Self::LinuxArchive => ".tar.gz",
            Self::Rpm => ".rpm",
            Self::Deb => ".deb",
            Self::ArchPackage => ".pkg.tar.zst",
        }
    }

    /// The platform that installs this kind.
    #[must_use]
    pub const fn platform(self) -> HostPlatform {
        match self {
            Self::WindowsArchive => HostPlatform::Windows,
            Self::LinuxArchive | Self::Rpm | Self::Deb | Self::ArchPackage => HostPlatform::Linux,
        }
    }

    /// Whether a package manager installs this kind, rather than an archive
    /// the operator unpacks.
    const fn is_native_package(self) -> bool {
        matches!(self, Self::Rpm | Self::Deb | Self::ArchPackage)
    }
}

/// One package a release offers.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReleasePackage {
    /// The asset name, `omgcode-<version>-<suffix>`, checked against the
    /// name grammar. It is the only part of a download URL that comes from
    /// the release.
    pub name: String,
    /// The size GitHub reports. The download must have exactly this size.
    pub size: u64,
    /// What it is.
    pub kind: PackageKind,
}

impl ReleasePackage {
    /// The part of the name after the version, such as `fedora45-x86_64.rpm`.
    fn suffix(&self) -> &str {
        split_name(&self.name).map_or("", |(_, suffix)| suffix)
    }

    /// Whether the name's architecture, the last `-` part once its kind's
    /// whole extension is removed, is exactly `x86_64` or `amd64`, as in
    /// `fedora45-x86_64.rpm` or `ubuntu24.04-amd64.deb`. A name that does not
    /// end in its kind's extension has none.
    fn for_x86_64(&self) -> bool {
        self.suffix()
            .strip_suffix(self.kind.extension())
            .and_then(|target| target.rsplit('-').next())
            .is_some_and(|architecture| matches!(architecture, "x86_64" | "amd64"))
    }
}

/// The newest release, as its asset names describe it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LatestRelease {
    /// The one version every package names.
    pub version: PackageVersion,
    /// The packages of a known kind, in the order the release lists them.
    pub packages: Vec<ReleasePackage>,
}

impl LatestRelease {
    /// The packages that install on `platform`.
    #[must_use]
    pub fn packages_for(&self, platform: HostPlatform) -> Vec<&ReleasePackage> {
        self.packages
            .iter()
            .filter(|package| package.kind.platform() == platform)
            .collect()
    }

    /// The packages that install and run on `host`: its platform's, and only
    /// on an x86-64 host, the one architecture packaged, those built for it.
    #[must_use]
    pub fn packages_for_host(&self, host: &HostSystem) -> Vec<&ReleasePackage> {
        let Some(platform) = host.platform.filter(|_| host.x86_64) else {
            return Vec::new();
        };
        self.packages
            .iter()
            .filter(|package| package.kind.platform() == platform && package.for_x86_64())
            .collect()
    }

    /// The package of this exact name.
    #[must_use]
    pub fn package(&self, name: &str) -> Option<&ReleasePackage> {
        self.packages.iter().find(|package| package.name == name)
    }
}

/// An operating system that has packages.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HostPlatform {
    Windows,
    Linux,
}

/// The running system, for choosing which packages to offer.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HostSystem {
    /// `None` on a platform without packages.
    pub platform: Option<HostPlatform>,
    /// Whether this build runs on x86-64, the only architecture packaged.
    pub x86_64: bool,
    /// On Linux, `ID` and `VERSION_ID` from `os-release` joined as the
    /// package names spell them, such as `fedora45` or `arch`.
    pub linux_release: Option<String>,
}

/// The package that suits `host` best: on Windows its archive, on Linux the
/// package manager's package named for its distribution release, or else
/// that release's archive. `None` when nothing is named for the host, so the
/// operator chooses.
#[must_use]
pub fn recommended<'a>(
    packages: &[&'a ReleasePackage],
    host: &HostSystem,
) -> Option<&'a ReleasePackage> {
    if !host.x86_64 {
        return None;
    }
    let suits = |package: &&&ReleasePackage| {
        package.for_x86_64() && Some(package.kind.platform()) == host.platform
    };
    match host.platform? {
        HostPlatform::Windows => packages.iter().find(suits).copied(),
        HostPlatform::Linux => {
            let release = host.linux_release.as_deref()?;
            let named = |package: &&&ReleasePackage| {
                suits(package)
                    && package
                        .suffix()
                        .strip_prefix(release)
                        .is_some_and(|rest| rest.starts_with('-'))
            };
            packages
                .iter()
                .find(|package| named(package) && package.kind.is_native_package())
                .or_else(|| packages.iter().find(named))
                .copied()
        }
    }
}

/// The distribution release named in `os-release` text, as `ID` and
/// `VERSION_ID` joined, such as `fedora45`, `ubuntu24.04`, or `arch` (whose
/// `VERSION_ID` is only an image date, so it is left out, as the package
/// scripts do). `None` without an acceptable `ID`.
#[must_use]
pub fn linux_release_name(os_release: &str) -> Option<String> {
    let mut id = None;
    let mut version = None;
    for line in os_release.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let slot = match key.trim() {
            "ID" => &mut id,
            "VERSION_ID" => &mut version,
            _ => continue,
        };
        *slot = os_field(value);
    }
    let id = id?;
    if id == "arch" {
        return Some(id);
    }
    Some(format!("{id}{}", version.unwrap_or_default()))
}

/// One `os-release` value without its quotes, if it is short and uses only
/// lowercase letters, digits, `.`, `_`, and `-`.
fn os_field(value: &str) -> Option<String> {
    let value = value.trim();
    let unquoted = ['"', '\'']
        .into_iter()
        .find_map(|quote| {
            value
                .strip_prefix(quote)
                .and_then(|rest| rest.strip_suffix(quote))
        })
        .unwrap_or(value);
    let acceptable = !unquoted.is_empty()
        && unquoted.len() <= MAX_OS_FIELD_BYTES
        && unquoted.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'.' | b'_' | b'-')
        });
    acceptable.then(|| unquoted.to_owned())
}

/// Split `omgcode-<version>-<suffix>` into its version and suffix, if the
/// name follows the grammar: at most 128 bytes, and a suffix that starts with
/// a lowercase letter or digit and holds only those, `.`, `_`, and `-`.
pub(super) fn split_name(name: &str) -> Option<(PackageVersion, &str)> {
    if name.len() > MAX_NAME_BYTES {
        return None;
    }
    let rest = name.strip_prefix(NAME_PREFIX)?;
    let (version, suffix) = rest.split_once('-')?;
    let version = PackageVersion::parse(version)?;
    let first = suffix.bytes().next()?;
    let grammar = (first.is_ascii_lowercase() || first.is_ascii_digit())
        && suffix.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'.' | b'_' | b'-')
        })
        && !suffix.contains("..");
    grammar.then_some((version, suffix))
}

/// The fields read from GitHub's release object. Every other field is
/// ignored.
#[derive(Deserialize)]
struct ReleaseJson {
    assets: Vec<AssetJson>,
}

#[derive(Deserialize)]
struct AssetJson {
    name: String,
    size: u64,
    state: String,
}

/// Read a release from GitHub's `releases/tags/latest` JSON.
///
/// Every asset named `omgcode-…` must follow the name grammar and name the
/// same version, and be fully uploaded; `SHA256SUMS` must be present. A
/// package of an unknown kind is left out. Other assets are ignored.
///
/// # Errors
///
/// [`UpdateError::ReleaseUnreadable`] with the reason.
pub(super) fn parse_release(body: &[u8]) -> Result<LatestRelease, UpdateError> {
    let release: ReleaseJson = serde_json::from_slice(body)
        .map_err(|_| UpdateError::ReleaseUnreadable("the release is not the expected JSON"))?;
    if release.assets.len() > MAX_ASSETS {
        return Err(UpdateError::ReleaseUnreadable(
            "the release lists too many files",
        ));
    }
    let mut version = None;
    let mut packages = Vec::new();
    let mut sums = false;
    for asset in release.assets {
        let uploaded = asset.state == "uploaded";
        if asset.name == SUMS_NAME {
            if !uploaded || asset.size > MAX_SUMS_BYTES {
                return Err(UpdateError::ReleaseUnreadable("SHA256SUMS is not usable"));
            }
            sums = true;
            continue;
        }
        if !asset.name.starts_with(NAME_PREFIX) {
            continue;
        }
        let (named, suffix) = split_name(&asset.name).ok_or(UpdateError::ReleaseUnreadable(
            "a package is not named omgcode-<version>-<platform>",
        ))?;
        if *version.get_or_insert(named) != named {
            return Err(UpdateError::ReleaseUnreadable(
                "the packages name more than one version",
            ));
        }
        if !uploaded {
            return Err(UpdateError::ReleaseUnreadable(
                "a package is still being uploaded",
            ));
        }
        if asset.size == 0 || asset.size > MAX_PACKAGE_BYTES {
            return Err(UpdateError::ReleaseUnreadable(
                "a package is empty or too large",
            ));
        }
        if let Some(kind) = PackageKind::of(suffix) {
            packages.push(ReleasePackage {
                name: asset.name,
                size: asset.size,
                kind,
            });
        }
    }
    let version = version.ok_or(UpdateError::ReleaseUnreadable(
        "the release has no packages",
    ))?;
    if !sums {
        return Err(UpdateError::ReleaseUnreadable(
            "the release has no SHA256SUMS",
        ));
    }
    if packages.is_empty() {
        return Err(UpdateError::ReleaseUnreadable(
            "the release has no packages",
        ));
    }
    Ok(LatestRelease { version, packages })
}

/// The SHA-256 that `sha256sum` output lists for `name`, as 64 lowercase
/// hexadecimal digits. A line is `<digest>  <name>` (text mode) or
/// `<digest> *<name>` (binary mode). `None` when no line names it, or when
/// two lines name it with different digests.
pub(super) fn checksum_for(sums: &[u8], name: &str) -> Option<String> {
    let text = std::str::from_utf8(sums).ok()?;
    let mut found: Option<&str> = None;
    for line in text.lines() {
        let Some((digest, rest)) = line.split_once(' ') else {
            continue;
        };
        let listed = rest.strip_prefix(' ').or_else(|| rest.strip_prefix('*'));
        if listed != Some(name) {
            continue;
        }
        let digest_ok = digest.len() == 64
            && digest
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
        if !digest_ok {
            return None;
        }
        match found {
            Some(earlier) if earlier != digest => return None,
            _ => found = Some(digest),
        }
    }
    found.map(str::to_owned)
}
