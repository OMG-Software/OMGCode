//! Tests of the GitHub device flow and its token slots (ADR-0148). Every
//! server is a loopback mock; no test contacts GitHub.

use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

use omgcode_platform::credentials::{CredentialError, CredentialId};
use serde_json::json;

use super::record::{companion_id, initial_record, load_current, store_next};
use super::*;
use crate::review_host::ReviewHostKind;
use crate::web_fetch::address::AddressScope;

const CLIENT: &str = "Ov23liTestClient0001";
const ACCOUNT: u64 = 4242;
const DEVICE_PATH: &str = "/login/device/code";
const TOKEN_PATH: &str = "/login/oauth/access_token";

// --- A loopback mock of github.com ------------------------------------------

type Routes = Arc<Mutex<HashMap<String, VecDeque<(u16, String)>>>>;

struct MockGitHub {
    base: String,
    address: std::net::SocketAddr,
    routes: Routes,
    requests: Arc<Mutex<Vec<(String, String, String)>>>,
    stop: Arc<std::sync::atomic::AtomicBool>,
    server: Option<std::thread::JoinHandle<()>>,
}

impl Drop for MockGitHub {
    /// Stop the server and join it, after a failed assertion too: a wake-up
    /// connection ends its wait in `incoming`.
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
        let _wake = TcpStream::connect(self.address);
        if let Some(server) = self.server.take() {
            // A panic in the server already failed the test that saw it.
            let _ = server.join();
        }
    }
}

impl MockGitHub {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let address = listener.local_addr().expect("address");
        let base = format!("http://{address}");
        let routes: Routes = Arc::default();
        let requests: Arc<Mutex<Vec<(String, String, String)>>> = Arc::default();
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (served_routes, served_requests) = (Arc::clone(&routes), Arc::clone(&requests));
        let stopped = Arc::clone(&stop);
        let server = std::thread::spawn(move || {
            for stream in listener.incoming() {
                if stopped.load(std::sync::atomic::Ordering::SeqCst) {
                    return;
                }
                let Ok(mut stream) = stream else { return };
                // A client that stops sending cannot hold the server.
                if stream
                    .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                    .is_err()
                {
                    continue;
                }
                let Some((path, head, body)) = read_request(&mut stream) else {
                    continue;
                };
                served_requests
                    .lock()
                    .expect("requests")
                    .push((path.clone(), head, body));
                let (status, answer) = served_routes
                    .lock()
                    .expect("routes")
                    .get_mut(&path)
                    .and_then(VecDeque::pop_front)
                    .unwrap_or((500, "{}".to_owned()));
                // Status 0: the request was received, and the connection
                // closes with no answer.
                if status == 0 {
                    continue;
                }
                // Status 1: 200 headers and part of the body, then nothing
                // until the client has given up.
                if status == 1 {
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 X\r\nContent-Type: application/json\r\nContent-Length: 64\r\nConnection: close\r\n\r\n{{\"access_"
                    );
                    let _ = stream.flush();
                    std::thread::sleep(std::time::Duration::from_secs(3));
                    continue;
                }
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
                    answer.len()
                );
            }
        });
        Self {
            base,
            address,
            routes,
            requests,
            stop,
            server: Some(server),
        }
    }

    fn endpoints(&self) -> DeviceEndpoints {
        DeviceEndpoints::loopback(&self.base)
    }

    fn answer(&self, path: &str, status: u16, body: &serde_json::Value) {
        self.routes
            .lock()
            .expect("routes")
            .entry(path.to_owned())
            .or_default()
            .push_back((status, body.to_string()));
    }

    /// Receive the next request to `path` whole, then close with no answer,
    /// as when GitHub handled it and the reply was lost.
    fn hang_up(&self, path: &str) {
        self.routes
            .lock()
            .expect("routes")
            .entry(path.to_owned())
            .or_default()
            .push_back((0, String::new()));
    }

    /// Answer the next request to `path` with 200 headers and a body that
    /// stops partway, as when GitHub's answer was cut short in transit.
    fn stall_body(&self, path: &str) {
        self.routes
            .lock()
            .expect("routes")
            .entry(path.to_owned())
            .or_default()
            .push_back((1, String::new()));
    }

    fn forms_to(&self, path: &str) -> Vec<HashMap<String, String>> {
        self.requests
            .lock()
            .expect("requests")
            .iter()
            .filter(|(seen, _, _)| seen == path)
            .map(|(_, _, body)| form(body))
            .collect()
    }

    fn heads_to(&self, path: &str) -> Vec<String> {
        self.requests
            .lock()
            .expect("requests")
            .iter()
            .filter(|(seen, _, _)| seen == path)
            .map(|(_, head, _)| head.clone())
            .collect()
    }
}

fn read_request(stream: &mut TcpStream) -> Option<(String, String, String)> {
    let mut bytes = Vec::new();
    let mut chunk = [0_u8; 4096];
    let header_end = loop {
        let read = stream.read(&mut chunk).ok()?;
        if read == 0 {
            return None;
        }
        bytes.extend_from_slice(&chunk[..read]);
        if let Some(end) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
            break end + 4;
        }
    };
    let head = String::from_utf8_lossy(&bytes[..header_end]).into_owned();
    let length = head
        .lines()
        .find_map(|line| {
            line.to_ascii_lowercase()
                .strip_prefix("content-length:")
                .map(|value| value.trim().parse::<usize>().unwrap_or(0))
        })
        .unwrap_or(0);
    while bytes.len() < header_end + length {
        let read = stream.read(&mut chunk).ok()?;
        if read == 0 {
            break;
        }
        bytes.extend_from_slice(&chunk[..read]);
    }
    let path = head.split(' ').nth(1)?.to_owned();
    Some((
        path,
        head,
        String::from_utf8_lossy(&bytes[header_end..]).into_owned(),
    ))
}

