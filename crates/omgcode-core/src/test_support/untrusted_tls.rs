//! A loopback TLS server whose self-signed certificate no trust store holds,
//! and the check that a core HTTP client refuses it (CASA 4.1.2) and offers
//! no TLS version below 1.2 (CASA 4.1.1), ADR-0173.
//!
//! The certificate and its RSA key are made with `rcgen` the first time a
//! test needs them, once per test process, and are never written to disk.
//! No private key is committed, and no two runs share a key.

use std::fmt::Debug;
use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use super::bind_fixture_listener;

/// The fixture's self-signed certificate and its PKCS#8 key, both PEM.
struct FixtureIdentity {
    cert_pem: String,
    key_pem: String,
}

/// The fixture's certificate, for a test that trusts it on purpose.
pub(crate) fn untrusted_cert_pem() -> &'static [u8] {
    fixture_identity().cert_pem.as_bytes()
}

/// Make the fixture's identity once per test process: an RSA 2048 key, which
/// the Windows `native-tls` import requires, and a SHA-256 certificate for
/// `IP:127.0.0.1` and `DNS:localhost` that cannot sign others and is for
/// server authentication only.
fn fixture_identity() -> &'static FixtureIdentity {
    static IDENTITY: OnceLock<FixtureIdentity> = OnceLock::new();
    IDENTITY.get_or_init(|| {
        let key =
            rcgen::KeyPair::generate_rsa_for(&rcgen::PKCS_RSA_SHA256, rcgen::RsaKeySize::_2048)
                .expect("fixture key");
        let mut params =
            rcgen::CertificateParams::new(vec!["127.0.0.1".to_owned(), "localhost".to_owned()])
                .expect("fixture names");
        params
            .distinguished_name
            .push(rcgen::DnType::CommonName, "OMGCode untrusted test fixture");
        params.is_ca = rcgen::IsCa::ExplicitNoCa;
        params.key_usages = vec![
            rcgen::KeyUsagePurpose::DigitalSignature,
            rcgen::KeyUsagePurpose::KeyEncipherment,
        ];
        params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
        params.not_before = rcgen::date_time_ymd(2026, 1, 1);
        params.not_after = rcgen::date_time_ymd(2126, 1, 1);
        let cert = params.self_signed(&key).expect("fixture certificate");
        FixtureIdentity {
            cert_pem: cert.pem(),
            key_pem: key.serialize_pem(),
        }
    })
}

/// How long the fixture waits for a connection, a read, or a write, and how
/// long the client may take to finish.
const FIXTURE_WAIT: Duration = Duration::from_secs(15);
/// The most bytes recorded from one client. A ClientHello is one record of
/// at most 16 KiB plus its header.
const MAX_RECORDED: usize = 64 * 1024;
/// The most bytes of a request head the fixture reads after a handshake.
const MAX_HEAD: usize = 16 * 1024;
/// `supported_versions` (RFC 8446, section 4.2.1).
const SUPPORTED_VERSIONS: u16 = 0x002b;
/// TLS 1.2 on the wire.
const TLS_1_2: u16 = 0x0303;

/// What the fixture saw on its one connection.
pub(crate) struct HandshakeRecord {
    /// Every byte the client sent, up to [`MAX_RECORDED`]. It starts with the
    /// ClientHello.
    pub(crate) received: Vec<u8>,
    /// The server side of the handshake and, when it completed, of the reply.
    pub(crate) outcome: Result<(), String>,
}

