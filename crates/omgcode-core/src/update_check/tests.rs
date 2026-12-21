use super::*;
use std::collections::HashMap;
use std::io::Read;
use std::net::TcpStream;
use std::thread::{self, JoinHandle};

use crate::test_support::{await_client_close, bind_fixture_listener};

const MAX_REQUEST_HEADER_BYTES: usize = 16 * 1024;
const VERSION: &str = "9.8.7";

/// One response the fixture gives for a path.
#[derive(Clone)]
struct Reply {
    status: u16,
    headers: String,
    body: Vec<u8>,
}

impl Reply {
    fn ok(body: impl Into<Vec<u8>>) -> Self {
        Self {
            status: 200,
            headers: String::new(),
            body: body.into(),
        }
    }

    fn redirect(location: &str) -> Self {
        Self {
            status: 302,
            headers: format!("Location: {location}\r\n"),
            body: Vec::new(),
        }
    }
}

/// A loopback HTTP server that answers `connections` requests, one per
/// connection, from a table of paths, and records each request head.
struct Fixture {
    base: Url,
    task: JoinHandle<Vec<String>>,
}

impl Fixture {
    fn start(connections: usize, routes: HashMap<String, Reply>) -> Self {
        let listener = bind_fixture_listener();
        let address = listener.local_addr().expect("fixture address");
        let task = thread::spawn(move || {
            let mut heads = Vec::new();
            for _ in 0..connections {
                let (mut stream, _) = listener.accept().expect("fixture accept");
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .expect("read timeout");
                let head = read_head(&mut stream);
                let path = head
                    .split_whitespace()
                    .nth(1)
                    .expect("request path")
                    .to_owned();
                let reply = routes.get(&path).cloned().unwrap_or(Reply {
                    status: 404,
                    headers: String::new(),
                    body: Vec::new(),
                });
                let response = format!(
                    "HTTP/1.1 {} X\r\nContent-Length: {}\r\nConnection: close\r\n{}\r\n",
                    reply.status,
                    reply.body.len(),
                    reply.headers
                );
                stream.write_all(response.as_bytes()).expect("write head");
                // A client that refuses the body by its declared length closes
                // the connection while this is still being written; that reset
                // is what such a test expects, not a fixture failure.
                let _ = stream.write_all(&reply.body);
                await_client_close(&mut stream);
                heads.push(head);
            }
            heads
        });
        let base = Url::parse(&format!("http://{address}/")).expect("base url");
        Self { base, task }
    }

    fn source(&self) -> UpdateSource {
        UpdateSource::loopback(&self.base, Duration::from_secs(10))
    }

    fn finish(self) -> Vec<String> {
        let deadline = Instant::now() + Duration::from_secs(15);
        while !self.task.is_finished() {
            assert!(Instant::now() < deadline, "fixture finished in time");
            thread::sleep(Duration::from_millis(2));
        }
        self.task.join().expect("fixture joined")
    }
}

fn read_head(stream: &mut TcpStream) -> String {
    let mut bytes = Vec::new();
    let mut buffer = [0u8; 1024];
    while bytes.len() < MAX_REQUEST_HEADER_BYTES {
        let read = stream.read(&mut buffer).expect("read request");
        if read == 0 {
            break;
        }
        bytes.extend_from_slice(&buffer[..read]);
        if bytes.windows(4).any(|window| window == b"\r\n\r\n") {
            break;
        }
    }
    String::from_utf8(bytes).expect("request head is UTF-8")
}

fn asset(name: &str, size: usize) -> String {
    format!(
        r#"{{"name":"{name}","size":{size},"state":"uploaded","browser_download_url":"https://example.invalid/{name}"}}"#
    )
}

fn release_json(assets: &[String]) -> String {
    format!(
        r#"{{"tag_name":"latest","draft":false,"prerelease":true,"assets":[{}]}}"#,
        assets.join(",")
    )
}