/// Decode a form body: `+` is not used by [`form_body`], so only `%XX`.
fn form(body: &str) -> HashMap<String, String> {
    let decode = |text: &str| {
        let bytes = text.as_bytes();
        let mut out = Vec::new();
        let mut index = 0;
        while index < bytes.len() {
            if bytes[index] == b'%' {
                out.push(u8::from_str_radix(&text[index + 1..index + 3], 16).expect("hex"));
                index += 3;
            } else {
                out.push(bytes[index]);
                index += 1;
            }
        }
        String::from_utf8(out).expect("utf-8")
    };
    body.split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (name, value) = pair.split_once('=').expect("pair");
            (decode(name), decode(value))
        })
        .collect()
}

fn device_answer() -> serde_json::Value {
    json!({
        "device_code": "3584d83530557fdd1f46af8289938c8ef79f9dc5",
        "user_code": "WDJB-MJHT",
        "verification_uri": VERIFICATION_ADDRESS,
        "expires_in": 900,
        "interval": 5,
    })
}

fn expiring_answer(access: &str, refresh: &str) -> serde_json::Value {
    json!({
        "access_token": access, "token_type": "bearer", "scope": "repo",
        "expires_in": 28800, "refresh_token": refresh, "refresh_token_expires_in": 15_897_600,
    })
}

/// The waits a recording pause was asked for.
type Waits = Arc<Mutex<Vec<Duration>>>;

/// A pause that returns at once and records what it was asked to wait.
fn recording_pause() -> (
    Waits,
    impl Fn(Duration, &CancelToken) -> Result<(), GitHubSignInError>,
) {
    let waits: Waits = Arc::default();
    let seen = Arc::clone(&waits);
    (waits, move |duration: Duration, cancel: &CancelToken| {
        seen.lock().expect("waits").push(duration);
        if cancel.is_cancelled() {
            Err(GitHubSignInError::Cancelled)
        } else {
            Ok(())
        }
    })
}

fn code_from(service: &MockGitHub) -> DeviceCode {
    service.answer(DEVICE_PATH, 200, &device_answer());
    request_device_code(&service.endpoints(), CLIENT, &CancelToken::new()).expect("device code")
}

// --- The device code --------------------------------------------------------

#[test]
fn a_device_code_request_sends_the_client_and_the_repo_scope() {
    let service = MockGitHub::start();
    let code = code_from(&service);
    assert_eq!(code.user_code(), "WDJB-MJHT");
    assert_eq!(code.expires_in(), 900);
    let forms = service.forms_to(DEVICE_PATH);
    assert_eq!(forms.len(), 1);
    assert_eq!(forms[0].get("client_id").map(String::as_str), Some(CLIENT));
    assert_eq!(forms[0].get("scope").map(String::as_str), Some("repo"));
    assert_eq!(forms[0].len(), 2, "nothing else is sent");
    let head = service.heads_to(DEVICE_PATH).remove(0).to_ascii_lowercase();
    assert!(head.contains("accept: application/json"), "{head}");
    // The device code never reaches Debug output.
    assert!(!format!("{code:?}").contains("3584d835"));
}

#[test]
fn a_device_code_answer_that_is_not_the_documented_shape_is_refused() {
    let cases = [
        ("another verification address", {
            let mut answer = device_answer();
            answer["verification_uri"] = json!("https://evil.example/login/device");
            answer
        }),
        ("a user code that is not 4-4", {
            let mut answer = device_answer();
            answer["user_code"] = json!("WDJBMJHT");
            answer
        }),
        ("a lower-case user code", {
            let mut answer = device_answer();
            answer["user_code"] = json!("wdjb-mjht");
            answer
        }),
        ("no device code", {
            let mut answer = device_answer();
            answer
                .as_object_mut()
                .expect("object")
                .remove("device_code");
            answer
        }),
        ("a zero lifetime", {
            let mut answer = device_answer();
            answer["expires_in"] = json!(0);
            answer
        }),
    ];
    for (case, answer) in cases {
        let service = MockGitHub::start();
        service.answer(DEVICE_PATH, 200, &answer);
        assert_eq!(
            request_device_code(&service.endpoints(), CLIENT, &CancelToken::new()).unwrap_err(),
            GitHubSignInError::Malformed,
            "{case}"
        );
    }
}

#[test]
fn a_device_code_lifetime_and_interval_are_bounded() {
    let service = MockGitHub::start();
    let mut answer = device_answer();
    answer["expires_in"] = json!(86_400);
    answer["interval"] = json!(1);
    service.answer(DEVICE_PATH, 200, &answer);
    let code =
        request_device_code(&service.endpoints(), CLIENT, &CancelToken::new()).expect("code");
    assert_eq!(code.expires_in(), 30 * 60);
    assert_eq!(code.interval, MIN_INTERVAL);
}

#[test]
fn github_refusals_of_a_device_code_keep_their_meaning() {
    for (error, expected) in [
        (
            "device_flow_disabled",
            GitHubSignInError::DeviceFlowDisabled,
        ),
        (
            "incorrect_client_credentials",
            GitHubSignInError::ClientRefused,
        ),
        ("something_new", GitHubSignInError::Refused),
    ] {
        let service = MockGitHub::start();
        service.answer(DEVICE_PATH, 200, &json!({ "error": error }));
        assert_eq!(
            request_device_code(&service.endpoints(), CLIENT, &CancelToken::new()).unwrap_err(),
            expected,
            "{error}"
        );
    }
    let service = MockGitHub::start();
    service.answer(DEVICE_PATH, 503, &json!({}));
    assert_eq!(
        request_device_code(&service.endpoints(), CLIENT, &CancelToken::new()).unwrap_err(),
        GitHubSignInError::HttpStatus(503),
        "a failure status without the documented fields"
    );
}