/// The fixture's TLS acceptor, made once per test process and cloned for each
/// server. On Windows, `native_tls::Identity::from_pkcs8` imports the key into
/// a CryptoAPI key container that outlives the process (`native-tls-0`, the
/// first name native-tls numbers per process, which the next run reuses), so
/// one import per process leaves one container on the account, not one per
/// server.
fn fixture_acceptor() -> native_tls::TlsAcceptor {
    // A `Mutex` makes the static `Sync` from an acceptor that is only `Send`
    // on every backend; the lock is held only to clone it.
    static ACCEPTOR: OnceLock<Mutex<native_tls::TlsAcceptor>> = OnceLock::new();
    let shared = ACCEPTOR.get_or_init(|| {
        let fixture = fixture_identity();
        let identity = native_tls::Identity::from_pkcs8(
            fixture.cert_pem.as_bytes(),
            fixture.key_pem.as_bytes(),
        )
        .expect("fixture identity");
        Mutex::new(native_tls::TlsAcceptor::new(identity).expect("fixture acceptor"))
    });
    shared
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

/// A TLS server on `127.0.0.1` that serves one connection and then stops.
pub(crate) struct UntrustedTlsServer {
    url: String,
    handle: JoinHandle<HandshakeRecord>,
}

impl UntrustedTlsServer {
    /// Bind a port and serve one connection on a thread. A client that
    /// completes the handshake gets `200 OK` with the body `ok`.
    pub(crate) fn start() -> Self {
        let listener = bind_fixture_listener();
        let port = listener.local_addr().expect("fixture address").port();
        let acceptor = fixture_acceptor();
        let handle = thread::spawn(move || serve_one(&listener, &acceptor));
        Self {
            url: format!("https://127.0.0.1:{port}/"),
            handle,
        }
    }

    /// The fixture's address. An IP literal, so a client's own name resolver
    /// is not asked and its address rule cannot refuse it first.
    pub(crate) fn url(&self) -> &str {
        &self.url
    }

    /// Wait for the connection to end and return what was seen.
    pub(crate) fn finish(self) -> HandshakeRecord {
        self.handle.join().expect("fixture thread")
    }
}

/// Send one GET from the client that `build` makes, inside the runtime that
/// drives it, to an [`UntrustedTlsServer`]. Assert that the client failed to
/// connect, that the server saw the handshake fail, and that the ClientHello
/// offered TLS 1.2 or later only.
///
/// `build` is each module's own client constructor, so the check covers the
/// client that module really uses.
pub(crate) fn assert_refuses_untrusted_certificate<E: Debug>(
    build: impl FnOnce() -> Result<reqwest::Client, E>,
) {
    let server = UntrustedTlsServer::start();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .enable_time()
        .build()
        .expect("test runtime");
    let sent = runtime.block_on(async {
        let client = build().expect("the module builds its client");
        tokio::time::timeout(FIXTURE_WAIT, client.get(server.url()).send()).await
    });
    let record = server.finish();
    let error = match sent {
        Err(_) => panic!("the client did not finish within {FIXTURE_WAIT:?}"),
        Ok(Ok(response)) => panic!(
            "the client accepted an untrusted certificate: {}",
            response.status()
        ),
        Ok(Err(error)) => error,
    };
    assert!(error.is_connect(), "not a connection failure: {error:?}");
    assert!(
        record.outcome.is_err(),
        "the server completed the handshake with a client that should refuse it"
    );
    assert_offers_tls_1_2_or_later(&record.received);
}

/// Assert that `received` starts with a ClientHello whose
/// `supported_versions` lists TLS 1.2 or later only.
pub(crate) fn assert_offers_tls_1_2_or_later(received: &[u8]) {
    let versions = offered_versions(received).expect("a ClientHello with supported_versions");
    assert!(!versions.is_empty(), "the ClientHello offered no version");
    assert!(
        versions.iter().all(|version| *version >= TLS_1_2),
        "the ClientHello offered a version below TLS 1.2: {versions:04x?}"
    );
}

/// The TLS versions the ClientHello at the start of `bytes` lists in its
/// `supported_versions` extension, without GREASE values (RFC 8701). `None`
/// when the bytes do not start with one whole ClientHello record that has
/// the extension.
///
/// A client without the extension offers at most TLS 1.2 and says nothing
/// of its lowest version, so it cannot pass the check.
pub(crate) fn offered_versions(bytes: &[u8]) -> Option<Vec<u16>> {
    let mut record = Reader(bytes);
    // A handshake record; the record version is not a version offer.
    if record.u8()? != 0x16 {
        return None;
    }
    record.skip(2)?;
    let length = usize::from(record.u16()?);
    let mut handshake = Reader(record.take(length)?);
    // A ClientHello.
    if handshake.u8()? != 0x01 {
        return None;
    }
    let length = handshake.u24()?;
    let mut hello = Reader(handshake.take(length)?);
    // Legacy version and random.
    hello.skip(2 + 32)?;
    let session = usize::from(hello.u8()?);
    hello.skip(session)?;
    let suites = usize::from(hello.u16()?);
    hello.skip(suites)?;
    let compression = usize::from(hello.u8()?);
    hello.skip(compression)?;
    let length = usize::from(hello.u16()?);
    let mut extensions = Reader(hello.take(length)?);
    while !extensions.0.is_empty() {
        let kind = extensions.u16()?;
        let length = usize::from(extensions.u16()?);
        let mut data = Reader(extensions.take(length)?);
        if kind != SUPPORTED_VERSIONS {
            continue;
        }
        let length = usize::from(data.u8()?);
        let mut list = Reader(data.take(length)?);
        let mut versions = Vec::new();
        while !list.0.is_empty() {
            let version = list.u16()?;
            let [high, low] = version.to_be_bytes();
            let grease = high == low && high & 0x0f == 0x0a;
            if !grease {
                versions.push(version);
            }
        }
        return Some(versions);
    }
    None
}

/// A cursor over TLS wire bytes. Every read is bounds-checked.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(count)?;
        self.0 = rest;
        Some(head)
    }

    fn skip(&mut self, count: usize) -> Option<()> {
        self.take(count).map(|_| ())
    }

    fn u8(&mut self) -> Option<u8> {
        self.take(1)?.first().copied()
    }

    fn u16(&mut self) -> Option<u16> {
        let bytes = self.take(2)?;
        Some(u16::from_be_bytes([*bytes.first()?, *bytes.get(1)?]))
    }

    fn u24(&mut self) -> Option<usize> {
        let bytes = self.take(3)?;
        let value = u32::from_be_bytes([0, *bytes.first()?, *bytes.get(1)?, *bytes.get(2)?]);
        usize::try_from(value).ok()
    }
}