fn digest(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

fn package_name(suffix: &str) -> String {
    format!("omgcode-{VERSION}-{suffix}")
}

/// A release with a Windows archive and two Linux packages, the package
/// bodies, and the matching `SHA256SUMS`.
fn standard_release() -> (String, HashMap<String, Vec<u8>>, String) {
    let mut bodies = HashMap::new();
    for (suffix, body) in [
        ("windows-x86_64.zip", b"windows archive".to_vec()),
        ("fedora45-x86_64.rpm", b"fedora package".to_vec()),
        ("ubuntu-x86_64.tar.gz", b"ubuntu archive".to_vec()),
    ] {
        bodies.insert(package_name(suffix), body);
    }
    let mut names: Vec<&String> = bodies.keys().collect();
    names.sort();
    let sums: String = names
        .iter()
        .map(|name| format!("{}  {name}\n", digest(&bodies[*name])))
        .collect();
    let mut assets: Vec<String> = names
        .iter()
        .map(|name| asset(name, bodies[*name].len()))
        .collect();
    assets.push(asset("SHA256SUMS", sums.len()));
    (release_json(&assets), bodies, sums)
}

#[test]
fn the_production_source_is_github_over_https() {
    let source = UpdateSource::github().expect("constant addresses parse");
    assert_eq!(source.api_url.as_str(), RELEASE_API_URL);
    assert_eq!(source.api_url.scheme(), "https");
    assert_eq!(source.download_base.as_str(), DOWNLOAD_BASE_URL);
    assert!(!source.allow_http);
    let target = source
        .package_url(&package_name("windows-x86_64.zip"))
        .expect("url");
    assert_eq!(
        target.as_str(),
        format!("{DOWNLOAD_BASE_URL}omgcode-{VERSION}-windows-x86_64.zip")
    );
}

#[test]
fn this_build_has_a_plain_version() {
    assert!(PackageVersion::current().is_some());
}

#[test]
fn versions_parse_strictly_and_compare_numerically() {
    let parse = |text| PackageVersion::parse(text);
    assert!(parse("0.101.3") < parse("0.102.0"));
    assert!(parse("0.9.0") < parse("0.10.0"));
    assert!(parse("1.0.0") > parse("0.999.999"));
    assert_eq!(
        parse("0.0.0").map(|v| v.to_string()),
        Some("0.0.0".to_owned())
    );
    for refused in [
        "",
        "1",
        "1.2",
        "1.2.3.4",
        "01.2.3",
        "1.02.3",
        "v1.2.3",
        "1.2.3-rc1",
        "+1.2.3",
        "1.2.",
        "1..3",
        "1000000.0.0",
        "1.2.x",
        " 1.2.3",
    ] {
        assert_eq!(parse(refused), None, "{refused:?} is refused");
    }
}

#[test]
fn a_release_is_read_from_its_asset_names() {
    let (json, _, _) = standard_release();
    let release = parse_release(json.as_bytes()).expect("release");
    assert_eq!(release.version.to_string(), VERSION);
    assert_eq!(release.packages.len(), 3);
    let windows = release.packages_for(HostPlatform::Windows);
    assert_eq!(windows.len(), 1);
    assert_eq!(windows[0].kind, PackageKind::WindowsArchive);
    assert_eq!(release.packages_for(HostPlatform::Linux).len(), 2);
}

#[test]
fn unrelated_assets_and_unknown_kinds_are_left_out() {
    let assets = [
        asset(&package_name("windows-x86_64.zip"), 10),
        asset(&package_name("macos-arm64.dmg"), 10),
        asset("notes.txt", 10),
        asset("SHA256SUMS", 100),
    ];
    let release = parse_release(release_json(&assets).as_bytes()).expect("release");
    let names: Vec<&str> = release.packages.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, [package_name("windows-x86_64.zip")]);
}