#[test]
fn an_invalid_client_id_is_refused_before_any_request() {
    let service = MockGitHub::start();
    for client in ["", "has space", "a/b", &"x".repeat(MAX_CLIENT_ID_BYTES + 1)] {
        assert_eq!(
            request_device_code(&service.endpoints(), client, &CancelToken::new()).unwrap_err(),
            GitHubSignInError::ClientRefused,
            "{client:?}"
        );
    }
    assert!(service.forms_to(DEVICE_PATH).is_empty());
    assert!(valid_client_id(CLIENT));
    assert!(valid_client_id("Iv1.0123456789abcdef"));
}

// --- Polling ------------------------------------------------------------------

#[test]
fn polling_waits_through_pending_and_slow_down_and_returns_the_tokens() {
    let service = MockGitHub::start();
    let code = code_from(&service);
    service.answer(TOKEN_PATH, 200, &json!({"error": "authorization_pending"}));
    service.answer(
        TOKEN_PATH,
        200,
        &json!({"error": "slow_down", "interval": 10}),
    );
    service.answer(TOKEN_PATH, 200, &json!({"error": "slow_down"}));
    service.answer(
        TOKEN_PATH,
        200,
        &expiring_answer("ghu_access", "ghr_refresh"),
    );
    let (waits, pause) = recording_pause();
    let tokens = wait_for_tokens(
        &service.endpoints(),
        CLIENT,
        &code,
        &pause,
        &CancelToken::new(),
    )
    .expect("tokens");
    assert_eq!(tokens.access_token.as_str(), "ghu_access");
    assert_eq!(
        tokens.refresh_token.as_ref().map(|token| token.as_str()),
        Some("ghr_refresh")
    );
    assert!(tokens.expires_at.is_some() && tokens.refresh_expires_at.is_some());
    assert_eq!(tokens.scopes, vec!["repo".to_owned()]);
    // 5 s, then 5 s after pending, then the named 10 s, then 10 + 5 s.
    assert_eq!(
        *waits.lock().expect("waits"),
        [5, 5, 10, 15].map(Duration::from_secs).to_vec()
    );
    let forms = service.forms_to(TOKEN_PATH);
    assert_eq!(forms.len(), 4);
    for form in forms {
        assert_eq!(form.get("client_id").map(String::as_str), Some(CLIENT));
        assert_eq!(
            form.get("device_code").map(String::as_str),
            Some("3584d83530557fdd1f46af8289938c8ef79f9dc5")
        );
        assert_eq!(
            form.get("grant_type").map(String::as_str),
            Some("urn:ietf:params:oauth:grant-type:device_code")
        );
    }
    assert!(!format!("{tokens:?}").contains("ghu_access"));
}

#[test]
fn a_non_expiring_token_has_no_refresh_token() {
    let service = MockGitHub::start();
    let code = code_from(&service);
    service.answer(
        TOKEN_PATH,
        200,
        &json!({"access_token": "gho_plain", "token_type": "bearer", "scope": "repo,gist"}),
    );
    let (_, pause) = recording_pause();
    let tokens = wait_for_tokens(
        &service.endpoints(),
        CLIENT,
        &code,
        &pause,
        &CancelToken::new(),
    )
    .expect("tokens");
    assert!(tokens.refresh_token.is_none() && tokens.expires_at.is_none());
    assert_eq!(tokens.scopes, vec!["repo".to_owned(), "gist".to_owned()]);
}

#[test]
fn polling_ends_on_refusal_expiry_or_cancel() {
    for (error, expected) in [
        ("access_denied", GitHubSignInError::AccessDenied),
        ("expired_token", GitHubSignInError::Expired),
        ("token_expired", GitHubSignInError::Expired),
        ("incorrect_device_code", GitHubSignInError::Refused),
    ] {
        let service = MockGitHub::start();
        let code = code_from(&service);
        service.answer(TOKEN_PATH, 200, &json!({ "error": error }));
        let (_, pause) = recording_pause();
        assert_eq!(
            wait_for_tokens(
                &service.endpoints(),
                CLIENT,
                &code,
                &pause,
                &CancelToken::new()
            )
            .unwrap_err(),
            expected,
            "{error}"
        );
    }
    // The code's lifetime passes while the operator has not answered.
    let service = MockGitHub::start();
    let mut answer = device_answer();
    answer["expires_in"] = json!(1);
    service.answer(DEVICE_PATH, 200, &answer);
    let code =
        request_device_code(&service.endpoints(), CLIENT, &CancelToken::new()).expect("code");
    let slow = |_: Duration, _: &CancelToken| {
        std::thread::sleep(Duration::from_millis(1100));
        Ok(())
    };
    assert_eq!(
        wait_for_tokens(
            &service.endpoints(),
            CLIENT,
            &code,
            &slow,
            &CancelToken::new()
        )
        .unwrap_err(),
        GitHubSignInError::Expired
    );
    assert!(
        service.forms_to(TOKEN_PATH).is_empty(),
        "no poll after expiry"
    );
    // A cancel stops the wait before the next poll.
    let service = MockGitHub::start();
    let code = code_from(&service);
    let cancel = CancelToken::new();
    cancel.cancel();
    assert_eq!(
        wait_for_tokens(&service.endpoints(), CLIENT, &code, &pause, &cancel).unwrap_err(),
        GitHubSignInError::Cancelled
    );
    assert!(service.forms_to(TOKEN_PATH).is_empty());
}

