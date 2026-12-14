//! Handlers from the Windows shell's file associations (ADR-0155).
//!
//! `SHAssocEnumHandlers` with `ASSOC_FILTER_RECOMMENDED` lists the handlers
//! the shell recommends for an extension, the list its own **Open with** menu
//! shows. A launch finds the chosen handler again by its name and calls
//! `IAssocHandler::Invoke` with a data object for the one file, which is how
//! the shell itself opens a file with a handler: no command line is built or
//! parsed here.
//!
//! Each shell call runs on a new thread that initializes a single-threaded
//! COM apartment with OLE1 DDE disabled and uninitializes it after every COM
//! object it created is released, so the caller's apartment is never changed.
//! The caller waits at most [`SHELL_WAIT`]; a call still running then is left
//! to finish on its thread and reported as timed out, never as done, and
//! while it runs a new one is refused as busy, so a hung handler holds one
//! thread, not one per retry. This mirrors the browser hand-off of ADR-0094.
//!
//! This module was written against the `windows` 0.62.2 signatures and has
//! not been run: no Windows host was available when it was written.

use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use windows::Win32::System::Com::{
    COINIT, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoTaskMemFree,
    CoUninitialize, IBindCtx, IDataObject,
};
use windows::Win32::UI::Shell::{
    ASSOC_FILTER_RECOMMENDED, BHID_DataObject, IAssocHandler, IShellItem, SHAssocEnumHandlers,
    SHCreateItemFromParsingName,
};
use windows::core::{PCWSTR, PWSTR};

use super::{Handler, MAX_HANDLERS, OpenWithError};

/// The longest wait for one shell call.
const SHELL_WAIT: Duration = Duration::from_secs(10);

/// Set while a shell thread runs, so a hung handler holds one thread.
static SHELL_RUNNING: AtomicBool = AtomicBool::new(false);

/// Nothing is kept: a launch finds the handler again by its name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Launch;

/// The one shell thread's claim on [`SHELL_RUNNING`], released on drop,
/// including when the thread unwinds or is never started.
struct ShellSlot;

impl ShellSlot {
    fn claim() -> Option<Self> {
        SHELL_RUNNING
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| Self)
    }
}

impl Drop for ShellSlot {
    fn drop(&mut self) {
        SHELL_RUNNING.store(false, Ordering::Release);
    }
}

/// The handlers for `file`; see [`super::handlers`]. A name with no
/// extension has none; a busy, failed, or late shell call is an error, never
/// an empty list.
pub(super) fn handlers(file: &Path) -> Result<Vec<Handler>, OpenWithError> {
    let Some(extension) = extension_of(file) else {
        return Ok(Vec::new());
    };
    on_shell_thread(move || enumerate(&extension))
}

/// Invoke the handler named `id` on `file`; see [`super::launch`].
pub(super) fn launch(id: &str, file: &Path) -> Result<(), OpenWithError> {
    let extension = extension_of(file).ok_or(OpenWithError::UnknownHandler)?;
    let path = wide(&shell_path(file));
    let id = id.to_owned();
    on_shell_thread(move || invoke(&extension, &id, &path))
}

/// Run `call` on a new thread in its own single-threaded apartment and wait
/// at most [`SHELL_WAIT`]. A call still running after that is
/// [`OpenWithError::TimedOut`]: it holds only its own copies of its inputs
/// and may yet succeed, so its outcome is unknown, not a failure or a success.
fn on_shell_thread<T: Send + 'static>(
    call: impl FnOnce() -> Result<T, OpenWithError> + Send + 'static,
) -> Result<T, OpenWithError> {
    let slot = ShellSlot::claim().ok_or(OpenWithError::Busy)?;
    let (sender, receiver) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("omgcode-open-with".to_owned())
        .spawn(move || {
            let _slot = slot;
            let result = in_apartment(call);
            // After a timed-out wait nobody receives; the caller already
            // reported the outcome as unknown, so a failed send is ignored.
            let _sent = sender.send(result);
        })
        .map_err(|_| OpenWithError::LaunchFailed)?;
    match receiver.recv_timeout(SHELL_WAIT) {
        Ok(result) => result,
        Err(mpsc::RecvTimeoutError::Timeout) => Err(OpenWithError::TimedOut),
        Err(mpsc::RecvTimeoutError::Disconnected) => Err(OpenWithError::LaunchFailed),
    }
}

/// Initialize COM on this thread, run `call`, and uninitialize. Every COM
/// object `call` creates is dropped inside it, before the uninitialize.
#[allow(unsafe_code)]
fn in_apartment<T>(call: impl FnOnce() -> Result<T, OpenWithError>) -> Result<T, OpenWithError> {
    let mode = COINIT(COINIT_APARTMENTTHREADED.0 | COINIT_DISABLE_OLE1DDE.0);
    // SAFETY: this thread was created for this call and has joined no
    // apartment; a reserved pointer of `None` is what the API requires.
    let initialized = unsafe { CoInitializeEx(None, mode) };
    if initialized.is_err() {
        return Err(OpenWithError::LaunchFailed);
    }
    let result = call();
    // SAFETY: balances the successful `CoInitializeEx` above on the same
    // thread, after `call` has released every COM object it created.
    unsafe { CoUninitialize() };
    result
}

