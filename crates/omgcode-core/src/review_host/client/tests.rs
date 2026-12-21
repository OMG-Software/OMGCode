//! The review host client against loopback fixtures: the request it sends, the
//! redirect rule, the body bounds, the address policy, the time limits, and
//! the one rule that matters most, that the token goes to one origin only.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::TryLockError;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use super::*;
use crate::review_host::TokenScheme;
use crate::test_support::{await_client_close, bind_fixture_listener};

const TOKEN: &str = "tok_SECRET_123";
/// The deadline of a test that is not about time.
const CEILING: Duration = Duration::from_secs(20);
const FIXTURE_WAIT: Duration = Duration::from_secs(10);
const MAX_HEAD_BYTES: usize = 16 * 1024;

fn secret(text: &str) -> Secret {
    Secret::new(text.as_bytes().to_vec()).expect("secret")
}

// ---------------------------------------------------------------------------
// Loopback fixture
// ---------------------------------------------------------------------------

/// What the fixture sends for one connection.
enum Reply {
    /// A complete response framed by `Content-Length`.
    Full {
        status: u16,
        headers: Vec<(&'static str, String)>,
        body: Vec<u8>,
    },
    /// A response with no `Content-Length`, which the close delimits.
    Unframed { body: Vec<u8> },
    /// The head of a 100-byte response and 3 bytes of it, then silence.
    StallBody,
    /// A file response one byte past the file limit, declared a byte longer
    /// than that, then silence: the sentinel byte alone proves it too large.
    StallFile,
    /// The connection is accepted and read, then closed with no reply.
    Close,
}

fn json(body: &[u8]) -> Reply {
    Reply::Full {
        status: 200,
        headers: vec![("Content-Type", "application/json".to_owned())],
        body: body.to_vec(),
    }
}

fn status(code: u16, headers: Vec<(&'static str, String)>, body: &[u8]) -> Reply {
    Reply::Full {
        status: code,
        headers,
        body: body.to_vec(),
    }
}

fn redirect(code: u16, location: &str) -> Reply {
    status(code, vec![("Location", location.to_owned())], b"")
}

/// What the fixture saw once it finished.
struct Seen {
    heads: Vec<String>,
    /// Replies after which the client's close was not observed. The close
    /// order is what keeps TIME_WAIT on the client side (ADR-0078), so a
    /// fixture that cannot see it fails the test instead of passing it.
    unobserved_closes: usize,
}

struct Fixture {
    address: SocketAddr,
    /// One message per connection, after its reply is written.
    replied: Option<Receiver<()>>,
    task: JoinHandle<Seen>,
}

impl Fixture {
    /// Serve `connections` connections in turn, choosing each reply with
    /// `reply(address, index, head)`.
    fn start(
        connections: usize,
        reply: impl Fn(SocketAddr, usize, &str) -> Reply + Send + 'static,
    ) -> Self {
        let listener = bind_fixture_listener();
        listener.set_nonblocking(true).expect("non-blocking accept");
        let address = listener.local_addr().expect("fixture address");
        let (sender, replied) = channel();
        let task = thread::spawn(move || {
            let mut seen = Seen {
                heads: Vec::new(),
                unobserved_closes: 0,
            };
            for index in 0..connections {
                let Some(mut stream) = accept_bounded(&listener) else {
                    break;
                };
                let head = read_head(&mut stream);
                let planned = reply(address, index, &head);
                seen.heads.push(head);
                if !answer(&mut stream, planned, &sender) {
                    seen.unobserved_closes += 1;
                }
            }
            seen
        });
        Self {
            address,
            replied: Some(replied),
            task,
        }
    }

    /// A REST base on this fixture, with `prefix` as its path.
    fn base(&self, prefix: &str) -> Url {
        Url::parse(&format!("http://{}{prefix}", self.address)).expect("fixture URL")
    }

    fn finish(self) -> Seen {
        let seen = self.task.join().expect("fixture thread");
        assert_eq!(
            seen.unobserved_closes, 0,
            "the fixture never saw the client close its side"
        );
        seen
    }
}

fn accept_bounded(listener: &TcpListener) -> Option<TcpStream> {
    let deadline = Instant::now() + FIXTURE_WAIT;
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(false).expect("blocking stream");
                stream
                    .set_read_timeout(Some(Duration::from_secs(8)))
                    .expect("read timeout");
                stream
                    .set_write_timeout(Some(Duration::from_secs(8)))
                    .expect("write timeout");
                return Some(stream);
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                if Instant::now() >= deadline {
                    return None;
                }
                // A bounded poll of the listener; nothing is synchronised on
                // this wait, the loop ends at the accept or the deadline.
                thread::sleep(Duration::from_millis(2));
            }
            Err(_) => return None,
        }
    }
}

fn read_head(stream: &mut TcpStream) -> String {
    let mut bytes = Vec::new();
    let mut buffer = [0_u8; 1024];
    while bytes.len() < MAX_HEAD_BYTES && !bytes.windows(4).any(|window| window == b"\r\n\r\n") {
        match stream.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(read) => bytes.extend_from_slice(buffer.get(..read).unwrap_or_default()),
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Write one reply. Returns `false` when the reply was written in full and the
/// client's close was then not observed.
fn answer(stream: &mut TcpStream, reply: Reply, replied: &Sender<()>) -> bool {
    match reply {
        Reply::Full {
            status,
            headers,
            body,
        } => {
            let mut head = format!(
                "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n",
                body.len()
            );
            for (name, value) in headers {
                head.push_str(&format!("{name}: {value}\r\n"));
            }
            head.push_str("\r\n");
            // A client that stops reading at its limit resets the connection
            // while a large body is still being written; that is expected.
            let written = stream
                .write_all(head.as_bytes())
                .and_then(|()| stream.write_all(&body))
                .and_then(|()| stream.flush());
            let _ = replied.send(());
            // A failed write is a client that cut a large body short.
            written.is_err() || await_client_close(stream)
        }
        Reply::Unframed { body } => {
            let head = "HTTP/1.1 200 X\r\nContent-Type: application/octet-stream\r\n\
                        Connection: close\r\n\r\n";
            let _ = stream
                .write_all(head.as_bytes())
                .and_then(|()| stream.write_all(&body))
                .and_then(|()| stream.flush());
            let _ = replied.send(());
            true
        }
        Reply::StallBody => {
            let head = "HTTP/1.1 200 X\r\nContent-Length: 100\r\nContent-Type: text/plain\r\n\
                        Connection: close\r\n\r\nabc";
            if stream.write_all(head.as_bytes()).is_ok() {
                let _ = replied.send(());
                await_client_close(stream)
            } else {
                true
            }
        }
        Reply::StallFile => {
            let head = format!(
                "HTTP/1.1 200 X\r\nContent-Length: {}\r\nContent-Type: text/plain\r\n\
                 Connection: close\r\n\r\n",
                MAX_FILE_BYTES + 2
            );
            let sent = stream
                .write_all(head.as_bytes())
                .and_then(|()| stream.write_all(&vec![b'f'; MAX_FILE_BYTES + 1]))
                .and_then(|()| stream.flush());
            if sent.is_ok() {
                let _ = replied.send(());
                await_client_close(stream)
            } else {
                true
            }
        }
        Reply::Close => {
            let _ = replied.send(());
            true
        }
    }
}

fn head_lines(head: &str) -> Vec<&str> {
    head.split("\r\n")
        .take_while(|line| !line.is_empty())
        .collect()
}

fn request_line(head: &str) -> &str {
    head_lines(head).first().copied().unwrap_or_default()
}

/// A request header value by name, ignoring case.
fn head_header<'head>(head: &'head str, name: &str) -> Option<&'head str> {
    head_lines(head).into_iter().skip(1).find_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.eq_ignore_ascii_case(name).then(|| value.trim())
    })
}