#[test]
fn a_poll_whose_answer_is_lost_or_not_an_oauth_answer_may_have_issued_a_token() {
    // GitHub received the poll and the reply was lost.
    let service = MockGitHub::start();
    let code = code_from(&service);
    service.hang_up(TOKEN_PATH);
    let (_, pause) = recording_pause();
    assert_eq!(
        wait_for_tokens(
            &service.endpoints(),
            CLIENT,
            &code,
            &pause,
            &CancelToken::new()
        )
        .unwrap_err(),
        GitHubSignInError::TokenUncertain
    );
    assert_eq!(service.forms_to(TOKEN_PATH).len(), 1, "the poll arrived");
    // GitHub sent 200 headers and the body read ran past the code's end: the
    // answer may have held a token, so it is uncertain, not malformed or
    // expired.
    let service = MockGitHub::start();
    let mut answer = device_answer();
    answer["expires_in"] = json!(1);
    service.answer(DEVICE_PATH, 200, &answer);
    let short =
        request_device_code(&service.endpoints(), CLIENT, &CancelToken::new()).expect("code");
    service.stall_body(TOKEN_PATH);
    let started = std::time::Instant::now();
    assert_eq!(
        wait_for_tokens(
            &service.endpoints(),
            CLIENT,
            &short,
            &pause,
            &CancelToken::new()
        )
        .unwrap_err(),
        GitHubSignInError::TokenUncertain
    );
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "the code's end cut the read short"
    );
    // A failed status with no OAuth answer.
    let service = MockGitHub::start();
    let code = code_from(&service);
    service.answer(TOKEN_PATH, 503, &json!({}));
    assert_eq!(
        wait_for_tokens(
            &service.endpoints(),
            CLIENT,
            &code,
            &pause,
            &CancelToken::new()
        )
        .unwrap_err(),
        GitHubSignInError::TokenUncertain
    );
}

#[test]
fn a_token_answer_that_is_not_the_documented_shape_is_not_used() {
    // Each is refused, and since it may carry a token it is reported as
    // one GitHub may have issued.
    let cases = [
        (
            "not bearer",
            json!({"access_token": "a", "token_type": "mac", "scope": "repo"}),
        ),
        (
            "an expiry with no refresh token",
            json!({"access_token": "a", "token_type": "bearer", "scope": "repo", "expires_in": 28800}),
        ),
        (
            "a refresh token with no expiry",
            json!({"access_token": "a", "token_type": "bearer", "scope": "repo", "refresh_token": "r"}),
        ),
        (
            "a token with a space",
            json!({"access_token": "a b", "token_type": "bearer", "scope": "repo"}),
        ),
        (
            "an unbounded lifetime",
            json!({"access_token": "a", "token_type": "bearer", "scope": "repo",
                   "expires_in": 999_999_999, "refresh_token": "r"}),
        ),
        (
            "a scope that is not a scope",
            json!({"access_token": "a", "token_type": "bearer", "scope": "REPO!"}),
        ),
    ];
    for (case, answer) in cases {
        let service = MockGitHub::start();
        let code = code_from(&service);
        service.answer(TOKEN_PATH, 200, &answer);
        let (_, pause) = recording_pause();
        assert_eq!(
            wait_for_tokens(
                &service.endpoints(),
                CLIENT,
                &code,
                &pause,
                &CancelToken::new()
            )
            .unwrap_err(),
            GitHubSignInError::TokenUncertain,
            "{case}"
        );
    }
    // A duplicate key is refused, not resolved.
    let service = MockGitHub::start();
    let code = code_from(&service);
    service
        .routes
        .lock()
        .expect("routes")
        .entry(TOKEN_PATH.to_owned())
        .or_default()
        .push_back((
            200,
            r#"{"access_token":"a","access_token":"b","token_type":"bearer"}"#.to_owned(),
        ));
    let (_, pause) = recording_pause();
    assert_eq!(
        wait_for_tokens(
            &service.endpoints(),
            CLIENT,
            &code,
            &pause,
            &CancelToken::new()
        )
        .unwrap_err(),
        GitHubSignInError::TokenUncertain
    );
}

// --- Refresh -------------------------------------------------------------------

#[test]
fn a_refresh_sends_the_documented_form_with_no_secret() {
    let service = MockGitHub::start();
    service.answer(TOKEN_PATH, 200, &expiring_answer("ghu_two", "ghr_two"));
    let tokens =
        refresh(&service.endpoints(), CLIENT, "ghr_one", &CancelToken::new()).expect("refresh");
    assert_eq!(tokens.access_token.as_str(), "ghu_two");
    let forms = service.forms_to(TOKEN_PATH);
    assert_eq!(forms.len(), 1);
    assert_eq!(
        forms[0].get("grant_type").map(String::as_str),
        Some("refresh_token")
    );
    assert_eq!(
        forms[0].get("refresh_token").map(String::as_str),
        Some("ghr_one")
    );
    assert_eq!(forms[0].get("client_id").map(String::as_str), Some(CLIENT));
    assert!(!forms[0].contains_key("client_secret"));
}

#[test]
fn a_refused_or_incomplete_refresh_needs_a_new_sign_in() {
    let service = MockGitHub::start();
    service.answer(TOKEN_PATH, 200, &json!({"error": "bad_refresh_token"}));
    assert_eq!(
        refresh(&service.endpoints(), CLIENT, "ghr_one", &CancelToken::new()).unwrap_err(),
        GitHubSignInError::SignInRequired
    );
    // The old refresh token is spent, so an answer without a new one is no use.
    let service = MockGitHub::start();
    service.answer(
        TOKEN_PATH,
        200,
        &json!({"access_token": "ghu_two", "token_type": "bearer", "scope": "repo"}),
    );
    assert_eq!(
        refresh(&service.endpoints(), CLIENT, "ghr_one", &CancelToken::new()).unwrap_err(),
        GitHubSignInError::Malformed
    );
}

// --- The account ----------------------------------------------------------------

#[test]
fn the_account_is_read_from_the_user_endpoint() {
    let service = MockGitHub::start();
    service.answer(
        "/user",
        200,
        &json!({"id": ACCOUNT, "login": "octo-cat", "name": "x"}),
    );
    let client = ReviewHostClient::loopback(
        ReviewHostKind::GitHub,
        Url::parse(&format!("{}/", service.base)).expect("base"),
        AddressScope::Any,
        Duration::from_secs(10),
        &Secret::new(b"ghu_access".to_vec()).expect("secret"),
    )
    .expect("client");
    let account = read_account(&client, &CancelToken::new()).expect("account");
    assert_eq!(
        account,
        GitHubAccount {
            id: ACCOUNT,
            login: "octo-cat".to_owned()
        }
    );
    let head = service.heads_to("/user").remove(0).to_ascii_lowercase();
    assert!(head.contains("authorization: bearer ghu_access"), "{head}");
    for answer in [
        json!({"id": 0, "login": "octo-cat"}),
        json!({"id": ACCOUNT, "login": "has space"}),
        json!({"login": "octo-cat"}),
    ] {
        service.answer("/user", 200, &answer);
        assert_eq!(
            read_account(&client, &CancelToken::new()).unwrap_err(),
            GitHubSignInError::AccountUnreadable,
            "{answer}"
        );
    }
    service.answer("/user", 401, &json!({"message": "Bad credentials"}));
    assert_eq!(
        read_account(&client, &CancelToken::new()).unwrap_err(),
        GitHubSignInError::AccountUnreadable
    );
}

