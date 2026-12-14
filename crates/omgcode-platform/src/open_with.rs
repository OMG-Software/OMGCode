//! Open one file in an installed application that the operator chose
//! (ADR-0155).
//!
//! [`handlers`] lists the applications the desktop associates with a file, and
//! [`launch`] starts one of them on that file. Linux and other Unix systems
//! read the operator's XDG desktop entries and shared MIME database and start
//! the entry's `Exec` program directly, with no shell. Windows asks the shell
//! for the file type's recommended association handlers and invokes the chosen
//! one through the shell, on a thread of its own with its own COM apartment.
//!
//! Nothing here decides whether a launch is allowed: the caller checks the
//! file and asks the operator first. A [`Handler`] is found again by its
//! identifier at launch, never built from a caller's program or arguments. A
//! started application belongs to the operator's desktop session, runs as the
//! operator, outside any sandbox, and is not supervised.

use std::fmt;
use std::path::Path;

#[cfg(windows)]
mod windows;
#[cfg(not(windows))]
mod xdg;

/// The most handlers [`handlers`] returns for one file.
pub const MAX_HANDLERS: usize = 24;

/// The longest handler identifier, in bytes, that a caller may look up.
pub const MAX_HANDLER_ID_LEN: usize = 1024;

/// One application that can open a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Handler {
    /// The identifier that [`find`] looks up: the desktop entry's identifier
    /// on Linux (`org.kde.kate.desktop`), the handler's name on Windows (its
    /// program path or application identifier).
    pub id: String,
    /// The application's name, for display.
    pub name: String,
    /// What runs, for the operator's confirmation: the resolved program on
    /// Linux, the handler's name on Windows.
    pub program: String,
    /// The desktop's default application for this file's type. Linux only;
    /// Windows reports no default.
    pub default: bool,
    // Windows finds its handler again by `id` at launch and keeps nothing here.
    #[cfg_attr(windows, allow(dead_code))]
    launch: Launch,
}

#[cfg(windows)]
type Launch = windows::Launch;
#[cfg(not(windows))]
type Launch = xdg::Launch;

/// Why a file was not handed to an application.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenWithError {
    /// The chosen handler is not among the file's handlers now.
    UnknownHandler,
    /// The application could not be started.
    LaunchFailed,
    /// An earlier Windows shell call is still running, so a handler appears
    /// to be hung. Only one runs at a time.
    Busy,
    /// The Windows shell's list of handlers could not be created or walked.
    /// Distinct from an empty list, which means none is registered.
    Unavailable,
    /// A Windows shell call did not finish within ten seconds. It is left to
    /// finish on its own thread, so a launch may still happen; its outcome
    /// is not known.
    TimedOut,
}

impl fmt::Display for OpenWithError {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        output.write_str(match self {
            Self::UnknownHandler => "the application is not offered for this file",
            Self::LaunchFailed => "the application could not be started",
            Self::Busy => "an earlier request to the shell has not finished",
            Self::Unavailable => "the shell's list of applications could not be read",
            Self::TimedOut => "the shell did not answer in time",
        })
    }
}

impl std::error::Error for OpenWithError {}

/// The applications the desktop associates with `file`, default first, at
/// most [`MAX_HANDLERS`].
///
/// `file` is an absolute path. On Linux its name selects a MIME type through
/// the shared MIME database's globs; a name no glob matches is `text/plain`
/// when `text` is true, and `application/octet-stream` otherwise, and `text`
/// also adds the `text/plain` handlers. On Windows the file's extension
/// selects the shell's recommended handlers and `text` is not used; a name
/// without an extension has none. Desktop entries that are hidden, not shown,
/// run in a terminal, or whose program cannot be found are left out. Nothing
/// is started. On Linux a configuration file that cannot be read yields fewer
/// handlers, not an error.
///
/// # Errors
///
/// On Windows, [`OpenWithError::Busy`] while an earlier shell call is still
/// running, [`OpenWithError::TimedOut`] when the shell does not answer in
/// time, [`OpenWithError::Unavailable`] when its list cannot be read, and
/// [`OpenWithError::LaunchFailed`] when the shell cannot be asked.
/// An empty list means the question was answered and no handler is
/// registered.
pub fn handlers(file: &Path, text: bool) -> Result<Vec<Handler>, OpenWithError> {
    #[cfg(windows)]
    {
        let _ = text; // Windows selects handlers by extension only.
        windows::handlers(file)
    }
    #[cfg(not(windows))]
    {
        Ok(xdg::handlers(&xdg::Dirs::from_env(), file, text))
    }
}

/// The handler of `file` whose identifier is `id`, looked up afresh.
///
/// # Errors
///
/// [`OpenWithError::UnknownHandler`] when no current handler has that
/// identifier, including one longer than [`MAX_HANDLER_ID_LEN`], and the
/// errors of [`handlers`].
pub fn find(file: &Path, text: bool, id: &str) -> Result<Handler, OpenWithError> {
    if id.is_empty() || id.len() > MAX_HANDLER_ID_LEN {
        return Err(OpenWithError::UnknownHandler);
    }
    handlers(file, text)?
        .into_iter()
        .find(|handler| handler.id == id)
        .ok_or(OpenWithError::UnknownHandler)
}

/// Start `handler` on `file`, in `folder` unless the desktop entry names its
/// own working folder.
///
/// The application is not waited for. On Linux the started process is put in
/// a process group of its own, with standard input and output closed, and a
/// detached thread reaps it when it ends. On Windows the shell call runs on a
/// thread of its own and is waited for at most ten seconds; a call still
/// running then is left to finish, and [`OpenWithError::TimedOut`] says the
/// outcome is unknown.
///
/// A path is not a handle: `file` can be replaced between the caller's check
/// and the moment the application opens it. The application runs as the
/// operator and confers no access they do not already have.
///
/// # Errors
///
/// [`OpenWithError::UnknownHandler`] on Windows when the handler has gone,
/// [`OpenWithError::Busy`] while an earlier Windows shell call is still
/// running, [`OpenWithError::TimedOut`] when it does not finish in time, and
/// [`OpenWithError::LaunchFailed`] otherwise.
pub fn launch(handler: &Handler, file: &Path, folder: &Path) -> Result<(), OpenWithError> {
    #[cfg(windows)]
    {
        let _ = folder; // The shell chooses the working folder.
        windows::launch(&handler.id, file)
    }
    #[cfg(not(windows))]
    {
        xdg::launch(&handler.launch, file, folder)
    }
}