#[test]
fn a_release_that_is_not_one_version_is_refused() {
    let sums = asset("SHA256SUMS", 100);
    let cases = [
        // Two versions.
        vec![
            asset("omgcode-1.0.0-windows-x86_64.zip", 10),
            asset("omgcode-1.0.1-fedora45-x86_64.rpm", 10),
            sums.clone(),
        ],
        // A package without a version, as builds before ADR-0162 named them.
        vec![asset("omgcode-windows-x86_64.zip", 10), sums.clone()],
        // A name outside the grammar.
        vec![asset("omgcode-1.0.0-Windows.zip", 10), sums.clone()],
        vec![asset("omgcode-1.0.0-a/../b.zip", 10), sums.clone()],
        vec![asset("omgcode-1.0.0-a%2fb.deb", 10), sums.clone()],
        // No checksums.
        vec![asset("omgcode-1.0.0-windows-x86_64.zip", 10)],
        // No packages.
        vec![sums.clone()],
        // An empty or oversized package.
        vec![asset("omgcode-1.0.0-windows-x86_64.zip", 0), sums.clone()],
        vec![
            format!(
                r#"{{"name":"omgcode-1.0.0-windows-x86_64.zip","size":{},"state":"uploaded"}}"#,
                MAX_PACKAGE_BYTES + 1
            ),
            sums.clone(),
        ],
        // A package still uploading.
        vec![
            r#"{"name":"omgcode-1.0.0-windows-x86_64.zip","size":10,"state":"starter"}"#.to_owned(),
            sums,
        ],
    ];
    for assets in cases {
        let json = release_json(&assets);
        assert!(
            matches!(
                parse_release(json.as_bytes()),
                Err(UpdateError::ReleaseUnreadable(_))
            ),
            "{json} is refused"
        );
    }
    for body in ["", "[]", "{}", r#"{"assets":7}"#] {
        assert!(
            parse_release(body.as_bytes()).is_err(),
            "{body:?} is refused"
        );
    }
}

#[test]
fn checksums_are_found_by_exact_name() {
    let a = "a".repeat(64);
    let b = "b".repeat(64);
    let sums = format!("{a}  omgcode-1.0.0-x.zip\n{b} *omgcode-1.0.0-y.rpm\n");
    assert_eq!(
        checksum_for(sums.as_bytes(), "omgcode-1.0.0-x.zip"),
        Some(a.clone())
    );
    assert_eq!(
        checksum_for(sums.as_bytes(), "omgcode-1.0.0-y.rpm"),
        Some(b.clone())
    );
    assert_eq!(checksum_for(sums.as_bytes(), "omgcode-1.0.0-x"), None);
    assert_eq!(checksum_for(sums.as_bytes(), "x.zip"), None);
    let conflicting = format!("{a}  n\n{b}  n\n");
    assert_eq!(checksum_for(conflicting.as_bytes(), "n"), None);
    let repeated = format!("{a}  n\n{a}  n\n");
    assert_eq!(checksum_for(repeated.as_bytes(), "n"), Some(a));
    let upper = format!("{}  n\n", "A".repeat(64));
    assert_eq!(checksum_for(upper.as_bytes(), "n"), None);
    assert_eq!(checksum_for(b"abc  n\n", "n"), None);
    assert_eq!(checksum_for(&[0xff, 0xfe], "n"), None);
}

#[test]
fn the_distribution_release_is_read_from_os_release() {
    let fedora = "NAME=\"Fedora Linux\"\nID=fedora\nVERSION_ID=45\n";
    assert_eq!(linux_release_name(fedora).as_deref(), Some("fedora45"));
    let ubuntu = "ID=ubuntu\nVERSION_ID=\"24.04\"\nID_LIKE=debian\n";
    assert_eq!(linux_release_name(ubuntu).as_deref(), Some("ubuntu24.04"));
    let leap = "ID='opensuse-leap'\nVERSION_ID='16.0'\n";
    assert_eq!(
        linux_release_name(leap).as_deref(),
        Some("opensuse-leap16.0")
    );
    let arch = "ID=arch\nVERSION_ID=20261201.0.123\n";
    assert_eq!(linux_release_name(arch).as_deref(), Some("arch"));
    assert_eq!(linux_release_name("VERSION_ID=1\n"), None);
    assert_eq!(linux_release_name("ID=\"Bad Name\"\n"), None);
    assert_eq!(linux_release_name("ID=../x\n"), None);
}

