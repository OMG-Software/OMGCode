//! View a file of the open session's workspace, or open it in another
//! application (ADR-0155).
//!
//! The webview names a session and a file as relative components, as the
//! file tree does (ADR-0083); the workspace comes from the session's record.
//! [`DesktopService::workspace_file_view`] returns the text of one bounded
//! file. [`DesktopService::workspace_file_handlers`] lists the applications
//! the desktop associates with it, and
//! [`DesktopService::workspace_file_open_with`] starts one of them, chosen by
//! its identifier and looked up again by Rust, after a native confirmation
//! that names the application, its program, and the file. The webview never
//! names a program, an argument, or a host path.
//!
//! [`DesktopService::workspace_file_diff`] compares the file with its version
//! in the workspace's `HEAD` commit, read in process by `gix` as the Git tab
//! reads the status (ADR-0085, ADR-0160).
//!
//! None of these is a model action. They do not need the workspace's `read`
//! preference, are not journaled, and grant nothing. A started application
//! runs as the operator, outside the sandbox, on a file a model may have
//! written; the confirmation says so. A review session's folder can be viewed
//! but not opened in another application, because it holds a pull request's
//! files from another account.

use omgcode_core::git_status::status_scope;
use omgcode_core::turn::display_safe_line;
use omgcode_core::workspace_diff::{DiffContent, LineChange, diff_with_head};
use omgcode_core::workspace_entries::{EntriesError, EntriesScope};
use omgcode_core::workspace_file::{
    FileContent, MAX_VIEW_BYTES, OpenTarget, file_scope, is_missing, open_target, view_file,
};
use omgcode_platform::open_with::{self, Handler, OpenWithError};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::DesktopService;
use super::error::DesktopError;
use super::settings_changes::{Confirmation, SettingsPrompt};
use super::wire::SessionRequest;

/// Arguments of `workspace_file_view` and `workspace_file_handlers`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceFileRequest {
    /// The open session, whose recorded workspace holds the file.
    pub session_id: Uuid,
    /// The file's components below the workspace folder.
    pub path: Vec<String>,
}

/// Arguments of `workspace_file_open_with`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceOpenWithRequest {
    /// The open session, whose recorded workspace holds the file.
    pub session_id: Uuid,
    /// The file's components below the workspace folder.
    pub path: Vec<String>,
    /// A handler identifier from `workspace_file_handlers` for this file.
    pub handler_id: String,
}

/// What a view found.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FileViewState {
    /// `text` holds the whole file.
    Text,
    /// The file is not UTF-8 text; nothing is returned.
    Binary,
    /// The file is larger than `max_bytes`; nothing is returned.
    TooLarge,
}

/// The read-only view of one file.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct FileView {
    /// What the read found.
    pub state: FileViewState,
    /// The file's whole text when `state` is `text`, else empty. It is
    /// untrusted text, shown as a text node.
    pub text: String,
    /// The largest file shown.
    pub max_bytes: u64,
}

/// What a comparison with `HEAD` found.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FileDiffState {
    /// `old_text`, `new_text`, and `runs` hold the comparison.
    Text,
    /// A side is not UTF-8 text; nothing is returned.
    Binary,
    /// A side is larger than `max_bytes`; nothing is returned.
    TooLarge,
    /// The workspace folder is not a Git repository.
    NotRepository,
    /// The repository or the file's `HEAD` version cannot be read; `note`
    /// says why.
    Unavailable,
}

/// How a run of lines differs.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffRunKind {
    /// In both versions.
    Same,
    /// Only in `HEAD`.
    Removed,
    /// Only in the working file.
    Added,
}

/// Consecutive lines that differ the same way.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct DiffRunView {
    /// How they differ.
    pub kind: DiffRunKind,
    /// How many lines, at least one.
    pub lines: u32,
}

