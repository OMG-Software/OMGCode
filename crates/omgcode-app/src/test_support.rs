//! Helpers shared by tests that need a private data root.

use std::path::Path;

use omgcode_core::control::{CredentialId, ReviewHostCredentialError};
use serde_json::Value;

/// Create `data` as a private data root. Windows temporary directories inherit
/// grants the private store refuses, so give the root an owner-only ACL, as an
/// installed profile has.
pub(crate) fn private_data_root(data: &Path) {
    std::fs::create_dir(data).expect("data root");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(data, std::fs::Permissions::from_mode(0o700))
            .expect("private mode");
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
pub(crate) fn journal_credential_ids(data: &Path) -> Vec<CredentialId> {
    let mut found = Vec::new();
    let Ok(text) = std::fs::read_to_string(data.join(JOURNAL_FILE)) else {
        return found;
    };
    for line in text.lines() {
        if let Ok(value) = serde_json::from_str::<Value>(line) {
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
pub(crate) fn error_credential_ids(error: &ReviewHostCredentialError) -> Vec<CredentialId> {
    use ReviewHostCredentialError as Failed;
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

/// The items a desktop error reports in its message, for a fixture that only
/// sees the error that crossed the command boundary.
///
/// Only the codes that name an item that may remain are read, so a host
/// identifier in another message is never taken for one. Each item is named
/// once, in the order the message gives it.
pub(crate) fn reported_credential_ids(code: &str, message: &str) -> Vec<CredentialId> {
    if !matches!(
        code,
        "credential_orphaned" | "credential_binding_uncertain" | "credential_removal_uncertain"
    ) {
        return Vec::new();
    }
    let mut found = Vec::new();
    for id in message
        .split(|character: char| !character.is_ascii_hexdigit())
        .filter(|word| word.len() == 32)
        .filter_map(|word| CredentialId::parse(word).ok())
    {
        if !found.contains(&id) {
            found.push(id);
        }
    }
    found
}

/// Collect the identifiers a record names under `credential_id` and in the
/// `credential_ids` arrays that a profile removal records.
fn collect_credential_ids(value: &Value, found: &mut Vec<CredentialId>) {
    match value {
        Value::Object(map) => {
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
        Value::Array(items) => {
            for item in items {
                collect_credential_ids(item, found);
            }
        }
        _ => {}
    }
}

fn note_credential_id(value: &Value, found: &mut Vec<CredentialId>) {
    let Some(id) = value
        .as_str()
        .and_then(|text| CredentialId::parse(text).ok())
    else {
        return;
    };
    if !found.contains(&id) {
        found.push(id);
    }
}

#[cfg(test)]
mod tests;