#[test]
fn only_a_hosts_platform_and_architecture_are_offered() {
    let names = [
        "windows-x86_64.zip",
        "fedora45-x86_64.rpm",
        "fedora45-aarch64.rpm",
        "ubuntu24.04-amd64.deb",
        // Only an exact architecture part counts.
        "windows-notamd64.zip",
        "fedora45-armamd64.rpm",
        "fedora45-x86_64x.rpm",
        "x86_64-fedora45-arm64.rpm",
        "fedora45-x86_64.debug.rpm",
        "windows-x86_64.exe.zip",
    ];
    let assets: Vec<String> = names
        .iter()
        .map(|suffix| asset(&package_name(suffix), 10))
        .chain([asset("SHA256SUMS", 100)])
        .collect();
    let release = parse_release(release_json(&assets).as_bytes()).expect("release");
    let offered = |platform, x86_64| {
        let host = HostSystem {
            platform,
            x86_64,
            linux_release: Some("fedora45".to_owned()),
        };
        release
            .packages_for_host(&host)
            .iter()
            .map(|package| package.name.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        offered(Some(HostPlatform::Linux), true),
        [
            package_name("fedora45-x86_64.rpm"),
            package_name("ubuntu24.04-amd64.deb")
        ]
    );
    assert_eq!(
        offered(Some(HostPlatform::Windows), true),
        [package_name("windows-x86_64.zip")]
    );
    // Nothing is packaged for another architecture or platform.
    assert!(offered(Some(HostPlatform::Linux), false).is_empty());
    assert!(offered(Some(HostPlatform::Windows), false).is_empty());
    assert!(offered(None, true).is_empty());
}

#[test]
fn the_recommended_package_suits_the_host() {
    let names = [
        "windows-x86_64.zip",
        "ubuntu-x86_64.tar.gz",
        "fedora44-x86_64.tar.gz",
        "fedora44-x86_64.rpm",
        "fedora45-x86_64.rpm",
        "ubuntu24.04-amd64.deb",
        "arch-x86_64.pkg.tar.zst",
    ];
    let assets: Vec<String> = names
        .iter()
        .map(|suffix| asset(&package_name(suffix), 10))
        .chain([asset("SHA256SUMS", 100)])
        .collect();
    let release = parse_release(release_json(&assets).as_bytes()).expect("release");
    let pick = |platform, release_name: Option<&str>, x86_64| {
        let host = HostSystem {
            platform,
            x86_64,
            linux_release: release_name.map(str::to_owned),
        };
        let offered = platform.map_or_else(Vec::new, |p| release.packages_for(p));
        recommended(&offered, &host).map(|package| package.name.clone())
    };
    let linux = Some(HostPlatform::Linux);
    assert_eq!(
        pick(Some(HostPlatform::Windows), None, true),
        Some(package_name("windows-x86_64.zip"))
    );
    assert_eq!(
        pick(linux, Some("fedora44"), true),
        Some(package_name("fedora44-x86_64.rpm"))
    );
    assert_eq!(
        pick(linux, Some("ubuntu24.04"), true),
        Some(package_name("ubuntu24.04-amd64.deb"))
    );
    assert_eq!(
        pick(linux, Some("arch"), true),
        Some(package_name("arch-x86_64.pkg.tar.zst"))
    );
    // `fedora4` must not match `fedora44-…`.
    assert_eq!(pick(linux, Some("fedora4"), true), None);
    assert_eq!(
        pick(linux, Some("ubuntu"), true),
        Some(package_name("ubuntu-x86_64.tar.gz"))
    );
    assert_eq!(pick(linux, Some("gentoo"), true), None);
    assert_eq!(pick(linux, None, true), None);
    assert_eq!(pick(Some(HostPlatform::Windows), None, false), None);
    assert_eq!(pick(None, None, true), None);
}

#[test]
fn a_check_reads_the_release_with_fixed_headers_and_no_credential() {
    let (json, _, _) = standard_release();
    let routes = HashMap::from([("/api/latest".to_owned(), Reply::ok(json))]);
    let fixture = Fixture::start(1, routes);
    let release = check_latest(&fixture.source()).expect("checked");
    assert_eq!(release.version.to_string(), VERSION);
    let heads = fixture.finish();
    let head = heads[0].to_ascii_lowercase();
    assert!(head.starts_with("get /api/latest http/1.1\r\n"), "{head}");
    assert!(head.contains("user-agent: omgcode/"), "{head}");
    assert!(head.contains("x-github-api-version: 2022-11-28"), "{head}");
    assert!(!head.contains("authorization"), "{head}");
    assert!(!head.contains("cookie"), "{head}");
}

#[test]
fn a_check_follows_no_redirect_and_reports_a_status() {
    let routes = HashMap::from([("/api/latest".to_owned(), Reply::redirect("/api/elsewhere"))]);
    let fixture = Fixture::start(1, routes);
    assert!(matches!(
        check_latest(&fixture.source()),
        Err(UpdateError::Redirect)
    ));
    fixture.finish();

    let fixture = Fixture::start(1, HashMap::new());
    assert!(matches!(
        check_latest(&fixture.source()),
        Err(UpdateError::Status(404))
    ));
    fixture.finish();
}

#[test]
fn lookups_that_outlive_their_check_are_capped_for_the_whole_process() {
    // Every production source counts against one limit.
    let first = UpdateSource::github().expect("source");
    let second = UpdateSource::github().expect("source");
    assert!(Arc::ptr_eq(&first.lookups, &second.lookups));
    // With the limit taken, as by lookups a stalled resolver never answered,
    // a check fails at once and starts no other.
    let base = Url::parse("http://update-check.invalid/").expect("base");
    let source = UpdateSource::loopback(&base, Duration::from_secs(5));
    let held: Vec<_> = (0..MAX_LOOKUPS)
        .map(|_| source.lookups.try_start().expect("permit"))
        .collect();
    let started = Instant::now();
    assert!(matches!(check_latest(&source), Err(UpdateError::Transport)));
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(source.lookups.running(), MAX_LOOKUPS);
    drop(held);
    assert_eq!(source.lookups.running(), 0);
}

#[test]
fn an_oversized_release_is_refused() {
    let big = format!(
        r#"{{"assets":[],"padding":"{}"}}"#,
        "x".repeat(usize::try_from(MAX_RELEASE_BYTES).expect("fits"))
    );
    let routes = HashMap::from([("/api/latest".to_owned(), Reply::ok(big))]);
    let fixture = Fixture::start(1, routes);
    assert!(matches!(
        check_latest(&fixture.source()),
        Err(UpdateError::TooLarge)
    ));
    fixture.finish();
}

#[test]
fn a_package_name_that_would_leave_the_release_folder_is_not_fetched() {
    let fixture = Fixture::start(0, HashMap::new());
    let folder = tempfile::tempdir().expect("folder");
    for name in [
        "https://attacker.example/file",
        "//attacker.example/file",
        "../other",
        "omgcode-1.0.0-x/../../evil",
        "omgcode-1.0.0-a?b",
        "omgcode-1.0.0-fedora45-x86_64.rpm#x",
        "omgcode-1.0.0-%2e%2e",
        "other-1.0.0-fedora45-x86_64.rpm",
    ] {
        // Built by a caller, not by `parse_release`, which refuses these.
        let release = LatestRelease {
            version: PackageVersion::parse("1.0.0").expect("version"),
            packages: vec![ReleasePackage {
                name: name.to_owned(),
                size: 1,
                kind: PackageKind::Rpm,
            }],
        };
        assert!(
            matches!(
                download_package(&fixture.source(), &release, name, &folder.path().join("x")),
                Err(UpdateError::UnknownPackage)
            ),
            "{name}"
        );
    }
    assert!(fixture.finish().is_empty(), "no request was sent");
    assert_eq!(fs::read_dir(folder.path()).expect("list").count(), 0);
}

/// Routes for a download of `name`: `SHA256SUMS` and the package, each
/// behind one redirect to a `storage/` path, as GitHub serves them.
fn download_routes(name: &str, body: &[u8], sums: &str) -> HashMap<String, Reply> {
    HashMap::from([
        (
            "/download/SHA256SUMS".to_owned(),
            Reply::redirect("/storage/sums"),
        ),
        ("/storage/sums".to_owned(), Reply::ok(sums)),
        (
            format!("/download/{name}"),
            Reply::redirect("/storage/package"),
        ),
        ("/storage/package".to_owned(), Reply::ok(body.to_vec())),
    ])
}

#[test]
fn a_download_is_checked_and_saved_at_the_destination() {
    let (json, bodies, sums) = standard_release();
    let release = parse_release(json.as_bytes()).expect("release");
    let name = package_name("fedora45-x86_64.rpm");
    let body = bodies[&name].clone();
    let fixture = Fixture::start(4, download_routes(&name, &body, &sums));
    let folder = tempfile::tempdir().expect("folder");
    let destination = folder.path().join("chosen.rpm");
    // The operator confirmed replacing an existing file in the save dialog.
    // `fs::rename` replaces it on Windows too (`MoveFileExW` with
    // `MOVEFILE_REPLACE_EXISTING`), and this test runs on both.
    fs::write(&destination, b"an older file").expect("older file");
    let report =
        download_package(&fixture.source(), &release, &name, &destination).expect("downloaded");
    assert_eq!(report.bytes, u64::try_from(body.len()).expect("fits"));
    assert_eq!(report.sha256, digest(&body));
    assert_eq!(fs::read(&destination).expect("saved"), body);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&destination)
            .expect("metadata")
            .permissions()
            .mode();
        assert_eq!(
            mode & 0o777,
            0o600,
            "only the operator can read the package"
        );
    }
    let left: Vec<_> = fs::read_dir(folder.path()).expect("list").collect();
    assert_eq!(left.len(), 1, "no temporary file is left");
    let paths: Vec<String> = fixture
        .finish()
        .iter()
        .map(|head| head.split_whitespace().nth(1).expect("path").to_owned())
        .collect();
    assert_eq!(
        paths,
        [
            "/download/SHA256SUMS".to_owned(),
            "/storage/sums".to_owned(),
            format!("/download/{name}"),
            "/storage/package".to_owned(),
        ]
    );
}