/// A file compared with its version in `HEAD`, for the diff view.
///
/// A line ends after each `\n`, and a last line without one is still a line.
/// The `same` and `removed` runs count the lines of `old_text`, and the `same`
/// and `added` runs those of `new_text`. Both texts are untrusted and shown as
/// text nodes.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct FileDiffView {
    /// What the comparison found.
    pub state: FileDiffState,
    /// A fixed reason when `state` is `unavailable`. Never file content.
    pub note: Option<String>,
    /// Whether `HEAD` holds the file. When it does not, every line is added.
    pub in_head: bool,
    /// The `HEAD` version's text when `state` is `text`, else empty.
    pub old_text: String,
    /// The working file's text when `state` is `text`, else empty.
    pub new_text: String,
    /// The runs, in order, when `state` is `text`, else empty.
    pub runs: Vec<DiffRunView>,
    /// The working file's CRLF line endings were compared, and are returned,
    /// as LF, because the `HEAD` version has none.
    pub line_endings_normalized: bool,
    /// The largest side compared.
    pub max_bytes: u64,
}

/// One application that can open a file.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct FileHandlerView {
    /// The identifier to send back to `workspace_file_open_with`.
    pub id: String,
    /// The application's name, display-safe.
    pub name: String,
    /// The desktop's default application for this file type.
    pub default: bool,
}

/// The applications that can open a file.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct FileHandlers {
    /// Default first, at most 24.
    pub handlers: Vec<FileHandlerView>,
    /// Why no application is offered when that is not because none is
    /// installed: a review folder's files are not opened elsewhere.
    pub note: Option<String>,
}

/// The note for a review session's folder.
const REVIEW_NOTE: &str = "A review folder holds another account's pull request files; open them in other applications from a clone of your own.";

/// Where the session's file lives: its registered workspace, or an open
/// review's folder.
enum Located {
    Workspace(EntriesScope),
    Review(EntriesScope),
}

impl DesktopService {
    /// The whole text of one file of the session's workspace, or of an open
    /// review's folder, up to 1 MiB.
    ///
    /// # Errors
    ///
    /// `not_found` for an unknown session or a missing file,
    /// `unknown_workspace`, `review_closed`, `invalid_request` for an
    /// unacceptable path or a file that cannot be read (a folder, a link, a
    /// special or multiply linked file), `busy`, `control`, or `internal`.
    pub fn workspace_file_view(
        &self,
        request: WorkspaceFileRequest,
    ) -> Result<FileView, DesktopError> {
        let scope = match self.locate(request.session_id, &request.path)? {
            Located::Workspace(scope) | Located::Review(scope) => scope,
        };
        let content = view_file(&scope).map_err(|error| file_error(&error))?;
        let max_bytes = u64::try_from(MAX_VIEW_BYTES).unwrap_or(u64::MAX);
        Ok(match content {
            FileContent::Text(text) => FileView {
                state: FileViewState::Text,
                text,
                max_bytes,
            },
            FileContent::Binary => FileView {
                state: FileViewState::Binary,
                text: String::new(),
                max_bytes,
            },
            FileContent::TooLarge => FileView {
                state: FileViewState::TooLarge,
                text: String::new(),
                max_bytes,
            },
        })
    }

    /// One file of the session's registered workspace compared, by line, with
    /// its version in the workspace's `HEAD` commit (ADR-0160).
    ///
    /// The working file is read through the broker as
    /// [`Self::workspace_file_view`] reads it. The `HEAD` version is read in
    /// process by `gix` from the plain `<workspace>/.git` repository, with no
    /// program run and no filter applied. Read-only, not a model action, not
    /// journaled, and it grants nothing. A review session has no registered
    /// workspace and is refused.
    ///
    /// # Errors
    ///
    /// `not_found` for an unknown session or a missing file,
    /// `unknown_workspace` for a session whose workspace is not registered
    /// here, `invalid_request` for an unacceptable path or a file that cannot
    /// be read, `busy`, `control`, or `internal`. Repository problems are
    /// states, not errors.
    pub fn workspace_file_diff(
        &self,
        request: WorkspaceFileRequest,
    ) -> Result<FileDiffView, DesktopError> {
        let Some((store, workspace_id)) = self.session_workspace(SessionRequest {
            session_id: request.session_id,
        })?
        else {
            return Err(DesktopError::unknown_workspace());
        };
        let file =
            file_scope(&store, workspace_id, &request.path).map_err(|error| file_error(&error))?;
        let status = status_scope(&store, workspace_id)
            .map_err(|error| DesktopError::from_control(&error))?;
        // Reading both sides touches the disk and the object store: release
        // the settings lock first, as the status and the view do.
        drop(store);
        let content = diff_with_head(&status, &file).map_err(|error| file_error(&error))?;
        Ok(diff_view(content))
    }