/// The recommended handlers for `extension`, a NUL-terminated `.ext`.
fn enumerate(extension: &[u16]) -> Result<Vec<Handler>, OpenWithError> {
    let mut found = Vec::new();
    each_handler(extension, |name, ui_name, _handler| {
        found.push(Handler {
            id: name.to_owned(),
            name: ui_name.to_owned(),
            program: name.to_owned(),
            default: false,
            launch: Launch,
        });
        found.len() < MAX_HANDLERS
    })?;
    Ok(found)
}

/// Find the handler named `id` for `extension` and invoke it on `path`.
#[allow(unsafe_code)]
fn invoke(extension: &[u16], id: &str, path: &[u16]) -> Result<(), OpenWithError> {
    let mut chosen: Option<IAssocHandler> = None;
    let mut seen = 0usize;
    each_handler(extension, |name, _ui_name, handler| {
        seen += 1;
        if name == id {
            chosen = Some(handler.clone());
            return false;
        }
        seen < MAX_HANDLERS
    })?;
    let handler = chosen.ok_or(OpenWithError::UnknownHandler)?;
    // SAFETY: `path` is a NUL-terminated UTF-16 string that outlives the
    // call; no bind context is passed.
    let item: IShellItem =
        unsafe { SHCreateItemFromParsingName(PCWSTR(path.as_ptr()), None::<&IBindCtx>) }
            .map_err(|_| OpenWithError::LaunchFailed)?;
    // SAFETY: `BHID_DataObject` is a valid handler identifier that lives for
    // the program; no bind context is passed.
    let data: IDataObject = unsafe { item.BindToHandler(None::<&IBindCtx>, &BHID_DataObject) }
        .map_err(|_| OpenWithError::LaunchFailed)?;
    // SAFETY: `handler` and `data` are live COM objects of this apartment.
    unsafe { handler.Invoke(&data) }.map_err(|_| OpenWithError::LaunchFailed)
}

/// Call `visit` with each recommended handler's name, display name, and
/// object until it returns `false` or the list ends. Handlers whose names
/// cannot be read are skipped.
///
/// # Errors
///
/// [`OpenWithError::Unavailable`] when the shell's list cannot be created,
/// a step through it fails, or the walk ends, at the list's end or at its
/// own bound, without one handler it could read, after skipping one it could
/// not or before the list ended. A failed or incomplete walk is never taken
/// for a list with no handlers: see [`walk_outcome`].
#[allow(unsafe_code)]
fn each_handler(
    extension: &[u16],
    mut visit: impl FnMut(&str, &str, &IAssocHandler) -> bool,
) -> Result<(), OpenWithError> {
    // SAFETY: `extension` is a NUL-terminated UTF-16 string that outlives the
    // call.
    let list = unsafe { SHAssocEnumHandlers(PCWSTR(extension.as_ptr()), ASSOC_FILTER_RECOMMENDED) }
        .map_err(|_| OpenWithError::Unavailable)?;
    let mut visited = 0usize;
    let mut skipped = 0usize;
    // A bound on the walk itself, so a list that never ends cannot hold the
    // thread.
    for _ in 0..WALK_BOUND {
        let mut slot: [Option<IAssocHandler>; 1] = [None];
        let mut fetched = 0u32;
        // SAFETY: `slot` has room for the one element asked for, and
        // `fetched` is a valid out pointer for the call's duration.
        let next = unsafe { list.Next(&mut slot, Some(&raw mut fetched)) };
        if next.is_err() {
            return Err(OpenWithError::Unavailable);
        }
        // A success with nothing fetched is the end of the list.
        if fetched == 0 {
            return walk_outcome(visited, skipped, false);
        }
        let [Some(handler)] = slot else {
            return Err(OpenWithError::Unavailable);
        };
        // SAFETY: `handler` is a live COM object; each returned string is
        // owned by the caller and freed by `owned_string`.
        let name = owned_string(unsafe { handler.GetName() });
        // SAFETY: as above.
        let ui_name = owned_string(unsafe { handler.GetUIName() });
        let (Some(name), Some(ui_name)) = (name, ui_name) else {
            skipped += 1;
            continue;
        };
        if name.is_empty() || name.len() > super::MAX_HANDLER_ID_LEN {
            skipped += 1;
            continue;
        }
        visited += 1;
        if !visit(&name, &ui_name, &handler) {
            return Ok(());
        }
    }
    walk_outcome(visited, skipped, true)
}

/// The most handlers the shell's list is stepped through in one walk.
const WALK_BOUND: usize = MAX_HANDLERS * 4;

