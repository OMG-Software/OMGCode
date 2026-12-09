//! Windows owner, DACL, and Authenticode checks.

use std::ffi::OsStr;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{GENERIC_ALL, GENERIC_WRITE, HANDLE};
use windows_sys::Win32::Security::Cryptography::{
    CERT_NAME_ATTR_TYPE, CertGetNameStringW, szOID_ORGANIZATION_NAME,
};
use windows_sys::Win32::Security::INHERIT_ONLY_ACE;
use windows_sys::Win32::Security::WinTrust::{
    WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_DATA_0, WINTRUST_FILE_INFO,
    WTD_CACHE_ONLY_URL_RETRIEVAL, WTD_CHOICE_FILE, WTD_REVOKE_NONE, WTD_STATEACTION_CLOSE,
    WTD_STATEACTION_VERIFY, WTD_UI_NONE, WTHelperGetProvSignerFromChain,
    WTHelperProvDataFromStateData, WinVerifyTrust,
};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_APPEND_DATA, FILE_ATTRIBUTE_REPARSE_POINT, FILE_DELETE_CHILD,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_WRITE_ATTRIBUTES, FILE_WRITE_DATA,
    FILE_WRITE_EA, READ_CONTROL, SYNCHRONIZE, WRITE_DAC, WRITE_OWNER,
};

use super::ChangeScope;
use crate::container::windows::sid_string;
use crate::private_store::windows::{Ace, ObjectSecurity, invalid_data};

/// Rights that change an object or what it holds.
const CONTENTS_MASK: u32 = FILE_WRITE_DATA
    | FILE_APPEND_DATA
    | FILE_WRITE_EA
    | FILE_WRITE_ATTRIBUTES
    | FILE_DELETE_CHILD
    | DELETE
    | WRITE_DAC
    | WRITE_OWNER
    | GENERIC_WRITE
    | GENERIC_ALL;
/// Rights that replace an object or an entry in it, without adding one.
const ENTRY_MASK: u32 = FILE_DELETE_CHILD | DELETE | WRITE_DAC | WRITE_OWNER | GENERIC_ALL;
/// Enough to read an object's owner, DACL, and attributes.
const CHECK_ACCESS: u32 = READ_CONTROL | FILE_READ_ATTRIBUTES | SYNCHRONIZE;
/// Bound on decoded entries in one DACL.
const MAX_ACES: u32 = 1024;
/// Longest organization name read from a certificate, in UTF-16 units.
const MAX_NAME_UNITS: u32 = 512;

/// `SYSTEM`, `Administrators`, and `TrustedInstaller`: the principals that
/// may own and change a protected object.
const ADMINISTRATORS: [&str; 3] = [
    "S-1-5-18",
    "S-1-5-32-544",
    "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464",
];
/// `CREATOR OWNER` and `OWNER RIGHTS`. On a protected object the owner is one
/// of [`ADMINISTRATORS`], so an entry for either grants nothing more.
const OWNER_PLACEHOLDERS: [&str; 2] = ["S-1-3-0", "S-1-3-4"];

pub(super) fn administrator_protected(path: &Path, scope: ChangeScope) -> io::Result<bool> {
    let object = open_object(path)?;
    let security = ObjectSecurity::read(&object)?;
    if !ADMINISTRATORS.contains(&sid_string(&security.owner()?)?.as_str()) {
        return Ok(false);
    }
    let forbidden = match scope {
        ChangeScope::Contents => CONTENTS_MASK,
        ChangeScope::Entry => ENTRY_MASK,
    };
    for ace in security.aces_within(MAX_ACES)? {
        match ace {
            // Deny entries only take rights away.
            Ace::Denied { .. } => {}
            Ace::Allowed { flags, .. } | Ace::Other { flags } if flags & INHERIT_ONLY_ACE != 0 => {}
            Ace::Allowed { mask, sid, .. } => {
                let trustee = sid_string(&sid)?;
                let trusted = ADMINISTRATORS.contains(&trustee.as_str())
                    || OWNER_PLACEHOLDERS.contains(&trustee.as_str());
                if !trusted && mask & forbidden != 0 {
                    return Ok(false);
                }
            }
            // A conditional, object, or callback entry is not decoded, so
            // its trustee and rights are unknown.
            Ace::Other { .. } => return Ok(false),
        }
    }
    Ok(true)
}

/// Open any object for a security read, refusing a reparse point.
fn open_object(path: &Path) -> io::Result<File> {
    crate::reject_windows_device_path(path)?;
    if !path.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a trusted program path must be absolute",
        ));
    }
    let object = OpenOptions::new()
        .access_mode(CHECK_ACCESS)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    if object.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a trusted program path must not pass through a reparse point",
        ));
    }
    Ok(object)
}