    /// The applications that can open one file of the session's workspace.
    /// Nothing is started. A review folder's file, once it is found to be an
    /// ordinary file, gets none and a note.
    ///
    /// # Errors
    ///
    /// As [`Self::workspace_file_view`], and `invalid_request` when the
    /// system's list of applications cannot be read now.
    pub fn workspace_file_handlers(
        &self,
        request: WorkspaceFileRequest,
    ) -> Result<FileHandlers, DesktopError> {
        let scope = match self.locate(request.session_id, &request.path)? {
            Located::Workspace(scope) => scope,
            Located::Review(scope) => {
                open_target(&scope).map_err(|error| file_error(&error))?;
                return Ok(FileHandlers {
                    handlers: Vec::new(),
                    note: Some(REVIEW_NOTE.to_owned()),
                });
            }
        };
        let target = open_target(&scope).map_err(|error| file_error(&error))?;
        let handlers = open_with::handlers(&target.path, target.text)
            .map_err(open_with_error)?
            .into_iter()
            .map(|handler| FileHandlerView {
                name: display_safe_line(&handler.name),
                id: handler.id,
                default: handler.default,
            })
            .collect();
        Ok(FileHandlers {
            handlers,
            note: None,
        })
    }

    /// Open one file of the session's workspace in the application whose
    /// identifier `workspace_file_handlers` gave, after a native confirmation
    /// that names the application, its program, and the file.
    ///
    /// The file and the handler are looked up again after the operator
    /// answers, since the dialog can stay open as long as they like: the file
    /// must still be an ordinary file of the registered workspace, and the
    /// handler must still be offered exactly as confirmed: the same name and
    /// program and, on Linux, the same arguments and working folder.
    /// Otherwise nothing starts.
    ///
    /// # Errors
    ///
    /// As [`Self::workspace_file_view`], and `invalid_request` for a review
    /// folder, an application that is not offered for the file, one that
    /// changed while the dialog was open, one that could not be started, or a
    /// Windows shell that did not answer in time; `cancelled` when the
    /// operator does not confirm.
    pub fn workspace_file_open_with(
        &self,
        request: WorkspaceOpenWithRequest,
        prompt: &dyn SettingsPrompt,
    ) -> Result<(), DesktopError> {
        let (target, handler) = self.open_with_choice(&request)?;
        if !prompt.confirm(&confirmation(&request.path, &target, &handler)) {
            return Err(DesktopError::cancelled());
        }
        let (target_now, handler_now) = self.open_with_choice(&request)?;
        // The whole handler is compared, its private launch data included, so
        // an entry whose arguments or folder changed during the dialog is
        // refused even when its program did not.
        if target_now.path != target.path || handler_now != handler {
            return Err(DesktopError::invalid_request(
                "The file or the application changed while the confirmation was open. Nothing was opened.",
            ));
        }
        open_with::launch(&handler_now, &target_now.path, &target_now.folder)
            .map_err(open_with_error)
    }
}

impl DesktopService {
    /// Resolve the file and the chosen handler, with no lock held after.
    fn open_with_choice(
        &self,
        request: &WorkspaceOpenWithRequest,
    ) -> Result<(OpenTarget, Handler), DesktopError> {
        let scope = match self.locate(request.session_id, &request.path)? {
            Located::Workspace(scope) => scope,
            Located::Review(_) => return Err(DesktopError::invalid_request(REVIEW_NOTE)),
        };
        let target = open_target(&scope).map_err(|error| file_error(&error))?;
        let handler = open_with::find(&target.path, target.text, &request.handler_id)
            .map_err(open_with_error)?;
        Ok((target, handler))
    }