/// Whether a walk that ended without its visitor stopping it is a usable
/// answer. One with at least one readable handler is, and keeps the handlers
/// it found. One with none is a real empty list only when the shell's list
/// ended (`bounded` false) and nothing was skipped; a walk that skipped an
/// unreadable handler or stopped at [`WALK_BOUND`] may have missed a usable
/// one, so it is [`OpenWithError::Unavailable`], never "none registered".
fn walk_outcome(visited: usize, skipped: usize, bounded: bool) -> Result<(), OpenWithError> {
    if visited == 0 && (skipped > 0 || bounded) {
        return Err(OpenWithError::Unavailable);
    }
    Ok(())
}

/// Copy a shell-allocated string and free it with `CoTaskMemFree`.
#[allow(unsafe_code)]
fn owned_string(value: windows::core::Result<PWSTR>) -> Option<String> {
    let pointer = value.ok()?;
    if pointer.is_null() {
        return None;
    }
    // SAFETY: the shell returned a NUL-terminated UTF-16 string.
    let text = unsafe { pointer.to_string() }.ok();
    // SAFETY: the string was allocated by the shell with the COM task
    // allocator and is not used after this.
    unsafe { CoTaskMemFree(Some(pointer.0.cast_const().cast())) };
    text
}

/// `.ext` of the file name, NUL-terminated, or `None` without one.
fn extension_of(file: &Path) -> Option<Vec<u16>> {
    let extension = file.extension()?;
    if extension.is_empty() {
        return None;
    }
    let mut wide: Vec<u16> = OsStr::new(".").encode_wide().collect();
    wide.extend(extension.encode_wide());
    wide.push(0);
    Some(wide)
}

/// The path the shell parses: a `\\?\C:\…` path loses its verbatim prefix
/// and `\\?\UNC\server\…` becomes `\\server\…`, because the shell's parser
/// does not take verbatim paths.
fn shell_path(file: &Path) -> OsString {
    let text: Vec<u16> = file.as_os_str().encode_wide().collect();
    let prefix: Vec<u16> = r"\\?\".encode_utf16().collect();
    let unc: Vec<u16> = r"\\?\UNC\".encode_utf16().collect();
    let rest = if text.starts_with(&unc) {
        let mut out: Vec<u16> = r"\\".encode_utf16().collect();
        out.extend_from_slice(text.get(unc.len()..).unwrap_or_default());
        out
    } else if text.starts_with(&prefix) {
        text.get(prefix.len()..).unwrap_or_default().to_vec()
    } else {
        text
    };
    OsString::from_wide(&rest)
}

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_extension_is_dotted_and_terminated() {
        let wide = extension_of(Path::new(r"C:\ws\a.txt")).expect("an extension");
        assert_eq!(String::from_utf16_lossy(&wide), ".txt\0");
        assert!(extension_of(Path::new(r"C:\ws\Makefile")).is_none());
    }

    #[test]
    fn verbatim_prefixes_are_removed_for_the_shell() {
        let plain = |path: &str| shell_path(Path::new(path)).into_string().expect("unicode");
        assert_eq!(plain(r"\\?\C:\ws\a.txt"), r"C:\ws\a.txt");
        assert_eq!(
            plain(r"\\?\UNC\server\share\a.txt"),
            r"\\server\share\a.txt"
        );
        assert_eq!(plain(r"C:\ws\a.txt"), r"C:\ws\a.txt");
    }

    #[test]
    fn the_lists_normal_end_is_not_a_failed_step() {
        // `IEnumAssocHandlers::Next` answers `S_FALSE` (1) at the list's end,
        // and its wrapper maps an HRESULT with `ok()`, which treats every
        // non-negative code as success: the end reaches the `fetched == 0`
        // check, not the failed-step error.
        let s_false = windows::core::HRESULT(1);
        assert!(s_false.ok().is_ok());
        assert!(windows::core::HRESULT(-2_147_467_259).ok().is_err());
    }

    #[test]
    fn a_list_that_ends_with_nothing_skipped_is_a_real_empty_list() {
        assert_eq!(walk_outcome(0, 0, false), Ok(()));
    }

    #[test]
    fn a_walk_with_a_readable_handler_keeps_what_it_found() {
        assert_eq!(walk_outcome(1, 0, false), Ok(()));
        assert_eq!(walk_outcome(2, 5, false), Ok(()));
        assert_eq!(walk_outcome(3, 93, true), Ok(()));
    }

    #[test]
    fn only_unreadable_handlers_are_not_an_empty_list() {
        assert_eq!(walk_outcome(0, 1, false), Err(OpenWithError::Unavailable));
    }

    #[test]
    fn a_walk_stopped_at_its_bound_with_nothing_readable_is_not_an_empty_list() {
        assert_eq!(walk_outcome(0, 0, true), Err(OpenWithError::Unavailable));
        assert_eq!(walk_outcome(0, 96, true), Err(OpenWithError::Unavailable));
    }
}
