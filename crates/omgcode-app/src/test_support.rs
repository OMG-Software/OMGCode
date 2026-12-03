//! Helpers shared by tests that need a private data root.

use std::path::Path;

use omgcode_core::control::{ControlStore, CredentialId};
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
/// longer bound, so the current bindings alone would not name it. Nothing is
/// returned when the journal cannot be opened, so a drop never panics.
pub(crate) fn journal_credential_ids(data: &Path) -> Vec<CredentialId> {
    let mut found = Vec::new();
    let Ok(Some(store)) = ControlStore::open_existing(data) else {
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

fn collect_credential_ids(value: &Value, found: &mut Vec<CredentialId>) {
    match value {
        Value::Object(map) => {
            for (key, inner) in map {
                let id = (key == "credential_id")
                    .then(|| inner.as_str())
                    .flatten()
                    .and_then(|text| CredentialId::parse(text).ok());
                match id {
                    Some(id) if !found.contains(&id) => found.push(id),
                    Some(_) => {}
                    None => collect_credential_ids(inner, found),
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
