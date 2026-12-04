//! A loopback host for adapter and fetch tests: plain HTTP on 127.0.0.1, one
//! connection per request, answers chosen by the request target. Tests only.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use reqwest::Url;

use crate::control::Secret;
use crate::review_host::{ReviewHostClient, ReviewHostKind};
use crate::test_support::{await_client_close, bind_fixture_listener};
use crate::web_fetch::address::AddressScope;

pub(crate) const TOKEN: &str = "tok_SECRET_review_123";

/// One answer the fixture sends.
#[derive(Clone)]
pub(crate) struct Answer {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Answer {
    pub(crate) fn json(value: &serde_json::Value) -> Self {
        Self {
            status: 200,
            headers: vec![("Content-Type".to_owned(), "application/json".to_owned())],
            body: serde_json::to_vec(value).expect("json"),
        }
    }

    pub(crate) fn bytes(body: &[u8]) -> Self {
        Self {
            status: 200,
            headers: vec![(
                "Content-Type".to_owned(),
                "application/octet-stream".to_owned(),
            )],
            body: body.to_vec(),
        }
    }

    pub(crate) fn status(status: u16) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: b"{}".to_vec(),
        }
    }

    pub(crate) fn with_header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_owned(), value.to_owned()));
        self
    }
}

/// A running fixture. Dropping it stops the thread.
pub(crate) struct TestHost {
    address: SocketAddr,
    stop: Arc<AtomicBool>,
    heads: Arc<Mutex<Vec<String>>>,
    task: Option<JoinHandle<()>>,
}

impl TestHost {
    /// Start a fixture that answers each request target (path and query, as
    /// sent) with `answer`.
    pub(crate) fn start(answer: impl Fn(&str) -> Answer + Send + 'static) -> Self {
        let listener = bind_fixture_listener();
        listener.set_nonblocking(true).expect("non-blocking accept");
        let address = listener.local_addr().expect("address");
        let stop = Arc::new(AtomicBool::new(false));
        let heads = Arc::new(Mutex::new(Vec::new()));
        let task = {
            let (stop, heads) = (Arc::clone(&stop), Arc::clone(&heads));
            thread::spawn(move || serve(&listener, &stop, &heads, &answer))
        };
        Self {
            address,
            stop,
            heads,
            task: Some(task),
        }
    }

    /// A client of `kind` for this fixture.
    pub(crate) fn client(&self, kind: ReviewHostKind) -> ReviewHostClient {
        let base = Url::parse(&format!("http://{}", self.address)).expect("base");
        ReviewHostClient::loopback(
            kind,
            base,
            AddressScope::Any,
            Duration::from_secs(20),
            &Secret::new(TOKEN.as_bytes().to_vec()).expect("secret"),
        )
        .expect("client")
    }

    /// The request targets seen, in order.
    pub(crate) fn targets(&self) -> Vec<String> {
        self.heads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(|head| {
                head.lines()
                    .next()
                    .and_then(|line| line.split(' ').nth(1))
                    .unwrap_or_default()
                    .to_owned()
            })
            .collect()
    }

    /// The raw request heads seen, in order.
    pub(crate) fn heads(&self) -> Vec<String> {
        self.heads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl Drop for TestHost {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(task) = self.task.take() {
            let _ = task.join();
        }
    }
}

fn serve(
    listener: &TcpListener,
    stop: &AtomicBool,
    heads: &Mutex<Vec<String>>,
    answer: &dyn Fn(&str) -> Answer,
) {
    while !stop.load(Ordering::SeqCst) {
        let Ok((mut stream, _)) = listener.accept() else {
            thread::sleep(Duration::from_millis(2));
            continue;
        };
        stream.set_nonblocking(false).expect("blocking stream");
        let _ = stream.set_read_timeout(Some(Duration::from_secs(8)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(8)));
        let head = read_head(&mut stream);
        let target = head
            .lines()
            .next()
            .and_then(|line| line.split(' ').nth(1))
            .unwrap_or_default()
            .to_owned();
        heads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(head);
        let reply = answer(&target);
        let mut text = format!(
            "HTTP/1.1 {} X\r\nContent-Length: {}\r\nConnection: close\r\n",
            reply.status,
            reply.body.len()
        );
        for (name, value) in &reply.headers {
            text.push_str(&format!("{name}: {value}\r\n"));
        }
        text.push_str("\r\n");
        let written = stream
            .write_all(text.as_bytes())
            .and_then(|()| stream.write_all(&reply.body))
            .and_then(|()| stream.flush());
        if written.is_ok() {
            let _ = await_client_close(&mut stream);
        }
    }
}

fn read_head(stream: &mut TcpStream) -> String {
    let started = Instant::now();
    let mut bytes = Vec::new();
    let mut buffer = [0_u8; 1024];
    while bytes.len() < 16 * 1024
        && !bytes.windows(4).any(|window| window == b"\r\n\r\n")
        && started.elapsed() < Duration::from_secs(8)
    {
        match stream.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(read) => bytes.extend_from_slice(buffer.get(..read).unwrap_or_default()),
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}