fn assert_download_fails(
    routes: HashMap<String, Reply>,
    connections: usize,
    check: impl Fn(&UpdateError) -> bool,
) {
    let (json, _, _) = standard_release();
    let release = parse_release(json.as_bytes()).expect("release");
    let name = package_name("fedora45-x86_64.rpm");
    let fixture = Fixture::start(connections, routes);
    let folder = tempfile::tempdir().expect("folder");
    let destination = folder.path().join("chosen.rpm");
    let error = download_package(&fixture.source(), &release, &name, &destination)
        .expect_err("the download fails");
    assert!(check(&error), "unexpected error {error:?}");
    assert_eq!(
        fs::read_dir(folder.path()).expect("list").count(),
        0,
        "nothing is left in the folder"
    );
    fixture.finish();
}

#[test]
fn a_download_with_another_digest_is_not_saved() {
    let (_, bodies, sums) = standard_release();
    let name = package_name("fedora45-x86_64.rpm");
    let mut body = bodies[&name].clone();
    body[0] ^= 1;
    assert_download_fails(download_routes(&name, &body, &sums), 4, |error| {
        matches!(error, UpdateError::ChecksumMismatch)
    });
}

#[test]
fn a_download_of_another_size_is_not_saved() {
    let (_, bodies, sums) = standard_release();
    let name = package_name("fedora45-x86_64.rpm");
    let mut longer = bodies[&name].clone();
    longer.push(b'!');
    assert_download_fails(download_routes(&name, &longer, &sums), 4, |error| {
        matches!(error, UpdateError::SizeMismatch)
    });
    let mut shorter = bodies[&name].clone();
    shorter.pop();
    assert_download_fails(download_routes(&name, &shorter, &sums), 4, |error| {
        matches!(error, UpdateError::SizeMismatch)
    });
}