fn client(kind: ReviewHostKind, base: &Url) -> ReviewHostClient {
    client_with(kind, base, AddressScope::Any, CEILING)
}

fn client_with(
    kind: ReviewHostKind,
    base: &Url,
    scope: AddressScope,
    deadline: Duration,
) -> ReviewHostClient {
    ReviewHostClient::loopback(kind, base.clone(), scope, deadline, &secret(TOKEN)).expect("client")
}

fn request(segments: &[&str]) -> ReviewRequest {
    ReviewRequest::get(segments, BodyLimit::Json).expect("request")
}

fn file_request() -> ReviewRequest {
    ReviewRequest::get(&["raw"], BodyLimit::File).expect("request")
}

fn fetch(
    client: &ReviewHostClient,
    request: &ReviewRequest,
) -> Result<ReviewResponse, ReviewHostError> {
    client.get(request, &CancelToken::new())
}

/// A text every error and debug string must stay clear of.
fn assert_clean(text: &str) {
    assert!(!text.contains(TOKEN), "{text}");
    assert!(!text.contains("127.0.0.1"), "{text}");
    assert!(!text.contains("http"), "{text}");
}

// ---------------------------------------------------------------------------
// The request
// ---------------------------------------------------------------------------

#[test]
fn a_request_carries_exactly_the_fixed_headers_and_the_bearer_token() {
    let fixture = Fixture::start(1, |_, _, _| json(br#"{"ok":true}"#));
    let base = fixture.base("/api/v3");
    let request = request(&["repos", "o", "r", "pulls", "1"])
        .with_query("per_page", "100")
        .expect("query");
    let response =
        fetch(&client(ReviewHostKind::GitHubEnterprise, &base), &request).expect("response");
    let seen = fixture.finish();

    assert_eq!(response.status(), 200);
    assert_eq!(response.body(), br#"{"ok":true}"#);
    assert_eq!(response.header("Content-Type"), Some("application/json"));
    let head = seen.heads.first().expect("request");
    assert_eq!(
        request_line(head),
        "GET /api/v3/repos/o/r/pulls/1?per_page=100 HTTP/1.1"
    );
    let mut names: Vec<String> = head_lines(head)
        .iter()
        .skip(1)
        .map(|line| line.split(':').next().unwrap_or("").to_ascii_lowercase())
        .collect();
    names.sort();
    assert_eq!(
        names,
        [
            "accept",
            "accept-encoding",
            "authorization",
            "host",
            "user-agent"
        ]
    );
    assert_eq!(head_header(head, "accept"), Some("application/json"));
    assert_eq!(head_header(head, "accept-encoding"), Some("identity"));
    assert_eq!(
        head_header(head, "authorization"),
        Some(format!("Bearer {TOKEN}").as_str())
    );
    let agent = head_header(head, "user-agent").expect("user agent");
    assert!(
        agent.starts_with("OMGCode/") && agent.ends_with(" review_host"),
        "{agent}"
    );
}

#[test]
fn a_request_can_ask_for_another_media_type() {
    let fixture = Fixture::start(1, |_, _, _| json(b"{}"));
    let base = fixture.base("/api");
    let request = request(&["a"])
        .with_accept("application/vnd.github.raw+json")
        .expect("accept");
    fetch(&client(ReviewHostKind::GitHub, &base), &request).expect("response");
    let seen = fixture.finish();
    assert_eq!(
        head_header(seen.heads.first().expect("request"), "accept"),
        Some("application/vnd.github.raw+json")
    );
}

#[test]
fn each_kind_puts_its_token_in_its_own_header() {
    for kind in ReviewHostKind::ALL {
        let fixture = Fixture::start(1, |_, _, _| json(b"{}"));
        let base = fixture.base("/x");
        let client =
            ReviewHostClient::loopback(kind, base, AddressScope::Any, CEILING, &secret("abc"))
                .expect("client");
        fetch(&client, &request(&["a"])).expect("response");
        let seen = fixture.finish();
        let head = seen.heads.first().expect("request");
        let (authorization, private) = match kind.token_scheme() {
            TokenScheme::Bearer => (Some("Bearer abc"), None),
            TokenScheme::PrivateToken => (None, Some("abc")),
            TokenScheme::BasicEmptyUser | TokenScheme::BasicWithUser => {
                (Some("Basic OmFiYw=="), None)
            }
        };
        assert_eq!(
            head_header(head, "authorization"),
            authorization,
            "{kind:?}"
        );
        assert_eq!(head_header(head, "private-token"), private, "{kind:?}");
        let expected_line = if matches!(
            kind,
            ReviewHostKind::AzureDevOps | ReviewHostKind::AzureDevOpsServer
        ) {
            "GET /x/a?api-version=7.1 HTTP/1.1"
        } else {
            "GET /x/a HTTP/1.1"
        };
        assert_eq!(request_line(head), expected_line, "{kind:?}");
    }
}

#[test]
fn a_fixed_api_version_follows_the_callers_query_pairs() {
    let fixture = Fixture::start(1, |_, _, _| json(b"{}"));
    let base = fixture.base("/org");
    let request = request(&["proj", "_apis", "git"])
        .with_query("$top", "5")
        .expect("query")
        .with_query("path", "/a b")
        .expect("query");
    fetch(&client(ReviewHostKind::AzureDevOps, &base), &request).expect("response");
    let seen = fixture.finish();
    assert_eq!(
        request_line(seen.heads.first().expect("request")),
        "GET /org/proj/_apis/git?%24top=5&path=%2Fa+b&api-version=7.1 HTTP/1.1"
    );
}

#[test]
fn a_caller_cannot_set_the_fixed_api_version_itself() {
    let fixture_base = Url::parse("http://127.0.0.1:9/org").expect("url");
    let azure = client(ReviewHostKind::AzureDevOps, &fixture_base);
    let request = request(&["a"])
        .with_query("api-version", "1.0")
        .expect("query");
    assert_eq!(
        azure
            .get(&request, &CancelToken::new())
            .expect_err("reserved"),
        ReviewHostError::Request(RequestRefusal::Query)
    );
}

#[test]
fn path_segments_are_encoded_one_by_one() {
    let cases = [
        (
            vec!["repository", "files", "dir/with space/\u{e9}.rs", "raw"],
            "/api/repository/files/dir%2Fwith%20space%2F%C3%A9.rs/raw",
        ),
        (vec!["a?b#c%d"], "/api/a%3Fb%23c%25d"),
        (vec!["a\\b"], "/api/a%5Cb"),
        (vec!["a;b=c"], "/api/a;b=c"),
        (vec!["..a", "a.."], "/api/..a/a.."),
    ];
    for (segments, path) in cases {
        let fixture = Fixture::start(1, |_, _, _| json(b"{}"));
        let base = fixture.base("/api");
        fetch(&client(ReviewHostKind::GitLab, &base), &request(&segments)).expect("response");
        let seen = fixture.finish();
        assert_eq!(
            request_line(seen.heads.first().expect("request")),
            format!("GET {path} HTTP/1.1"),
            "{segments:?}"
        );
    }
}

#[test]
fn a_hostile_segment_stays_one_segment_on_the_fixed_origin() {
    for segment in [
        "//evil.example.com",
        "@evil.example.com",
        ":8080",
        "http://evil.example.com/x",
        "..%2f..",
        "/",
        "\\\\evil",
    ] {
        let fixture = Fixture::start(1, |_, _, _| json(b"{}"));
        let base = fixture.base("/p/api");
        fetch(
            &client(ReviewHostKind::GitHubEnterprise, &base),
            &request(&["ok", segment]),
        )
        .expect("response");
        let seen = fixture.finish();
        let head = seen.heads.first().expect("request");
        let line = request_line(head);
        assert!(line.starts_with("GET /p/api/ok/"), "{segment}: {line}");
        // The path has exactly the three segments sent, and the host header is
        // the fixture's own.
        let target = line.split(' ').nth(1).unwrap_or_default();
        assert_eq!(target.split('/').count(), 5, "{segment}: {line}");
        assert_eq!(
            head_header(head, "host").map(str::to_owned),
            Some(base.authority().to_owned()),
            "{segment}"
        );
    }
}

#[test]
fn a_request_for_the_deepest_stored_path_fits_the_segment_limit() {
    // GitHub's contents request has four fixed segments, Bitbucket Data Center's
    // raw request about eight, and a review stores paths of 30 components.
    let deepest = vec!["d"; crate::review::path::MAX_COMPONENTS];
    for prefix in [
        &["repos", "o", "r", "contents"][..],
        &["projects", "P", "repos", "r", "raw", "x", "y", "z"][..],
    ] {
        let segments: Vec<&str> = prefix.iter().chain(&deepest).copied().collect();
        assert!(segments.len() > 32, "{} segments", segments.len());
        assert!(ReviewRequest::get(&segments, BodyLimit::Json).is_ok());
    }
}

#[test]
fn a_request_with_a_bad_part_is_refused_before_anything_is_sent() {
    // The refusal names the limit the client has.
    assert!(
        RequestRefusal::Segments
            .reason()
            .contains(&format!("1 to {MAX_SEGMENTS} ")),
        "{}",
        RequestRefusal::Segments.reason()
    );
    let long_segment = "a".repeat(MAX_SEGMENT_BYTES + 1);
    let many: Vec<&str> = vec!["a"; MAX_SEGMENTS + 1];
    assert_eq!(
        ReviewRequest::get(&[], BodyLimit::Json).expect_err("none"),
        RequestRefusal::Segments
    );
    assert_eq!(
        ReviewRequest::get(&many, BodyLimit::Json).expect_err("many"),
        RequestRefusal::Segments
    );
    let longest = "a".repeat(MAX_SEGMENT_BYTES);
    assert!(ReviewRequest::get(&[longest.as_str()], BodyLimit::Json).is_ok());
    for bad in [
        "",
        ".",
        "..",
        "a\nb",
        "a\0b",
        "a\u{7f}",
        "\u{85}",
        long_segment.as_str(),
    ] {
        assert_eq!(
            ReviewRequest::get(&["ok", bad], BodyLimit::Json).expect_err(bad),
            RequestRefusal::Segment,
            "{bad:?}"
        );
    }
    let ok = || request(&["a"]);
    let long_key = "k".repeat(MAX_QUERY_KEY_BYTES + 1);
    let long_value = "v".repeat(MAX_QUERY_VALUE_BYTES + 1);
    for (key, value) in [
        ("", "v"),
        ("a b", "v"),
        ("a=b", "v"),
        ("a&b", "v"),
        ("a\n", "v"),
        (long_key.as_str(), "v"),
        ("k", "a\nb"),
        ("k", long_value.as_str()),
    ] {
        assert_eq!(
            ok().with_query(key, value).expect_err(key),
            RequestRefusal::Query,
            "{key:?}"
        );
    }
    let mut full = ok();
    for index in 0..MAX_QUERY_PAIRS {
        full = full.with_query(&format!("k{index}"), "v").expect("query");
    }
    assert_eq!(
        full.with_query("one-more", "v").expect_err("full"),
        RequestRefusal::Query
    );
    let long_accept = "a".repeat(MAX_ACCEPT_BYTES + 1);
    for bad in ["", "a\nb", "\u{e9}", long_accept.as_str()] {
        assert_eq!(
            ok().with_accept(bad).expect_err(bad),
            RequestRefusal::Accept,
            "{bad:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// Redirects
// ---------------------------------------------------------------------------

#[test]
fn a_redirect_within_the_origin_is_followed_twice_and_keeps_the_token() {
    let fixture = Fixture::start(3, |address, index, _| match index {
        0 => redirect(302, "/b?x=1"),
        1 => redirect(307, &format!("http://{address}/c")),
        _ => json(b"done"),
    });
    let base = fixture.base("/api");
    let response =
        fetch(&client(ReviewHostKind::GitHub, &base), &request(&["a"])).expect("response");
    let seen = fixture.finish();
    assert_eq!(response.status(), 200);
    assert_eq!(response.body(), b"done");
    let lines: Vec<&str> = seen.heads.iter().map(|head| request_line(head)).collect();
    assert_eq!(
        lines,
        [
            "GET /api/a HTTP/1.1",
            "GET /b?x=1 HTTP/1.1",
            "GET /c HTTP/1.1"
        ]
    );
    for head in &seen.heads {
        assert_eq!(
            head_header(head, "authorization"),
            Some(format!("Bearer {TOKEN}").as_str())
        );
    }
}

#[test]
fn relative_and_scheme_relative_targets_on_the_same_origin_are_followed() {
    for target in ["z", "../up", "//{host}/y", "/z", "http://{host}/w"] {
        let fixture = Fixture::start(2, move |address, index, _| {
            if index == 0 {
                redirect(301, &target.replace("{host}", &address.to_string()))
            } else {
                json(b"ok")
            }
        });
        let base = fixture.base("/a/b");
        let response =
            fetch(&client(ReviewHostKind::GitHub, &base), &request(&["c"])).expect(target);
        let seen = fixture.finish();
        assert_eq!(response.body(), b"ok", "{target}");
        assert_eq!(seen.heads.len(), 2, "{target}");
    }
}

#[test]
fn a_third_redirect_is_refused() {
    let fixture = Fixture::start(3, |_, _, _| redirect(302, "/again"));
    let base = fixture.base("/api");
    let error = fetch(&client(ReviewHostKind::GitHub, &base), &request(&["a"])).expect_err("loop");
    let seen = fixture.finish();
    assert_eq!(error, ReviewHostError::Redirect(RedirectRefusal::TooMany));
    assert_eq!(error.code(), "review_host_redirect");
    assert_eq!(seen.heads.len(), 3);
}

/// An Azure request carries its fixed `api-version` on every hop, wherever the
/// host sends it.
#[test]
fn a_redirect_keeps_the_fixed_azure_api_version() {
    let fixture = Fixture::start(3, |_, index, _| match index {
        0 => redirect(302, "/b"),
        1 => redirect(302, "/c?x=1&api-version=7.1"),
        _ => json(b"done"),
    });
    let base = fixture.base("/org");
    let response = fetch(
        &client(ReviewHostKind::AzureDevOps, &base),
        &request(&["a"]),
    )
    .expect("response");
    let seen = fixture.finish();
    assert_eq!(response.body(), b"done");
    let lines: Vec<&str> = seen.heads.iter().map(|head| request_line(head)).collect();
    assert_eq!(
        lines,
        [
            "GET /org/a?api-version=7.1 HTTP/1.1",
            "GET /b?api-version=7.1 HTTP/1.1",
            "GET /c?x=1&api-version=7.1 HTTP/1.1"
        ]
    );
}

#[test]
fn a_redirect_that_changes_or_repeats_the_azure_api_version_is_refused() {
    for target in [
        "/b?api-version=6.0",
        "/b?api-version=7.1&api-version=7.1",
        "/b?api-version=7.1&api-version=6.0",
    ] {
        // One connection: the refusal comes before a second request is sent,
        // and a fixture waiting for another would only run out its accept wait.
        let fixture = Fixture::start(1, move |_, _, _| redirect(302, target));
        let base = fixture.base("/org");
        let error = fetch(
            &client(ReviewHostKind::AzureDevOps, &base),
            &request(&["a"]),
        )
        .expect_err(target);
        let seen = fixture.finish();
        assert_eq!(
            error,
            ReviewHostError::Redirect(RedirectRefusal::Invalid),
            "{target}"
        );
        assert_eq!(seen.heads.len(), 1, "{target}");
    }
}

/// Only a host that fixes a query value gets one added; another kind's
/// redirect target is followed exactly as the host wrote it.
#[test]
fn a_redirect_target_is_otherwise_left_as_written() {
    let current = Url::parse("https://api.example.com/api/a?x=1").expect("url");
    let rest_base = Url::parse("https://api.example.com/api").expect("url");
    let location = HeaderValue::from_static("/b?y=2");
    let target = redirect_target(&current, &location, &rest_base, None).expect("target");
    assert_eq!(target.as_str(), "https://api.example.com/b?y=2");
    let fixed = Some(("api-version", "7.1"));
    let target = redirect_target(&current, &location, &rest_base, fixed).expect("target");
    assert_eq!(
        target.as_str(),
        "https://api.example.com/b?y=2&api-version=7.1"
    );
}

/// A redirect target obeys the length bound of a first request, however short
/// its `Location` was: a relative target keeps the long path it extends.
#[test]
fn a_redirect_target_over_the_request_length_limit_is_refused() {
    let segment = "a".repeat(4096);
    let current = Url::parse(&format!(
        "https://api.example.com/{segment}/{segment}/{segment}/last"
    ))
    .expect("url");
    assert!(current.as_str().len() <= MAX_URL_BYTES);
    let rest_base = Url::parse("https://api.example.com").expect("url");

    let long = "b".repeat(MAX_LOCATION_BYTES - 1);
    let location = HeaderValue::from_str(&long).expect("location");
    assert_eq!(
        redirect_target(&current, &location, &rest_base, None),
        Err(RedirectRefusal::Invalid)
    );

    let short = HeaderValue::from_static("next");
    let target = redirect_target(&current, &short, &rest_base, None).expect("short target");
    assert!(target.as_str().len() <= MAX_URL_BYTES);
}

#[test]
fn a_redirect_to_another_origin_is_refused_and_the_token_goes_nowhere_else() {
    // Each case is a target the same-origin rule must refuse. The first goes
    // to a live listener on another port, which must see no connection.
    let other = bind_fixture_listener();
    other.set_nonblocking(true).expect("non-blocking");
    let other_port = other.local_addr().expect("address").port();
    let cases: [(&str, String); 8] = [
        ("another port", format!("http://127.0.0.1:{other_port}/x")),
        ("another scheme", "https://127.0.0.1:{a}/x".to_owned()),
        // `Url::origin` reads the origin of the URL inside a blob URL, so only
        // the scheme tells this target from this origin.
        (
            "a blob URL that names this origin",
            "blob:http://127.0.0.1:{a}/x".to_owned(),
        ),
        ("another host", "http://localhost:{a}/x".to_owned()),
        ("another host, no scheme", "//localhost:{a}/x".to_owned()),
        (
            "user information",
            "http://127.0.0.1:{a}@evil.example.com/x".to_owned(),
        ),
        (
            "a backslash",
            "http://evil.example.com\\@127.0.0.1:{a}/x".to_owned(),
        ),
        ("another address", "http://127.0.0.2:{a}/x".to_owned()),
    ];
    for (name, target) in cases {
        let fixture = Fixture::start(1, move |address, _, _| {
            redirect(302, &target.replace("{a}", &address.port().to_string()))
        });
        let base = fixture.base("/api");
        let error =
            fetch(&client(ReviewHostKind::GitHub, &base), &request(&["a"])).expect_err(name);
        let seen = fixture.finish();
        assert_eq!(
            error,
            ReviewHostError::Redirect(RedirectRefusal::CrossOrigin),
            "{name}"
        );
        assert_eq!(seen.heads.len(), 1, "{name}");
        assert_clean(&format!("{error} {error:?}"));
    }
    let attempt = other.accept();
    assert!(
        matches!(&attempt, Err(error) if error.kind() == std::io::ErrorKind::WouldBlock),
        "the other origin received a connection"
    );
}

/// The origin ignores user information, so the same host and port pass the
/// origin rule. The client must not follow a target that carries any: the
/// transport would turn it into a second `Authorization` header.
#[test]
fn a_redirect_target_with_user_information_is_refused_on_the_same_origin() {
    let cases = [
        ("a username", "http://user@127.0.0.1:{a}/x"),
        (
            "a username and password",
            "http://user:secret@127.0.0.1:{a}/x",
        ),
        ("a password only", "http://:secret@127.0.0.1:{a}/x"),
    ];
    for (name, target) in cases {
        let fixture = Fixture::start(1, move |address, _, _| {
            redirect(302, &target.replace("{a}", &address.port().to_string()))
        });
        let base = fixture.base("/api");
        let error =
            fetch(&client(ReviewHostKind::GitHub, &base), &request(&["a"])).expect_err(name);
        let seen = fixture.finish();
        assert_eq!(
            error,
            ReviewHostError::Redirect(RedirectRefusal::Credentials),
            "{name}"
        );
        assert_eq!(seen.heads.len(), 1, "{name}");
        assert_clean(&format!("{error} {error:?}"));
    }
}

#[test]
fn a_redirect_target_that_is_not_a_usable_url_is_refused() {
    let oversize = format!("/{}", "a".repeat(MAX_LOCATION_BYTES));
    for target in ["http://[", "http://", oversize.as_str()] {
        let location = target.to_owned();
        let fixture = Fixture::start(1, move |_, _, _| redirect(302, &location));
        let base = fixture.base("/api");
        let error =
            fetch(&client(ReviewHostKind::GitHub, &base), &request(&["a"])).expect_err("invalid");
        fixture.finish();
        assert_eq!(
            error,
            ReviewHostError::Redirect(RedirectRefusal::Invalid),
            "{target:.20}"
        );
    }
}

#[test]
fn a_redirect_status_without_a_location_is_an_ordinary_response() {
    let fixture = Fixture::start(1, |_, _, _| status(302, Vec::new(), b"moved"));
    let base = fixture.base("/api");
    let response =
        fetch(&client(ReviewHostKind::GitHub, &base), &request(&["a"])).expect("response");
    fixture.finish();
    assert_eq!(response.status(), 302);
    assert_eq!(response.body(), b"moved");
}

// ---------------------------------------------------------------------------
// Responses
// ---------------------------------------------------------------------------

#[test]
fn a_failure_status_is_a_response_with_the_pacing_headers() {
    let long = "a".repeat(MAX_KEPT_HEADER_BYTES + 1);
    let fixture = Fixture::start(1, move |_, _, _| {
        status(
            429,
            vec![
                ("Retry-After", "7".to_owned()),
                ("X-RateLimit-Remaining", "0".to_owned()),
                (
                    "Link",
                    "<https://x.example.com/p2>; rel=\"next\"".to_owned(),
                ),
                ("X-Secret", "nope".to_owned()),
                ("RateLimit-Reset", long.clone()),
            ],
            br#"{"message":"slow down"}"#,
        )
    });
    let base = fixture.base("/api");
    let response =
        fetch(&client(ReviewHostKind::GitHub, &base), &request(&["a"])).expect("response");
    fixture.finish();
    assert_eq!(response.status(), 429);
    assert_eq!(response.body(), br#"{"message":"slow down"}"#);
    assert_eq!(response.header("retry-after"), Some("7"));
    assert_eq!(response.header("RETRY-AFTER"), Some("7"));
    assert_eq!(response.header("x-ratelimit-remaining"), Some("0"));
    assert_eq!(
        response.header("link"),
        Some("<https://x.example.com/p2>; rel=\"next\"")
    );
    assert_eq!(response.header("x-secret"), None);
    assert_eq!(response.header("ratelimit-reset"), None);
    assert!(!response.exceeds_file_limit());
    let shown = format!("{response:?}");
    assert!(!shown.contains("slow down"), "{shown}");
}

/// A host may send `rel="prev"` and `rel="next"` on separate `Link` lines. An
/// adapter that sees only the first line would stop paging early.
#[test]
fn link_lines_are_joined_in_order_and_other_headers_keep_their_first_line() {
    let fixture = Fixture::start(1, |_, _, _| {
        status(
            200,
            vec![
                (
                    "Link",
                    "<https://x.example.com/p1>; rel=\"prev\"".to_owned(),
                ),
                (
                    "Link",
                    "<https://x.example.com/p3>; rel=\"next\"".to_owned(),
                ),
                ("Retry-After", "7".to_owned()),
                ("Retry-After", "9".to_owned()),
            ],
            b"{}",
        )
    });
    let base = fixture.base("/api");
    let response =
        fetch(&client(ReviewHostKind::GitHub, &base), &request(&["a"])).expect("response");
    fixture.finish();
    assert_eq!(
        response.header("link"),
        Some("<https://x.example.com/p1>; rel=\"prev\", <https://x.example.com/p3>; rel=\"next\"")
    );
    assert_eq!(response.header("retry-after"), Some("7"));
}

#[test]
fn link_lines_that_together_pass_the_header_limit_are_left_out() {
    let half = format!(
        "<https://x.example.com/{}>",
        "a".repeat(MAX_KEPT_HEADER_BYTES / 2)
    );
    let fixture = Fixture::start(1, move |_, _, _| {
        status(
            200,
            vec![
                ("Link", format!("{half}; rel=\"prev\"")),
                ("Link", format!("{half}; rel=\"next\"")),
            ],
            b"{}",
        )
    });
    let base = fixture.base("/api");
    let response =
        fetch(&client(ReviewHostKind::GitHub, &base), &request(&["a"])).expect("response");
    fixture.finish();
    assert_eq!(response.header("link"), None);
}

#[test]
fn a_json_body_is_kept_up_to_eight_mebibytes() {
    let fixture = Fixture::start(1, |_, _, _| json(&vec![b'a'; MAX_JSON_BYTES]));
    let base = fixture.base("/api");
    let response =
        fetch(&client(ReviewHostKind::GitHub, &base), &request(&["a"])).expect("response");
    fixture.finish();
    assert_eq!(response.body().len(), MAX_JSON_BYTES);
}

#[test]
fn a_larger_json_body_fails_whether_or_not_its_length_is_declared() {
    let declared = Fixture::start(1, |_, _, _| json(&vec![b'a'; MAX_JSON_BYTES + 1]));
    let base = declared.base("/api");
    let error =
        fetch(&client(ReviewHostKind::GitHub, &base), &request(&["a"])).expect_err("declared");
    declared.finish();
    assert_eq!(error, ReviewHostError::ResponseTooLarge);
    assert_eq!(error.code(), "review_host_response_too_large");

    let unframed = Fixture::start(1, |_, _, _| Reply::Unframed {
        body: vec![b'a'; MAX_JSON_BYTES + 1],
    });
    let base = unframed.base("/api");
    let error =
        fetch(&client(ReviewHostKind::GitHub, &base), &request(&["a"])).expect_err("unframed");
    unframed.finish();
    assert_eq!(error, ReviewHostError::ResponseTooLarge);
}

#[test]
fn a_file_download_stops_one_byte_past_one_mebibyte() {
    let cases = [
        (MAX_FILE_BYTES - 1, MAX_FILE_BYTES - 1, false),
        (MAX_FILE_BYTES, MAX_FILE_BYTES, false),
        (MAX_FILE_BYTES + 1, MAX_FILE_BYTES + 1, true),
        (MAX_FILE_BYTES * 3, MAX_FILE_BYTES + 1, true),
    ];
    for (sent, kept, exceeds) in cases {
        let fixture = Fixture::start(1, move |_, _, _| json(&vec![b'f'; sent]));
        let base = fixture.base("/api");
        let response =
            fetch(&client(ReviewHostKind::GitHub, &base), &file_request()).expect("file");
        fixture.finish();
        assert_eq!(response.body().len(), kept, "{sent} bytes");
        assert_eq!(response.exceeds_file_limit(), exceeds, "{sent} bytes");
    }
}

/// The byte past the limit is proof enough. A server that then stalls, with
/// the declared length still unmet, must not turn the answer into a timeout.
#[test]
fn a_file_one_byte_past_the_limit_ends_the_read_without_waiting_for_more() {
    let fixture = Fixture::start(1, |_, _, _| Reply::StallFile);
    let base = fixture.base("/api");
    let started = Instant::now();
    let response = fetch(
        &client_with(
            ReviewHostKind::GitHub,
            &base,
            AddressScope::Any,
            Duration::from_secs(15),
        ),
        &file_request(),
    )
    .expect("the sentinel byte ends the read");
    fixture.finish();
    assert_eq!(response.body().len(), MAX_FILE_BYTES + 1);
    assert!(response.exceeds_file_limit());
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[test]
fn an_unframed_file_download_is_cut_at_the_same_limit() {
    let fixture = Fixture::start(1, |_, _, _| Reply::Unframed {
        body: vec![b'f'; MAX_FILE_BYTES * 2],
    });
    let base = fixture.base("/api");
    let response = fetch(&client(ReviewHostKind::GitHub, &base), &file_request()).expect("file");
    fixture.finish();
    assert_eq!(response.body().len(), MAX_FILE_BYTES + 1);
    assert!(response.exceeds_file_limit());
    assert_eq!(response.into_body().len(), MAX_FILE_BYTES + 1);
}

#[test]
fn a_content_encoding_other_than_identity_is_refused() {
    for (encoding, accepted) in [
        ("gzip", false),
        ("br", false),
        ("identity", true),
        ("Identity", true),
    ] {
        let fixture = Fixture::start(1, move |_, _, _| {
            status(200, vec![("Content-Encoding", encoding.to_owned())], b"{}")
        });
        let base = fixture.base("/api");
        let result = fetch(&client(ReviewHostKind::GitHub, &base), &request(&["a"]));
        fixture.finish();
        if accepted {
            assert!(result.is_ok(), "{encoding}");
        } else {
            assert_eq!(
                result.expect_err(encoding),
                ReviewHostError::UnsupportedEncoding,
                "{encoding}"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Addresses
// ---------------------------------------------------------------------------

#[test]
fn a_name_that_resolves_to_loopback_is_refused_under_both_scopes() {
    for (kind, scope) in [
        (ReviewHostKind::GitHub, AddressScope::Global),
        (
            ReviewHostKind::GitHubEnterprise,
            AddressScope::GlobalOrPrivate,
        ),
    ] {
        let listener = bind_fixture_listener();
        listener.set_nonblocking(true).expect("non-blocking");
        let port = listener.local_addr().expect("address").port();
        let base = Url::parse(&format!("http://localhost:{port}/api")).expect("url");
        let client = client_with(kind, &base, scope, CEILING);
        let error = fetch(&client, &request(&["a"])).expect_err("loopback");
        assert_eq!(error, ReviewHostError::AddressRefused, "{kind:?}");
        assert_eq!(error.code(), "review_host_address_refused");
        assert!(
            matches!(listener.accept(), Err(ref refused) if refused.kind() == std::io::ErrorKind::WouldBlock),
            "{kind:?}: a connection was made"
        );
    }
}

#[test]
fn the_test_scope_reaches_the_same_fixture_by_name() {
    // The control for the refusal test above: the fixture is reachable, so
    // the refusal came from the address policy and not from the network.
    let fixture = Fixture::start(1, |_, _, _| json(b"{}"));
    let port = fixture.address.port();
    let base = Url::parse(&format!("http://localhost:{port}/api")).expect("url");
    let response =
        fetch(&client(ReviewHostKind::GitHub, &base), &request(&["a"])).expect("response");
    fixture.finish();
    assert_eq!(response.status(), 200);
}

#[test]
fn a_cloud_kind_resolves_under_the_global_scope_and_a_self_hosted_kind_under_the_private_one() {
    for kind in ReviewHostKind::ALL {
        let expected = if kind.is_self_hosted() {
            AddressScope::GlobalOrPrivate
        } else {
            AddressScope::Global
        };
        assert_eq!(scope_for(kind), expected, "{kind:?}");
    }
}

// ---------------------------------------------------------------------------
// Time, cancellation, and limits
// ---------------------------------------------------------------------------

#[test]
fn a_stalled_body_times_out() {
    let mut fixture = Fixture::start(1, |_, _, _| Reply::StallBody);
    let replied = fixture.replied.take().expect("receiver");
    let base = fixture.base("/api");
    let started = Instant::now();
    let error = fetch(
        &client_with(
            ReviewHostKind::GitHub,
            &base,
            AddressScope::Any,
            Duration::from_millis(1500),
        ),
        &request(&["a"]),
    )
    .expect_err("stall");
    let seen = fixture.finish();
    assert_eq!(error, ReviewHostError::Timeout);
    assert!(started.elapsed() < Duration::from_secs(10));
    // The fixture got the request and sent the head and three bytes, so the
    // timeout is the body's and not an earlier phase's.
    assert_eq!(seen.heads.len(), 1);
    assert!(
        replied.try_recv().is_ok(),
        "the fixture never sent its partial response"
    );
}

#[test]
fn cancelling_ends_a_waiting_request() {
    let mut fixture = Fixture::start(1, |_, _, _| Reply::StallBody);
    let base = fixture.base("/api");
    let cancel = CancelToken::new();
    let remote = cancel.clone();
    let replied = fixture.replied.take().expect("receiver");
    let canceller = thread::spawn(move || {
        replied
            .recv_timeout(FIXTURE_WAIT)
            .expect("the fixture replied");
        remote.cancel();
    });
    let started = Instant::now();
    let error = client(ReviewHostKind::GitHub, &base)
        .get(&request(&["a"]), &cancel)
        .expect_err("cancelled");
    canceller.join().expect("canceller");
    fixture.finish();
    assert_eq!(error, ReviewHostError::Cancelled);
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[test]
fn a_cancelled_token_sends_nothing() {
    let listener = bind_fixture_listener();
    listener.set_nonblocking(true).expect("non-blocking");
    let port = listener.local_addr().expect("address").port();
    let base = Url::parse(&format!("http://127.0.0.1:{port}/api")).expect("url");
    let cancel = CancelToken::new();
    cancel.cancel();
    let error = client(ReviewHostKind::GitHub, &base)
        .get(&request(&["a"]), &cancel)
        .expect_err("cancelled");
    assert_eq!(error, ReviewHostError::Cancelled);
    assert!(
        matches!(listener.accept(), Err(ref refused) if refused.kind() == std::io::ErrorKind::WouldBlock)
    );
}

#[test]
fn the_production_policy_is_https_only_with_the_contract_limits() {
    let policy = ClientPolicy::production();
    assert!(!policy.allow_http);
    assert_eq!(policy.connect_timeout, Duration::from_secs(10));
    assert_eq!(policy.deadline, Duration::from_secs(60));
    assert_eq!(CONNECT_TIMEOUT, Duration::from_secs(10));
    assert_eq!(REQUEST_DEADLINE, Duration::from_secs(60));
    assert_eq!(MAX_REDIRECTS, 2);
    assert_eq!(MAX_IN_FLIGHT, 4);
    assert_eq!(MAX_JSON_BYTES, 8 * 1024 * 1024);
    assert_eq!(MAX_FILE_BYTES, 1024 * 1024);
}

#[test]
fn a_client_for_a_recorded_endpoint_uses_its_https_rest_base() {
    for kind in ReviewHostKind::ALL {
        let endpoint = match kind {
            ReviewHostKind::AzureDevOps => ReviewHostEndpoint::new(kind, None, Some("org")),
            other if other.is_self_hosted() => {
                ReviewHostEndpoint::new(other, Some("https://host.example.com/coll"), None)
            }
            other => ReviewHostEndpoint::new(other, None, None),
        }
        .expect("endpoint");
        let client = ReviewHostClient::new(&endpoint, &secret(TOKEN)).expect("client");
        assert_eq!(client.kind(), kind);
        assert_eq!(client.rest_base.scheme(), "https", "{kind:?}");
        assert_eq!(client.rest_base, *endpoint.rest_base(), "{kind:?}");
        assert!(!client.policy.allow_http);
        let shown = format!("{client:?}");
        assert!(!shown.contains(TOKEN), "{shown}");
        assert!(shown.contains("<redacted>"), "{shown}");
    }
}

#[test]
fn a_token_that_cannot_be_sent_is_refused_when_the_client_is_built() {
    let base = Url::parse("http://127.0.0.1:9/api").expect("url");
    for bad in ["has space", "line\nbreak", "caf\u{e9}", "tab\there"] {
        let result = ReviewHostClient::loopback(
            ReviewHostKind::GitHub,
            base.clone(),
            AddressScope::Any,
            CEILING,
            &secret(bad),
        );
        let error = result.expect_err(bad);
        assert_eq!(error, ReviewHostError::TokenUnusable, "{bad:?}");
        assert!(!format!("{error} {error:?}").contains(bad));
    }
}

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

#[test]
fn a_connection_the_server_drops_is_a_coded_error_that_names_neither_the_token_nor_the_url() {
    // The fixture holds the port from the first connect to the end, so no
    // parallel test can be handed it.
    let fixture = Fixture::start(1, |_, _, _| Reply::Close);
    let base = fixture.base("/api");
    let error =
        fetch(&client(ReviewHostKind::GitHub, &base), &request(&["a"])).expect_err("dropped");
    let seen = fixture.finish();
    assert_eq!(seen.heads.len(), 1, "the request reached the fixture");
    assert_eq!(error, ReviewHostError::Transport);
    assert_eq!(error.code(), "review_host_transport");
    assert_clean(&format!("{error} {error:?} {}", error.code()));
}

#[test]
fn every_error_has_a_distinct_code_and_a_message_free_of_server_text() {
    let errors = [
        ReviewHostError::Request(RequestRefusal::Segments),
        ReviewHostError::Request(RequestRefusal::Segment),
        ReviewHostError::Request(RequestRefusal::Query),
        ReviewHostError::Request(RequestRefusal::Accept),
        ReviewHostError::Request(RequestRefusal::Url),
        ReviewHostError::TokenUnusable,
        ReviewHostError::AddressRefused,
        ReviewHostError::DnsFailed,
        ReviewHostError::ConnectFailed,
        ReviewHostError::TlsFailed,
        ReviewHostError::Timeout,
        ReviewHostError::Cancelled,
        ReviewHostError::Redirect(RedirectRefusal::CrossOrigin),
        ReviewHostError::Redirect(RedirectRefusal::TooMany),
        ReviewHostError::Redirect(RedirectRefusal::Invalid),
        ReviewHostError::ResponseTooLarge,
        ReviewHostError::UnsupportedEncoding,
        ReviewHostError::BodyReadFailed,
        ReviewHostError::Transport,
        ReviewHostError::Internal,
    ];
    let mut codes: Vec<&str> = errors.iter().map(|error| error.code()).collect();
    codes.sort_unstable();
    codes.dedup();
    // Every request and redirect refusal shares its variant's code.
    assert_eq!(codes.len(), 14);
    for error in errors {
        assert!(error.code().starts_with("review_host_"), "{error:?}");
        assert_clean(&format!("{error} {error:?}"));
    }
}

// ---------------------------------------------------------------------------
// In-flight limit
// ---------------------------------------------------------------------------

/// A deadline far enough off that only a failure reaches it.
fn soon() -> Instant {
    Instant::now() + FIXTURE_WAIT
}

/// Poll until `condition` holds, and fail the test when it does not within
/// [`FIXTURE_WAIT`]: a wait that never ends is a failure, not a skip. The
/// condition reads state a thread has already published, so what the test does
/// next does not depend on how long the poll took.
fn wait_for(what: &str, condition: impl Fn() -> bool) {
    let deadline = soon();
    while !condition() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(2));
    }
}

/// Run `work` on its own thread and return the channel its result arrives on.
///
/// The thread is never joined. A worker that cannot finish must fail its test
/// through [`finished`], and joining it would hang the test instead; the
/// process ends a thread that is left behind.
fn spawn_reporting<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Receiver<T> {
    let (sender, receiver) = channel();
    drop(thread::spawn(move || {
        // A receiver that has gone ended the test already.
        let _ = sender.send(work());
    }));
    receiver
}

/// The result of a worker. The test fails when it does not arrive within
/// [`FIXTURE_WAIT`], and when the worker ended without one, as a panic does.
fn finished<T>(what: &str, receiver: &Receiver<T>) -> T {
    match receiver.recv_timeout(FIXTURE_WAIT) {
        Ok(value) => value,
        Err(RecvTimeoutError::Timeout) => panic!("timed out waiting for {what}"),
        Err(RecvTimeoutError::Disconnected) => {
            panic!("the worker for {what} ended without a result")
        }
    }
}

/// The slots held now, read without waiting on the lock for more than
/// `within`: a lock that stays held fails the test and does not hang it.
fn busy_within(limit: &ConcurrencyLimit, within: Duration) -> usize {
    let deadline = Instant::now() + within;
    loop {
        match limit.busy.try_lock() {
            Ok(busy) => return *busy,
            Err(TryLockError::Poisoned(poisoned)) => return *poisoned.into_inner(),
            Err(TryLockError::WouldBlock) => {
                assert!(Instant::now() < deadline, "the slot count stayed locked");
                thread::sleep(Duration::from_millis(2));
            }
        }
    }
}

fn busy_now(limit: &ConcurrencyLimit) -> usize {
    busy_within(limit, FIXTURE_WAIT)
}

/// The failure path of the bounded read: a lock that nothing releases ends the
/// test at the bound, with a message, where a blocking `lock` would not return.
#[test]
#[should_panic(expected = "the slot count stayed locked")]
fn a_slot_count_that_stays_locked_fails_the_read_at_its_bound() {
    let limit = ConcurrencyLimit::new(1);
    let _held = limit.busy.lock().expect("busy");
    let _ = busy_within(&limit, Duration::from_millis(50));
}

#[test]
fn no_more_than_the_limit_run_at_once() {
    const WORKERS: usize = 12;
    let limit = Arc::new(ConcurrencyLimit::new(MAX_IN_FLIGHT));
    let running = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let release = Arc::new(AtomicBool::new(false));
    let workers: Vec<_> = (0..WORKERS)
        .map(|_| {
            let (limit, running, peak, release) = (
                Arc::clone(&limit),
                Arc::clone(&running),
                Arc::clone(&peak),
                Arc::clone(&release),
            );
            spawn_reporting(move || {
                let _slot = limit.acquire(&CancelToken::new(), soon()).expect("slot");
                let now = running.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(now, Ordering::SeqCst);
                wait_for("the release", || release.load(Ordering::SeqCst));
                running.fetch_sub(1, Ordering::SeqCst);
            })
        })
        .collect();
    // Every slot is held and every other worker is queued behind them, so the
    // limit is what keeps the rest out.
    wait_for("the slots to fill and the rest to queue", || {
        running.load(Ordering::SeqCst) == MAX_IN_FLIGHT
            && limit.waiting() == WORKERS - MAX_IN_FLIGHT
    });
    assert_eq!(busy_now(&limit), MAX_IN_FLIGHT);
    assert_eq!(peak.load(Ordering::SeqCst), MAX_IN_FLIGHT);
    release.store(true, Ordering::SeqCst);
    for worker in &workers {
        finished("a worker to finish", worker);
    }
    assert_eq!(peak.load(Ordering::SeqCst), MAX_IN_FLIGHT);
    assert_eq!(running.load(Ordering::SeqCst), 0);
    assert_eq!(busy_now(&limit), 0);
    assert_eq!(limit.waiting(), 0);
}

#[test]
fn a_waiting_request_takes_a_slot_when_one_is_released() {
    let limit = Arc::new(ConcurrencyLimit::new(2));
    let cancel = CancelToken::new();
    let first = limit.acquire(&cancel, soon()).expect("first");
    let second = limit.acquire(&cancel, soon()).expect("second");
    let waiter = {
        let limit = Arc::clone(&limit);
        spawn_reporting(move || {
            // The slot is released in the thread, so the result is only that it
            // was taken.
            limit
                .acquire(&CancelToken::new(), soon())
                .map(drop)
                .map_err(|error| error.code())
        })
    };
    wait_for("the third request to queue", || limit.waiting() == 1);
    assert!(
        waiter.try_recv().is_err(),
        "a third request ran while two held the slots"
    );
    drop(first);
    assert_eq!(
        finished("the waiting request to take the released slot", &waiter),
        Ok(())
    );
    drop(second);
    assert_eq!(busy_now(&limit), 0);
    assert_eq!(limit.waiting(), 0);
}

#[test]
fn cancelling_ends_the_wait_for_a_slot() {
    let limit = Arc::new(ConcurrencyLimit::new(1));
    let held = limit.acquire(&CancelToken::new(), soon()).expect("slot");
    let cancel = CancelToken::new();
    let waiter = {
        let (limit, cancel) = (Arc::clone(&limit), cancel.clone());
        spawn_reporting(move || limit.acquire(&cancel, soon()).err())
    };
    wait_for("the waiter to queue", || limit.waiting() == 1);
    cancel.cancel();
    // The slot is still held: only the cancellation can end the wait. The
    // result comes through a bounded receive, so a wait that ignores the
    // cancellation fails here and is not joined.
    let error = finished("the cancelled waiter to give up", &waiter);
    assert_eq!(error, Some(ReviewHostError::Cancelled));
    drop(held);
    assert_eq!(busy_now(&limit), 0);
    assert_eq!(limit.waiting(), 0);
}

#[test]
fn a_queued_request_stops_waiting_at_its_deadline() {
    let limit = Arc::new(ConcurrencyLimit::new(1));
    let held = limit.acquire(&CancelToken::new(), soon()).expect("slot");
    let waiter = {
        let limit = Arc::clone(&limit);
        spawn_reporting(move || {
            limit
                .acquire(
                    &CancelToken::new(),
                    Instant::now() + Duration::from_millis(100),
                )
                .err()
        })
    };
    let error = finished("the queued request to reach its deadline", &waiter);
    assert_eq!(error, Some(ReviewHostError::Timeout));
    drop(held);
    assert_eq!(limit.waiting(), 0);
}

/// A slot that is free does not extend a deadline that has passed: a waiter
/// that wakes late must not be handed one, because the caller would go on to
/// build a client for a request that has already run out of time.
#[test]
fn an_expired_deadline_is_a_timeout_even_when_a_slot_is_free() {
    let limit = ConcurrencyLimit::new(1);
    let error = limit.acquire(&CancelToken::new(), Instant::now()).err();
    assert_eq!(error, Some(ReviewHostError::Timeout));
    assert_eq!(busy_now(&limit), 0, "no slot was taken");
    assert_eq!(limit.waiting(), 0);
    // A cancelled request is still reported as cancelled.
    let cancel = CancelToken::new();
    cancel.cancel();
    let error = limit.acquire(&cancel, Instant::now()).err();
    assert_eq!(error, Some(ReviewHostError::Cancelled));
}

/// The request deadline covers the wait for a slot, not only the request:
/// a call that queues behind four others gives up at its own deadline.
#[test]
fn a_request_queued_behind_a_full_client_times_out_without_sending() {
    // A private listener that nothing else can be handed. A request that left
    // the queue would connect to it, and the handshake completes without an
    // `accept`, so the check at the end sees the attempt.
    let listener = bind_fixture_listener();
    listener.set_nonblocking(true).expect("non-blocking");
    let port = listener.local_addr().expect("address").port();
    let base = Url::parse(&format!("http://127.0.0.1:{port}/api")).expect("url");
    let client = Arc::new(client_with(
        ReviewHostKind::GitHub,
        &base,
        AddressScope::Any,
        Duration::from_millis(300),
    ));
    let cancel = CancelToken::new();
    let held: Vec<_> = (0..MAX_IN_FLIGHT)
        .map(|_| client.slots.acquire(&cancel, soon()).expect("slot"))
        .collect();
    let queued = {
        let client = Arc::clone(&client);
        spawn_reporting(move || fetch(&client, &request(&["a"])).err())
    };
    let error = finished("the queued request to give up", &queued);
    assert_eq!(error, Some(ReviewHostError::Timeout));
    assert!(
        matches!(listener.accept(), Err(ref refused) if refused.kind() == std::io::ErrorKind::WouldBlock),
        "the queued request connected"
    );
    drop(held);
    assert_eq!(client.slots.waiting(), 0);
}

// ---------------------------------------------------------------------------
// Name-lookup limit
// ---------------------------------------------------------------------------

/// A lookup of a cancelled request keeps its blocking thread after the client
/// is dropped, so the limit that counts it must outlive the client.
#[test]
fn every_production_client_shares_the_processs_name_lookup_limit() {
    let process = process_lookups();
    assert!(Arc::ptr_eq(&process, &process_lookups()));
    for kind in ReviewHostKind::ALL {
        let endpoint = match kind {
            ReviewHostKind::AzureDevOps => ReviewHostEndpoint::new(kind, None, Some("org")),
            other if other.is_self_hosted() => {
                ReviewHostEndpoint::new(other, Some("https://host.example.com/coll"), None)
            }
            other => ReviewHostEndpoint::new(other, None, None),
        }
        .expect("endpoint");
        let client = ReviewHostClient::new(&endpoint, &secret(TOKEN)).expect("client");
        assert!(Arc::ptr_eq(&client.lookups, &process), "{kind:?}");
    }
}

#[test]
fn a_lookup_one_client_left_running_counts_against_the_client_that_replaces_it() {
    let endpoint = ReviewHostEndpoint::new(ReviewHostKind::GitHub, None, None).expect("endpoint");
    let first = ReviewHostClient::new(&endpoint, &secret(TOKEN)).expect("first");
    let before = first.lookups.running();
    // Stands for the lookup of a request that was cancelled: it holds its
    // permit until the system call returns, and the client is dropped first.
    let stuck = first.lookups.try_start().expect("permit");
    drop(first);
    let replacement = ReviewHostClient::new(&endpoint, &secret(TOKEN)).expect("replacement");
    assert_eq!(replacement.lookups.running(), before + 1);
    drop(stuck);
    assert_eq!(replacement.lookups.running(), before);
}

/// The limit is reached, so a client sharing it starts no lookup and sends
/// nothing, however many clients are built in turn; a freed slot works again.
#[test]
fn a_replacement_client_starts_no_lookup_while_the_shared_limit_is_full() {
    let fixture = Fixture::start(1, |_, _, _| json(b"{}"));
    let port = fixture.address.port();
    let base = Url::parse(&format!("http://localhost:{port}/api")).expect("url");
    let shared = Arc::new(LookupLimit::new(1));
    let stuck = shared.try_start().expect("permit");
    let build = || {
        ReviewHostClient::loopback_sharing(
            ReviewHostKind::GitHub,
            base.clone(),
            AddressScope::Any,
            CEILING,
            Arc::clone(&shared),
            &secret(TOKEN),
        )
        .expect("client")
    };
    // The second client replaces the first, as one built for the next
    // operation does after a cancelled one.
    for round in 0..2 {
        let client = build();
        let error = fetch(&client, &request(&["a"])).expect_err("the limit is reached");
        assert_eq!(error, ReviewHostError::DnsFailed, "round {round}");
        drop(client);
        assert_eq!(shared.running(), 1, "a refusal takes no permit");
    }
    drop(stuck);
    let response = fetch(&build(), &request(&["a"])).expect("a freed slot resolves again");
    assert_eq!(response.status(), 200);
    assert_eq!(shared.running(), 0);
    let seen = fixture.finish();
    assert_eq!(
        seen.heads.len(),
        1,
        "only the request after the release connected"
    );
}

/// Every kind's production client refuses a self-signed certificate and
/// offers TLS 1.2 or later only (ADR-0172, CASA 4.1.1 and 4.1.2).
#[test]
fn every_review_host_client_refuses_an_untrusted_certificate() {
    for kind in ReviewHostKind::ALL {
        let endpoint = match kind {
            ReviewHostKind::AzureDevOps => ReviewHostEndpoint::new(kind, None, Some("org")),
            other if other.is_self_hosted() => {
                ReviewHostEndpoint::new(other, Some("https://host.example.com/coll"), None)
            }
            other => ReviewHostEndpoint::new(other, None, None),
        }
        .expect("endpoint");
        let client = ReviewHostClient::new(&endpoint, &secret(TOKEN)).expect("client");
        crate::test_support::assert_refuses_untrusted_certificate(|| {
            client.http_client(&Arc::new(ResolveState::default()))
        });
    }
}
