//! Helpers shared by tests that need the real native credential store, a
//! loopback mock HTTP server, or a script to run.

use std::fs;
use std::io::Read;
use std::net::TcpListener;
use std::path::Path;
use std::sync::{Mutex, PoisonError};

mod untrusted_tls;

pub(crate) use untrusted_tls::{
    UntrustedTlsServer, assert_offers_tls_1_2_or_later, assert_refuses_untrusted_certificate,
    offered_versions, untrusted_cert_pem,
};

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

/// Write `contents` to a new executable script at `path`, mode 0755, without
/// this test process ever holding the file open.
///
/// A spawn from any thread clones the whole descriptor table, and the clone
/// keeps every description until its `exec` closes the copy; `O_CLOEXEC`
/// does not shorten that. A script written with `std::fs::write` can
/// therefore still be open for writing in a child that another test cloned
/// meanwhile, and Linux refuses to run a file open for writing with
/// `ETXTBSY` ("Text file busy"). Here a single-threaded `sh` writes the file,
/// so no clone of it can hold the file, and it has exited, closing everything,
/// before this returns. Retrying the run instead would hide the race.
#[cfg(unix)]
pub(crate) fn write_script(path: &Path, contents: &str) {
    let status = std::process::Command::new("/bin/sh")
        .args([
            "-c",
            r#"printf '%s' "$1" > "$2" && chmod 755 "$2""#,
            "write_script",
        ])
        .arg(contents)
        .arg(path)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .stdin(std::process::Stdio::null())
        .status()
        .expect("start sh to write the script");
    assert!(status.success(), "sh wrote the script: {status}");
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
/// longer bound, so the current bindings alone would not name it.
///
/// The scan reads every line of the journal file itself. `ControlStore::audit`
/// returns only the newest 100 entries, so a fixture that recorded more events
/// than that before a failed assertion would lose its oldest identifiers.
/// Nothing is returned when the file cannot be read, so a drop never panics.
pub(crate) fn journal_credential_ids(data: &Path) -> Vec<crate::control::CredentialId> {
    let mut found = Vec::new();
    let Ok(text) = std::fs::read_to_string(data.join(JOURNAL_FILE)) else {
        return found;
    };
    for line in text.lines() {
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(line) {
            collect_credential_ids(&value, &mut found);
        }
    }
    found
}

/// The settings journal's file name in a data root.
const JOURNAL_FILE: &str = "control-v1.jsonl";

/// The items a failed store-and-bind call names: the ones it may have left in
/// the native store, which the journal may never record.
///
/// A fixture tracks these before it panics on the error, so its cleanup does
/// not depend on a binding having been recorded.
pub(crate) fn error_credential_ids(
    error: &crate::control::ReviewHostCredentialError,
) -> Vec<crate::control::CredentialId> {
    use crate::control::ReviewHostCredentialError as Failed;
    match error {
        Failed::Control(_) | Failed::Credential(_) => Vec::new(),
        Failed::Unrecorded { credential_id, .. }
        | Failed::Unstored { credential_id, .. }
        | Failed::RemovalUncertain { credential_id, .. } => vec![credential_id.clone()],
        Failed::BindingUncertain {
            credential_id,
            replaced,
            ..
        } => std::iter::once(credential_id)
            .chain(replaced.as_ref())
            .cloned()
            .collect(),
    }
}

/// Collect the identifiers a record names under `credential_id` and in the
/// `credential_ids` arrays that a profile removal records.
fn collect_credential_ids(
    value: &serde_json::Value,
    found: &mut Vec<crate::control::CredentialId>,
) {
    match value {
        serde_json::Value::Object(map) => {
            for (key, inner) in map {
                match key.as_str() {
                    "credential_id" => note_credential_id(inner, found),
                    "credential_ids" => {
                        for item in inner.as_array().into_iter().flatten() {
                            note_credential_id(item, found);
                        }
                    }
                    _ => collect_credential_ids(inner, found),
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

fn note_credential_id(value: &serde_json::Value, found: &mut Vec<crate::control::CredentialId>) {
    let Some(id) = value
        .as_str()
        .and_then(|text| crate::control::CredentialId::parse(text).ok())
    else {
        return;
    };
    if !found.contains(&id) {
        found.push(id);
    }
}

/// Whether a revocation can find a folder by its identity on the volume that
/// holds `folder`: on NTFS, and not on ReFS, where CI also runs the core
/// tests (ADR-0181).
#[cfg(windows)]
pub(crate) fn folders_found_by_identity(folder: &std::path::Path) -> bool {
    use omgcode_platform::container::{RecordedDirectory, locate_by_identity};

    let record = crate::workspace::DirectoryRecord::capture(folder).expect("capture the folder");
    let path = record.live_path().expect("path");
    match locate_by_identity(&path, record.live_identity().expect("identity")) {
        Ok(found) => {
            assert_eq!(found, RecordedDirectory::Found);
            true
        }
        Err(error) => {
            assert_eq!(error.kind(), std::io::ErrorKind::Unsupported, "{error}");
            false
        }
    }
}

#[cfg(test)]
mod tests;