// --- The token slots --------------------------------------------------------------

#[derive(Default)]
struct MemoryStore {
    items: Mutex<HashMap<String, Vec<u8>>>,
}

impl SlotStore for MemoryStore {
    fn load(&self, id: &CredentialId) -> Result<Secret, CredentialError> {
        let items = self.items.lock().expect("items");
        let bytes = items.get(id.as_str()).ok_or(CredentialError::NotFound)?;
        Secret::new(bytes.clone())
    }

    fn store(&self, id: &CredentialId, secret: &Secret) -> Result<(), CredentialError> {
        let mut items = self.items.lock().expect("items");
        if items.contains_key(id.as_str()) {
            return Err(CredentialError::AlreadyExists);
        }
        items.insert(id.as_str().to_owned(), secret.expose().to_vec());
        Ok(())
    }

    fn delete(&self, id: &CredentialId) -> Result<(), CredentialError> {
        self.items
            .lock()
            .expect("items")
            .remove(id.as_str())
            .map(|_| ())
            .ok_or(CredentialError::NotFound)
    }
}

fn binding_id() -> CredentialId {
    CredentialId::parse(&uuid::Uuid::new_v4().simple().to_string()).expect("id")
}

fn tokens(access: &str, refresh: Option<&str>, expires_at: Option<u64>) -> GitHubTokens {
    GitHubTokens {
        access_token: Zeroizing::new(access.to_owned()),
        refresh_token: refresh.map(|token| Zeroizing::new(token.to_owned())),
        expires_at,
        refresh_expires_at: expires_at.map(|at| at + 1_000_000),
        scopes: vec!["repo".to_owned()],
    }
}

fn slots(id: &CredentialId) -> SignInSlots<'_> {
    SignInSlots {
        binding_id: id,
        client_id: CLIENT,
        account_id: ACCOUNT,
    }
}

fn signed_in(store: &MemoryStore, id: &CredentialId, first: &GitHubTokens) {
    store
        .store(id, &initial_record(CLIENT, ACCOUNT, first).expect("record"))
        .expect("store");
}

#[test]
fn the_companion_slot_is_distinct_from_the_chatgpt_one() {
    let id = binding_id();
    assert_eq!(companion_id(&id), companion_id(&id));
    assert_ne!(companion_id(&id), id);
    assert_ne!(
        companion_id(&id),
        crate::provider::chatgpt::companion_credential_id(&id)
    );
}

#[test]
fn records_alternate_slots_and_another_registration_is_unreadable() {
    let store = MemoryStore::default();
    let id = binding_id();
    signed_in(&store, &id, &tokens("one", Some("r1"), Some(1)));
    let first = load_current(&store, slots(&id)).expect("first");
    assert_eq!((first.generation(), first.slot()), (1, &id));
    store_next(
        &store,
        slots(&id),
        &first,
        &tokens("two", Some("r2"), Some(2)),
    )
    .expect("next");
    let second = load_current(&store, slots(&id)).expect("second");
    assert_eq!(second.generation(), 2);
    assert_eq!(second.slot(), &companion_id(&id));
    assert_eq!(second.tokens.access_token.as_str(), "two");
    store_next(
        &store,
        slots(&id),
        &second,
        &tokens("three", Some("r3"), Some(3)),
    )
    .expect("third");
    let third = load_current(&store, slots(&id)).expect("third");
    assert_eq!((third.generation(), third.slot()), (3, &id));
    // A record for another client or account is never read as this one's.
    let other = SignInSlots {
        binding_id: &id,
        client_id: "Ov23liAnotherClient0",
        account_id: ACCOUNT,
    };
    assert_eq!(
        load_current(&store, other).unwrap_err(),
        GitHubSignInError::TokenStore
    );
    let other_account = SignInSlots {
        account_id: ACCOUNT + 1,
        ..slots(&id)
    };
    assert_eq!(
        load_current(&store, other_account).unwrap_err(),
        GitHubSignInError::TokenStore
    );
    assert_eq!(
        load_current(&MemoryStore::default(), slots(&id)).unwrap_err(),
        GitHubSignInError::SignInRequired
    );
}

#[test]
fn a_token_far_from_expiry_or_without_one_is_not_refreshed() {
    let root = tempfile::tempdir().expect("root");
    let service = MockGitHub::start();
    for first in [
        tokens("plain", None, None),
        tokens("fresh", Some("r1"), Some(now_seconds() + 8 * 60 * 60)),
    ] {
        let store = MemoryStore::default();
        let id = binding_id();
        signed_in(&store, &id, &first);
        assert_eq!(
            refresh_if_due(
                root.path(),
                &store,
                &service.endpoints(),
                slots(&id),
                &CancelToken::new()
            ),
            Ok(RefreshOutcome::NotDue)
        );
        let token = stored_access_token(root.path(), &store, slots(&id)).expect("token");
        assert_eq!(token.expose(), first.access_token.as_bytes());
    }
    assert!(service.forms_to(TOKEN_PATH).is_empty(), "nothing was sent");
}