    /// The validated file scope of a session's workspace or open review. The
    /// settings store, which is the settings lock, is released before this
    /// returns, so the file system work that follows holds no lock.
    fn locate(&self, session_id: Uuid, path: &[String]) -> Result<Located, DesktopError> {
        if let Some((store, workspace_id)) =
            self.session_workspace(SessionRequest { session_id })?
        {
            let scope =
                file_scope(&store, workspace_id, path).map_err(|error| file_error(&error))?;
            drop(store);
            return Ok(Located::Workspace(scope));
        }
        let inner = &self.inner;
        let Some((recorded, _)) = inner.session_recorded_workspace(session_id)? else {
            return Err(DesktopError::unknown_workspace());
        };
        let Some(store) = inner.open_control()? else {
            return Err(DesktopError::unknown_workspace());
        };
        let Some(review) = store.review_workspace_for(recorded) else {
            return Err(DesktopError::unknown_workspace());
        };
        if !review.is_active() {
            return Err(DesktopError::review_closed());
        }
        let scope = file_scope(&store, review.id(), path).map_err(|error| file_error(&error))?;
        drop(store);
        Ok(Located::Review(scope))
    }
}

/// The native confirmation. Every word is fixed text, a display-safe name, or
/// a display-safe path. It says that the path, not the checked file, is
/// opened, since the application reads it after the last check.
fn confirmation(components: &[String], target: &OpenTarget, handler: &Handler) -> Confirmation {
    Confirmation {
        title: "Open with another application",
        message: format!(
            "Open {} with {}?\n\nProgram: {}\nFile: {}\n\nThe application runs as you, outside the sandbox that OMGCode applies to model commands, with your account's access to your files and network. A model may have written this file. Open it only with an application you trust with untrusted files.\n\nThe application opens the file by this path. OMGCode checks the file again just before starting it, but cannot stop another program from replacing the file after that check.",
            display_safe_line(&components.join("/")),
            display_safe_line(&handler.name),
            display_safe_line(&handler.program),
            display_safe_line(&target.path.to_string_lossy()),
        ),
    }
}

/// Shape a comparison for the wire.
fn diff_view(content: DiffContent) -> FileDiffView {
    let mut view = FileDiffView {
        state: FileDiffState::Text,
        note: None,
        in_head: false,
        old_text: String::new(),
        new_text: String::new(),
        runs: Vec::new(),
        line_endings_normalized: false,
        max_bytes: u64::try_from(MAX_VIEW_BYTES).unwrap_or(u64::MAX),
    };
    match content {
        DiffContent::Text(diff) => {
            view.in_head = diff.in_head;
            view.old_text = diff.old;
            view.new_text = diff.new;
            view.line_endings_normalized = diff.normalized;
            view.runs = diff
                .runs
                .into_iter()
                .map(|run| DiffRunView {
                    kind: match run.change {
                        LineChange::Same => DiffRunKind::Same,
                        LineChange::Removed => DiffRunKind::Removed,
                        LineChange::Added => DiffRunKind::Added,
                    },
                    lines: run.lines,
                })
                .collect();
        }
        DiffContent::Binary => view.state = FileDiffState::Binary,
        DiffContent::TooLarge => view.state = FileDiffState::TooLarge,
        DiffContent::NotRepository => view.state = FileDiffState::NotRepository,
        DiffContent::Unavailable(reason) => {
            view.state = FileDiffState::Unavailable;
            view.note = Some(reason.to_owned());
        }
    }
    view
}

/// Map a file failure. Fixed text only: no path, no native error text.
fn file_error(error: &EntriesError) -> DesktopError {
    match error {
        EntriesError::InvalidPath(_) => {
            DesktopError::invalid_request("The file path is not acceptable.")
        }
        EntriesError::Native(_) if is_missing(error) => DesktopError::not_found("file"),
        EntriesError::Native(_) => DesktopError::invalid_request(
            "The file could not be read. Only an ordinary file inside the workspace, not a folder, link, or special file, can be opened.",
        ),
        other => DesktopError::from_entries(other),
    }
}

/// Map a handler failure. Fixed text only.
fn open_with_error(error: OpenWithError) -> DesktopError {
    DesktopError::invalid_request(match error {
        OpenWithError::UnknownHandler => "That application is not offered for this file now.",
        OpenWithError::LaunchFailed => "The application could not be started.",
        OpenWithError::Busy => {
            "An earlier request to open a file has not finished. Try again shortly."
        }
        OpenWithError::Unavailable => "The system's list of applications could not be read.",
        OpenWithError::TimedOut => {
            "The system did not answer within 10 seconds. If an application was chosen, it may still open."
        }
    })
}