fn wide_nul(path: &Path) -> Vec<u16> {
    OsStr::new(path)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

/// Verify state that must be closed with `WTD_STATEACTION_CLOSE` exactly once.
/// Its file information is declared before it, so it is dropped after it.
struct VerifyState {
    data: WINTRUST_DATA,
}

impl Drop for VerifyState {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        self.data.dwStateAction = WTD_STATEACTION_CLOSE;
        let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
        // SAFETY: `data` is the structure a verify call filled, and its file
        // information outlives this call. Closing releases the state; its
        // result carries nothing to act on.
        let _ = unsafe {
            WinVerifyTrust(
                null_mut(),
                &raw mut action,
                std::ptr::from_mut(&mut self.data).cast(),
            )
        };
    }
}

#[allow(unsafe_code)]
pub(super) fn authenticode_organization(path: &Path) -> io::Result<Option<String>> {
    crate::reject_windows_device_path(path)?;
    // Others may read the file but not change or delete it while it is checked.
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a signed program must be a regular file",
        ));
    }
    let wide = wide_nul(path);
    let mut file_info = WINTRUST_FILE_INFO {
        cbStruct: u32::try_from(size_of::<WINTRUST_FILE_INFO>())
            .map_err(|_| invalid_data("WinTrust structure too large"))?,
        pcwszFilePath: wide.as_ptr(),
        hFile: file.as_raw_handle() as HANDLE,
        pgKnownSubject: null_mut(),
    };
    let data = WINTRUST_DATA {
        cbStruct: u32::try_from(size_of::<WINTRUST_DATA>())
            .map_err(|_| invalid_data("WinTrust structure too large"))?,
        pPolicyCallbackData: null_mut(),
        pSIPClientData: null_mut(),
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 {
            pFile: &raw mut file_info,
        },
        dwStateAction: WTD_STATEACTION_VERIFY,
        hWVTStateData: null_mut(),
        pwszURLReference: null_mut(),
        dwProvFlags: WTD_CACHE_ONLY_URL_RETRIEVAL,
        dwUIContext: 0,
        pSignatureSettings: null_mut(),
    };
    let mut state = VerifyState { data };
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    // SAFETY: `state.data` is a fully initialized structure whose file
    // information, path, and handle outlive the call and the close in `Drop`.
    // No window is passed and no UI is requested.
    let status = unsafe {
        WinVerifyTrust(
            null_mut(),
            &raw mut action,
            std::ptr::from_mut(&mut state.data).cast(),
        )
    };
    if status != 0 {
        return Ok(None);
    }
    // SAFETY: a successful verify left state data that stays valid until
    // the close in `Drop`; the helpers return pointers into it or null.
    let certificate = unsafe {
        let provider = WTHelperProvDataFromStateData(state.data.hWVTStateData);
        if provider.is_null() {
            return Err(invalid_data("the signature has no provider data"));
        }
        let signer = WTHelperGetProvSignerFromChain(provider, 0, 0, 0);
        if signer.is_null() || (*signer).csCertChain == 0 || (*signer).pasCertChain.is_null() {
            return Err(invalid_data("the signature has no signer certificate"));
        }
        (*(*signer).pasCertChain).pCert
    };
    if certificate.is_null() {
        return Err(invalid_data("the signer certificate is missing"));
    }
    let mut units = vec![0u16; MAX_NAME_UNITS as usize];
    // SAFETY: `certificate` is valid while the state is open, the OID is a
    // static NUL-terminated string, and `units` holds `MAX_NAME_UNITS` units.
    let written = unsafe {
        CertGetNameStringW(
            certificate,
            CERT_NAME_ATTR_TYPE,
            0,
            szOID_ORGANIZATION_NAME.cast(),
            units.as_mut_ptr(),
            MAX_NAME_UNITS,
        )
    };
    drop(state);
    drop(file);
    // The count includes the terminator, so 1 is an empty name.
    let length = usize::try_from(written)
        .map_err(|_| invalid_data("certificate name too long"))?
        .saturating_sub(1);
    if length == 0 {
        return Ok(None);
    }
    let name = units
        .get(..length)
        .ok_or_else(|| invalid_data("certificate name too long"))?;
    String::from_utf16(name)
        .map(Some)
        .map_err(|_| invalid_data("certificate name is not UTF-16"))
}

#[cfg(test)]
mod tests;