#[test]
fn a_token_near_expiry_is_refreshed_once_and_the_new_one_is_read() {
    let root = tempfile::tempdir().expect("root");
    let service = MockGitHub::start();
    let store = MemoryStore::default();
    let id = binding_id();
    signed_in(
        &store,
        &id,
        &tokens("old", Some("ghr_old"), Some(now_seconds() + 10)),
    );
    // A token this close to its end is not handed out.
    assert_eq!(
        stored_access_token(root.path(), &store, slots(&id)).unwrap_err(),
        GitHubSignInError::TokenExpired
    );
    service.answer(TOKEN_PATH, 200, &expiring_answer("ghu_new", "ghr_new"));
    assert_eq!(
        refresh_if_due(
            root.path(),
            &store,
            &service.endpoints(),
            slots(&id),
            &CancelToken::new()
        ),
        Ok(RefreshOutcome::Refreshed)
    );
    let forms = service.forms_to(TOKEN_PATH);
    assert_eq!(forms.len(), 1);
    assert_eq!(
        forms[0].get("refresh_token").map(String::as_str),
        Some("ghr_old")
    );
    let token = stored_access_token(root.path(), &store, slots(&id)).expect("token");
    assert_eq!(token.expose(), b"ghu_new");
    // The new token has eight hours left, so the next check sends nothing.
    assert_eq!(
        refresh_if_due(
            root.path(),
            &store,
            &service.endpoints(),
            slots(&id),
            &CancelToken::new()
        ),
        Ok(RefreshOutcome::NotDue)
    );
    assert_eq!(service.forms_to(TOKEN_PATH).len(), 1);
}

#[test]
fn an_ended_or_unrefreshable_sign_in_gives_no_token_and_sends_nothing() {
    let root = tempfile::tempdir().expect("root");
    let service = MockGitHub::start();
    // An ended session: its marker stops every read and refresh.
    let store = MemoryStore::default();
    let id = binding_id();
    signed_in(
        &store,
        &id,
        &tokens("old", Some("ghr_old"), Some(now_seconds() + 10)),
    );
    drop(end_session(root.path(), &id).expect("lock"));
    assert_eq!(
        refresh_if_due(
            root.path(),
            &store,
            &service.endpoints(),
            slots(&id),
            &CancelToken::new()
        ),
        Err(GitHubSignInError::SignInRequired)
    );
    assert_eq!(
        stored_access_token(root.path(), &store, slots(&id)).unwrap_err(),
        GitHubSignInError::SignInRequired
    );
    // A refresh token past its own expiry is not sent.
    let store = MemoryStore::default();
    let id = binding_id();
    let mut spent = tokens("old", Some("ghr_old"), Some(now_seconds() + 10));
    spent.refresh_expires_at = Some(now_seconds().saturating_sub(1));
    signed_in(&store, &id, &spent);
    assert_eq!(
        refresh_if_due(
            root.path(),
            &store,
            &service.endpoints(),
            slots(&id),
            &CancelToken::new()
        ),
        Err(GitHubSignInError::SignInRequired)
    );
    assert!(service.forms_to(TOKEN_PATH).is_empty(), "nothing was sent");
    // A refused refresh leaves the record as it was.
    let store = MemoryStore::default();
    let id = binding_id();
    signed_in(
        &store,
        &id,
        &tokens("old", Some("ghr_old"), Some(now_seconds() + 10)),
    );
    service.answer(TOKEN_PATH, 200, &json!({"error": "bad_refresh_token"}));
    assert_eq!(
        refresh_if_due(
            root.path(),
            &store,
            &service.endpoints(),
            slots(&id),
            &CancelToken::new()
        ),
        Err(GitHubSignInError::SignInRequired)
    );
    assert_eq!(
        load_current(&store, slots(&id)).expect("kept").generation(),
        1
    );
}

/// A store whose writes fail, to stand for a protected store that breaks
/// after GitHub answered a refresh.
struct UnwritableStore(MemoryStore);

impl SlotStore for UnwritableStore {
    fn load(&self, id: &CredentialId) -> Result<Secret, CredentialError> {
        self.0.load(id)
    }

    fn store(&self, _: &CredentialId, _: &Secret) -> Result<(), CredentialError> {
        Err(CredentialError::Unavailable("injected failure".to_owned()))
    }

    fn delete(&self, id: &CredentialId) -> Result<(), CredentialError> {
        self.0.delete(id)
    }
}

/// An address nothing can listen on, so a request to it never gets an
/// answer and no other test can take it.
fn unanswered() -> DeviceEndpoints {
    DeviceEndpoints::loopback("http://127.0.0.1:0")
}

fn due_in(seconds: u64) -> GitHubTokens {
    tokens("ghu_old", Some("ghr_old"), Some(now_seconds() + seconds))
}

#[test]
fn a_refresh_with_no_answer_is_refused_to_readers_and_tried_again() {
    let root = tempfile::tempdir().expect("root");
    let store = MemoryStore::default();
    let id = binding_id();
    signed_in(&store, &id, &due_in(30 * 60));
    // No answer: GitHub may or may not have spent the pair.
    assert!(
        refresh_if_due(
            root.path(),
            &store,
            &unanswered(),
            slots(&id),
            &CancelToken::new()
        )
        .is_err()
    );
    assert_eq!(
        stored_access_token(root.path(), &store, slots(&id)).unwrap_err(),
        GitHubSignInError::RefreshUnfinished
    );
    // The next refresh tries again and its stored pair is read.
    let service = MockGitHub::start();
    service.answer(TOKEN_PATH, 200, &expiring_answer("ghu_new", "ghr_new"));
    assert_eq!(
        refresh_if_due(
            root.path(),
            &store,
            &service.endpoints(),
            slots(&id),
            &CancelToken::new()
        ),
        Ok(RefreshOutcome::Refreshed)
    );
    let token = stored_access_token(root.path(), &store, slots(&id)).expect("token");
    assert_eq!(token.expose(), b"ghu_new");
}