/// Accept one connection, record what the client sends, and run the server
/// handshake. A client that completes it gets a short reply.
fn serve_one(listener: &TcpListener, acceptor: &native_tls::TlsAcceptor) -> HandshakeRecord {
    let stream = match accept_within(listener, FIXTURE_WAIT) {
        Ok(stream) => stream,
        Err(error) => {
            return HandshakeRecord {
                received: Vec::new(),
                outcome: Err(format!("no connection: {error}")),
            };
        }
    };
    // Shared by this function and the recording stream, which the acceptor
    // takes and drops when a handshake fails; this function's copy outlives
    // it so the bytes can still be read. No cycle: the stream holds no
    // reference back.
    let received = Arc::new(Mutex::new(Vec::new()));
    let outcome = configure(&stream)
        .map_err(|error| error.to_string())
        .and_then(|()| {
            let recording = Recording {
                stream,
                received: Arc::clone(&received),
            };
            match acceptor.accept(recording) {
                Ok(mut tls) => reply(&mut tls).map_err(|error| format!("reply: {error}")),
                Err(native_tls::HandshakeError::Failure(error)) => Err(error.to_string()),
                Err(native_tls::HandshakeError::WouldBlock(_)) => {
                    Err("the handshake timed out".to_owned())
                }
            }
        });
    let received = std::mem::take(&mut *received.lock().unwrap_or_else(PoisonError::into_inner));
    HandshakeRecord { received, outcome }
}

/// Blocking reads and writes with the fixture's timeouts. On Windows an
/// accepted socket inherits the listener's non-blocking mode.
fn configure(stream: &TcpStream) -> io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(FIXTURE_WAIT))?;
    stream.set_write_timeout(Some(FIXTURE_WAIT))
}

/// Accept one connection before `wait` ends.
fn accept_within(listener: &TcpListener, wait: Duration) -> io::Result<TcpStream> {
    listener.set_nonblocking(true)?;
    let deadline = Instant::now() + wait;
    loop {
        match listener.accept() {
            Ok((stream, _)) => return Ok(stream),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                if Instant::now() >= deadline {
                    return Err(io::Error::new(io::ErrorKind::TimedOut, "no client came"));
                }
                thread::sleep(Duration::from_millis(10));
            }
            Err(error) => return Err(error),
        }
    }
}

/// Read the request head and answer `200 OK` with the body `ok`.
fn reply(tls: &mut native_tls::TlsStream<Recording>) -> io::Result<()> {
    let mut head = Vec::new();
    let mut chunk = [0_u8; 1024];
    while !head.windows(4).any(|window| window == b"\r\n\r\n") {
        let read = tls.read(&mut chunk)?;
        if read == 0 || head.len() + read > MAX_HEAD {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "no whole request head",
            ));
        }
        head.extend_from_slice(chunk.get(..read).unwrap_or_default());
    }
    tls.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")?;
    tls.flush()?;
    tls.shutdown()
}

/// A stream that keeps a copy of what it reads, up to [`MAX_RECORDED`].
struct Recording {
    stream: TcpStream,
    received: Arc<Mutex<Vec<u8>>>,
}

impl Read for Recording {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let read = self.stream.read(buffer)?;
        let mut received = self.received.lock().unwrap_or_else(PoisonError::into_inner);
        let room = MAX_RECORDED.saturating_sub(received.len());
        received.extend_from_slice(buffer.get(..read.min(room)).unwrap_or_default());
        Ok(read)
    }
}

impl Write for Recording {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.stream.write(buffer)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}
