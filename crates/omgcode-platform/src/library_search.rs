//! Limit where Windows looks for a library that is loaded by name alone.
//!
//! By default Windows searches the program's own folder, the current folder,
//! and every folder on `PATH`. A library that anyone placed in one of them
//! then runs inside OMGCode. Two dependencies load by bare name: the terminal
//! crate tries an optional `conpty.dll`, and the window library loads
//! `uxtheme.dll` (ADR-0180).
//!
//! The limit covers libraries loaded while the process runs. Windows resolves
//! the ones that the executable itself imports before any of this code runs.

use std::io;

/// Search only the Windows system folder for a library loaded by name alone.
///
/// The change holds for the whole process and cannot be undone; calling this
/// again is harmless. Loading a library by its full path still works, and
/// child processes do not inherit the limit. Elsewhere this does nothing.
///
/// # Errors
///
/// The operating system's error when it refuses the change. The caller must
/// then load nothing by name.
pub fn restrict_to_system_folder() -> io::Result<()> {
    restrict()
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn restrict() -> io::Result<()> {
    use windows_sys::Win32::System::LibraryLoader::{
        LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories,
    };

    // SAFETY: the call takes a flag by value and touches no memory of ours.
    if unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(windows))]
#[allow(clippy::unnecessary_wraps)]
const fn restrict() -> io::Result<()> {
    Ok(())
}