#[test]
fn a_refresh_github_refused_keeps_the_old_token_usable() {
    let root = tempfile::tempdir().expect("root");
    let service = MockGitHub::start();
    let store = MemoryStore::default();
    let id = binding_id();
    signed_in(&store, &id, &due_in(30 * 60));
    // An OAuth error answer shows GitHub refused the request.
    service.answer(
        TOKEN_PATH,
        200,
        &json!({"error": "incorrect_client_credentials"}),
    );
    assert_eq!(
        refresh_if_due(
            root.path(),
            &store,
            &service.endpoints(),
            slots(&id),
            &CancelToken::new()
        ),
        Err(GitHubSignInError::ClientRefused)
    );
    let token = stored_access_token(root.path(), &store, slots(&id)).expect("token");
    assert_eq!(token.expose(), b"ghu_old");
}

#[test]
fn a_refresh_failure_that_does_not_show_the_pair_kept_keeps_the_marker() {
    // A failed status with no OAuth answer, which a proxy may send after
    // GitHub handled the request, and an OAuth error code OMGCode does not
    // name, whose meaning it cannot know.
    for (status, answer, expected) in [
        (503, json!({}), GitHubSignInError::HttpStatus(503)),
        (
            200,
            json!({"error": "something_new"}),
            GitHubSignInError::Refused,
        ),
    ] {
        let root = tempfile::tempdir().expect("root");
        let service = MockGitHub::start();
        let store = MemoryStore::default();
        let id = binding_id();
        signed_in(&store, &id, &due_in(30 * 60));
        service.answer(TOKEN_PATH, status, &answer);
        assert_eq!(
            refresh_if_due(
                root.path(),
                &store,
                &service.endpoints(),
                slots(&id),
                &CancelToken::new()
            ),
            Err(expected)
        );
        assert_eq!(
            stored_access_token(root.path(), &store, slots(&id)).unwrap_err(),
            GitHubSignInError::RefreshUnfinished,
            "{answer}"
        );
    }
}

#[test]
fn a_refused_retry_keeps_an_unfinished_refresh_marker() {
    let root = tempfile::tempdir().expect("root");
    let service = MockGitHub::start();
    let store = MemoryStore::default();
    let id = binding_id();
    signed_in(&store, &id, &due_in(30 * 60));
    // GitHub receives the refresh and the reply is lost, so it may have
    // spent the pair.
    service.hang_up(TOKEN_PATH);
    assert!(
        refresh_if_due(
            root.path(),
            &store,
            &service.endpoints(),
            slots(&id),
            &CancelToken::new()
        )
        .is_err()
    );
    assert_eq!(service.forms_to(TOKEN_PATH).len(), 1, "the refresh arrived");
    assert_eq!(
        stored_access_token(root.path(), &store, slots(&id)).unwrap_err(),
        GitHubSignInError::RefreshUnfinished
    );
    // An OAuth refusal of the retry does not show what became of the first
    // request, so the marker stays.
    service.answer(
        TOKEN_PATH,
        200,
        &json!({"error": "incorrect_client_credentials"}),
    );
    assert_eq!(
        refresh_if_due(
            root.path(),
            &store,
            &service.endpoints(),
            slots(&id),
            &CancelToken::new()
        ),
        Err(GitHubSignInError::ClientRefused)
    );
    assert_eq!(service.forms_to(TOKEN_PATH).len(), 2, "the retry was sent");
    assert_eq!(
        stored_access_token(root.path(), &store, slots(&id)).unwrap_err(),
        GitHubSignInError::RefreshUnfinished
    );
}

#[test]
fn an_expired_refresh_token_ends_the_sign_in() {
    let root = tempfile::tempdir().expect("root");
    let service = MockGitHub::start();
    let store = MemoryStore::default();
    let id = binding_id();
    let mut tokens = due_in(30 * 60);
    tokens.refresh_expires_at = Some(now_seconds() - 1);
    signed_in(&store, &id, &tokens);
    assert_eq!(
        refresh_if_due(
            root.path(),
            &store,
            &service.endpoints(),
            slots(&id),
            &CancelToken::new()
        ),
        Err(GitHubSignInError::SignInRequired)
    );
    assert!(service.forms_to(TOKEN_PATH).is_empty(), "nothing was sent");
    assert_eq!(
        stored_access_token(root.path(), &store, slots(&id)).unwrap_err(),
        GitHubSignInError::SignInRequired
    );
}

/// A reader refuses a token whose refresh token has expired even when no
/// refresh ran to write the signed-out marker, so the old access token is
/// not handed out until its own expiry.
#[test]
fn a_reader_refuses_a_token_whose_refresh_token_expired_without_a_marker() {
    let root = tempfile::tempdir().expect("root");
    let store = MemoryStore::default();
    let id = binding_id();
    let mut tokens = due_in(30 * 60);
    tokens.refresh_expires_at = Some(now_seconds() - 1);
    signed_in(&store, &id, &tokens);
    assert_eq!(
        stored_access_token(root.path(), &store, slots(&id)).unwrap_err(),
        GitHubSignInError::SignInRequired
    );
    // A refresh marker left beside it does not hide that: no refresh can
    // renew the token, so the reader asks for a sign-in, not a refresh.
    SessionLock::acquire(root.path(), &id, &CancelToken::new())
        .expect("lock")
        .mark_refreshing()
        .expect("marker");
    assert_eq!(
        stored_access_token(root.path(), &store, slots(&id)).unwrap_err(),
        GitHubSignInError::SignInRequired
    );
    // The same token with a live refresh token is still handed out.
    let live = binding_id();
    tokens.refresh_expires_at = Some(now_seconds() + 24 * 60 * 60);
    signed_in(&store, &live, &tokens);
    assert!(stored_access_token(root.path(), &store, slots(&live)).is_ok());
    // With a refresh marker, a live refresh token waits for that refresh.
    SessionLock::acquire(root.path(), &live, &CancelToken::new())
        .expect("lock")
        .mark_refreshing()
        .expect("marker");
    assert_eq!(
        stored_access_token(root.path(), &store, slots(&live)).unwrap_err(),
        GitHubSignInError::RefreshUnfinished
    );
}

