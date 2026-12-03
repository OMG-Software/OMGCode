//! Helpers shared by tests that need the real native credential store or a
//! loopback mock HTTP server.

use std::fs;
use std::io::Read;
use std::net::TcpListener;
use std::path::Path;
use std::sync::{Mutex, PoisonError};

/// Bind a loopback listener and keep one handle to it until the test binary
/// exits, so no later fixture is handed its port.
///
/// On Windows a new listener can receive a port an earlier fixture used while
/// the client receives its earlier local port too; a TIME_WAIT on either
/// side then refuses the connect or delays it until the connect timeout
/// (ADR-0078). The held handle never accepts, so a connection that arrives
/// after the fixture finished waits in the backlog.
pub(crate) fn bind_fixture_listener() -> TcpListener {
    static HELD: Mutex<Vec<TcpListener>> = Mutex::new(Vec::new());
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind fixture");
    let held = listener.try_clone().expect("hold the fixture port");
    HELD.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(held);
    listener
}

/// Wait, within the stream's read timeout, until a client that received a
/// complete `Connection: close` reply closes its side, and only then let the
/// caller drop the stream.
///
/// The client then holds the connection's TIME_WAIT. On Windows the next
/// client can receive the same local port, and a TIME_WAIT that the server
/// holds after a large request delays that connect until it times out
/// (ADR-0078). Call this only after a reply framed by `Content-Length`, never
/// after a reply that the close delimits, and only on a stream with a read
/// timeout. A read error or timeout ends the wait; the caller still closes.
///
/// Returns whether the client's close, orderly or abortive, was observed. A
/// test that depends on
/// the client-side TIME_WAIT must assert it, because a timeout means the
/// fixture, not the client, closes first.
pub(crate) fn await_client_close(stream: &mut impl Read) -> bool {
    let mut sink = [0_u8; 512];
    loop {
        match stream.read(&mut sink) {
            Ok(0) => return true,
            Ok(_) => {}
            // An abortive close, as a cancelled client makes, leaves no
            // TIME_WAIT on either side.
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted
                ) =>
            {
                return true;
            }
            Err(_) => return false,
        }
    }
}

/// Create `data` as a private data root. Windows temporary directories
/// inherit grants the private store refuses, so give the root an owner-only
/// ACL, as an installed profile has.
pub(crate) fn private_data_root(data: &Path) {
    fs::create_dir(data).expect("data root");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(data, fs::Permissions::from_mode(0o700)).expect("private mode");
    }
    #[cfg(windows)]
    {
        use std::process::Command;
        let output = Command::new("whoami")
            .args(["/user", "/fo", "csv", "/nh"])
            .output()
            .expect("whoami");
        assert!(output.status.success(), "whoami failed");
        let text = String::from_utf8(output.stdout).expect("UTF-8");
        let sid = text
            .trim()
            .rsplit(',')
            .next()
            .expect("SID column")
            .trim_matches('"')
            .to_owned();
        let status = Command::new("icacls")
            .arg(data)
            .args(["/inheritance:r", "/grant:r", &format!("*{sid}:(OI)(CI)F")])
            .output()
            .expect("icacls");
        assert!(status.status.success(), "icacls failed");
    }
}

/// Every credential identifier the settings journal of `data` ever named, in
/// order and without repeats: the current bindings and the ones a rotation or a
/// removal ended.
///
/// A fixture that stored real native items deletes these when it ends, also
/// after a failed assertion, and only these: another test or a real profile may
/// hold items in the same native store. An item whose deletion failed is no
/// longer bound, so the current bindings alone would not name it. Nothing is
/// returned when the journal cannot be opened, so a caller that still holds the
/// store gets an empty list and a drop never panics.
pub(crate) fn journal_credential_ids(data: &Path) -> Vec<crate::control::CredentialId> {
    let mut found = Vec::new();
    let Ok(Some(store)) = crate::control::ControlStore::open_existing(data) else {
        return found;
    };
    let Ok(entries) = store.audit(100) else {
        return found;
    };
    for entry in entries {
        if let Ok(value) = serde_json::to_value(&entry) {
            collect_credential_ids(&value, &mut found);
        }
    }
    found
}

fn collect_credential_ids(
    value: &serde_json::Value,
    found: &mut Vec<crate::control::CredentialId>,
) {
    match value {
        serde_json::Value::Object(map) => {
            for (key, inner) in map {
                let id = (key == "credential_id")
                    .then(|| inner.as_str())
                    .flatten()
                    .and_then(|text| crate::control::CredentialId::parse(text).ok());
                match id {
                    Some(id) if !found.contains(&id) => found.push(id),
                    Some(_) => {}
                    None => collect_credential_ids(inner, found),
                }
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                collect_credential_ids(item, found);
            }
        }
        _ => {}
    }
}