#[test]
fn a_package_missing_from_the_checksums_is_not_fetched() {
    let (_, bodies, _) = standard_release();
    let name = package_name("fedora45-x86_64.rpm");
    let sums = format!("{}  {}\n", "a".repeat(64), package_name("other.zip"));
    // Only the two checksum requests arrive.
    assert_download_fails(download_routes(&name, &bodies[&name], &sums), 2, |error| {
        matches!(error, UpdateError::ChecksumMissing)
    });
}

#[test]
fn a_redirect_to_another_host_is_refused() {
    let (_, bodies, sums) = standard_release();
    let name = package_name("fedora45-x86_64.rpm");
    let mut routes = download_routes(&name, &bodies[&name], &sums);
    routes.insert(
        "/download/SHA256SUMS".to_owned(),
        Reply::redirect("http://localhost.invalid/sums"),
    );
    assert_download_fails(routes, 1, |error| matches!(error, UpdateError::Redirect));
}

#[test]
fn a_redirect_loop_ends() {
    let routes = HashMap::from([(
        "/download/SHA256SUMS".to_owned(),
        Reply::redirect("/download/SHA256SUMS"),
    )]);
    assert_download_fails(routes, MAX_REDIRECTS + 1, |error| {
        matches!(error, UpdateError::Redirect)
    });
}