#[test]
fn an_unfinished_refresh_of_a_token_without_an_expiry_asks_for_a_sign_in() {
    let root = tempfile::tempdir().expect("root");
    let service = MockGitHub::start();
    let store = MemoryStore::default();
    let id = binding_id();
    // A token without an expiry has no refresh token to renew it with.
    signed_in(&store, &id, &tokens("ghu_old", None, None));
    // Not due, and no earlier refresh: nothing is sent.
    assert_eq!(
        refresh_if_due(
            root.path(),
            &store,
            &service.endpoints(),
            slots(&id),
            &CancelToken::new()
        ),
        Ok(RefreshOutcome::NotDue)
    );
    assert!(service.forms_to(TOKEN_PATH).is_empty(), "nothing was sent");
    // A marker that a refresh left is not skipped as not due: nothing can
    // renew the token, so the refresh says to sign in again rather than
    // leave readers refusing it with no way out.
    SessionLock::acquire(root.path(), &id, &CancelToken::new())
        .expect("lock")
        .mark_refreshing()
        .expect("marker");
    assert_eq!(
        refresh_if_due(
            root.path(),
            &store,
            &service.endpoints(),
            slots(&id),
            &CancelToken::new()
        ),
        Err(GitHubSignInError::SignInRequired)
    );
    assert!(service.forms_to(TOKEN_PATH).is_empty(), "nothing was sent");
    assert_eq!(
        stored_access_token(root.path(), &store, slots(&id)).unwrap_err(),
        GitHubSignInError::RefreshUnfinished
    );
}

#[test]
fn a_refreshed_pair_that_cannot_be_stored_ends_the_sign_in() {
    let root = tempfile::tempdir().expect("root");
    let service = MockGitHub::start();
    let store = UnwritableStore(MemoryStore::default());
    let id = binding_id();
    signed_in(&store.0, &id, &due_in(30 * 60));
    service.answer(TOKEN_PATH, 200, &expiring_answer("ghu_new", "ghr_new"));
    assert_eq!(
        refresh_if_due(
            root.path(),
            &store,
            &service.endpoints(),
            slots(&id),
            &CancelToken::new()
        ),
        Err(GitHubSignInError::SignInRequired)
    );
    // The old token, which GitHub ended, is never handed out.
    assert_eq!(
        stored_access_token(root.path(), &store, slots(&id)).unwrap_err(),
        GitHubSignInError::SignInRequired
    );
    // The refresh marker stays too, so readers still refuse the old token
    // if the sign-out marker could not be written.
    let lock = SessionLock::acquire(root.path(), &id, &CancelToken::new()).expect("lock");
    assert!(lock.is_refreshing().expect("marker"));
}

#[test]
fn a_refreshed_pair_with_narrower_scopes_is_not_stored() {
    let root = tempfile::tempdir().expect("root");
    let service = MockGitHub::start();
    let store = MemoryStore::default();
    let id = binding_id();
    signed_in(&store, &id, &due_in(30 * 60));
    let mut narrowed = expiring_answer("ghu_new", "ghr_new");
    narrowed["scope"] = json!("read:user");
    service.answer(TOKEN_PATH, 200, &narrowed);
    assert_eq!(
        refresh_if_due(
            root.path(),
            &store,
            &service.endpoints(),
            slots(&id),
            &CancelToken::new()
        ),
        Err(GitHubSignInError::ScopeMissing)
    );
    assert_eq!(
        load_current(&store, slots(&id)).expect("kept").generation(),
        1
    );
    assert_eq!(
        stored_access_token(root.path(), &store, slots(&id)).unwrap_err(),
        GitHubSignInError::SignInRequired
    );
    // An answer that names no scopes keeps the recorded ones.
    let store = MemoryStore::default();
    let id = binding_id();
    signed_in(&store, &id, &due_in(30 * 60));
    let mut unnamed = expiring_answer("ghu_new", "ghr_new");
    unnamed["scope"] = json!("");
    service.answer(TOKEN_PATH, 200, &unnamed);
    assert_eq!(
        refresh_if_due(
            root.path(),
            &store,
            &service.endpoints(),
            slots(&id),
            &CancelToken::new()
        ),
        Ok(RefreshOutcome::Refreshed)
    );
    let current = load_current(&store, slots(&id)).expect("current");
    assert_eq!(current.tokens.scopes, ["repo"]);
}

#[test]
fn every_error_has_a_stable_code_and_no_token_text() {
    for error in [
        GitHubSignInError::Cancelled,
        GitHubSignInError::Expired,
        GitHubSignInError::AccessDenied,
        GitHubSignInError::DeviceFlowDisabled,
        GitHubSignInError::ClientRefused,
        GitHubSignInError::Refused,
        GitHubSignInError::HttpStatus(500),
        GitHubSignInError::Malformed,
        GitHubSignInError::Transport,
        GitHubSignInError::Browser,
        GitHubSignInError::AccountUnreadable,
        GitHubSignInError::SignInRequired,
        GitHubSignInError::TokenExpired,
        GitHubSignInError::TokenStore,
        GitHubSignInError::ScopeMissing,
        GitHubSignInError::RefreshUnfinished,
        GitHubSignInError::TokenUncertain,
    ] {
        assert!(!error.code().is_empty());
        assert!(!error.to_string().is_empty());
    }
    assert!(valid_user_code("WDJB-MJHT") && valid_user_code("1234-ABCD"));
    assert!(!valid_user_code("WDJB_MJHT") && !valid_user_code("WDJB-MJH"));
    assert!(valid_login("octo-cat") && !valid_login(&"a".repeat(40)));
}

/// The device-flow client refuses a self-signed certificate and offers
/// TLS 1.2 or later only (ADR-0172, CASA 4.1.1 and 4.1.2).
#[test]
fn the_device_flow_client_refuses_an_untrusted_certificate() {
    crate::test_support::assert_refuses_untrusted_certificate(|| {
        device_client(&DeviceEndpoints::github())
    });
}