#[test]
fn only_a_listed_package_is_downloaded() {
    let (json, _, _) = standard_release();
    let release = parse_release(json.as_bytes()).expect("release");
    let source = UpdateSource::github().expect("source");
    let folder = tempfile::tempdir().expect("folder");
    for name in ["SHA256SUMS", "omgcode-9.8.7-other.zip", "../x", ""] {
        assert!(matches!(
            download_package(&source, &release, name, &folder.path().join("x")),
            Err(UpdateError::UnknownPackage)
        ));
    }
}

#[test]
fn production_redirects_stay_on_github_over_https() {
    let source = UpdateSource::github().expect("source");
    let allows = |url: &str| source.allows_redirect(&Url::parse(url).expect("url"));
    assert!(allows("https://github.com/x"));
    assert!(allows("https://objects.githubusercontent.com/x?sig=1"));
    assert!(allows("https://release-assets.githubusercontent.com/x"));
    assert!(!allows("http://github.com/x"));
    assert!(!allows("https://github.com:8443/x"));
    assert!(!allows("https://user@github.com/x"));
    assert!(!allows("https://evil.github.com.example/x"));
    assert!(!allows("https://githubusercontent.com/x"));
    assert!(!allows("https://api.github.com/x"));
}

#[test]
fn error_messages_hold_no_path() {
    let error = UpdateError::Write(io::Error::new(
        io::ErrorKind::PermissionDenied,
        "/home/someone/secret/path",
    ));
    assert_eq!(error.code(), "update_write_failed");
    assert!(!error.display_message().contains("/home"));
}

/// The GitHub release client refuses a self-signed certificate and offers
/// TLS 1.2 or later only (ADR-0173, CASA 4.1.1 and 4.1.2).
#[test]
fn the_update_client_refuses_an_untrusted_certificate() {
    let source = UpdateSource::github().expect("source");
    crate::test_support::assert_refuses_untrusted_certificate(|| source.client(CHECK_TIMEOUT));
}
