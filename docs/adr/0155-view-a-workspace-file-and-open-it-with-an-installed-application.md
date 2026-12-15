# 0155: View a workspace file and open it with an installed application

- Status: Accepted
- Date: 2026-12-14

## Context

The right-hand panel's Files tab showed names and kinds only (ADR-0083), and
the Git tab showed changed paths as text (ADR-0085). Neither let the operator
look at a file. The operator asked for a right-click menu on a file name in
both tabs with **View** and **Open with**, the latter listing the installed
viewers and editors.

Viewing a file and opening it in another program are different in kind.
Viewing hands bytes from the workspace to the `main` webview, which must still
render them inertly. Opening starts a program as the operator, outside the
sandbox that model commands get, on a file that a model may have written. The
webview has no authority (ADR-0083, ADR-0124), so it must not be able to name
a program or a host path, or start anything without the operator's
confirmation.

The operator chose three things:

- **View** is an in-app, read-only, size-bounded viewer. It is not the
  system's default application.
- Every **Open with** needs a native confirmation, as the terminal does
  (ADR-0124).
- Both Linux and Windows are supported. The Windows path can be
  compile-checked only in CI and has not run.

## Decision

1. **Three `main` commands.**
   - `workspace_file_view` returns one file's text.
   - `workspace_file_handlers` lists the applications that can open it.
   - `workspace_file_open_with` opens it in one of them.

   Each takes the session identifier and the file's relative name components,
   checked as `workspace_entries` checks a folder's (ADR-0083) and refused when
   empty. The open command also takes a handler identifier from the list.

   Rust resolves the session's registered workspace and releases the settings
   lock before touching the file system. No command takes a host path, a
   program, or an argument. The commands are in the `main` window policy and
   capability only. None is a model action or journaled, and none needs the
   workspace's `read` preference: the operator reads their own workspace, as
   the Files tab and the terminal already let them.
2. **The file is read through the broker.** One bounded read of at most
   1 MiB (the broker's `MAX_FILE_BYTES`) through the workspace's directory
   handle. That read refuses:
   - links, special files, and multiply linked files;
   - paths that leave the workspace;
   - the `.OMGCode` store.

   The answer is one of three states:
   - `text`: valid UTF-8 with no NUL byte.
   - `binary`: anything else.
   - `too_large`: over the bound. Nothing is returned.

   The viewer is a modal dialog that puts the text into a `<pre>` as one text
   node. It never renders it, follows a link, or runs anything. A review
   session's open review folder can be viewed the same way; a closed one is
   refused with `review_closed`.
3. **Rows that offer the menu.**
   - In the Files tab, a `file` entry now has `openable` true when its name
     passes the component checks. Before, only directories had it. A lossy or
     unacceptable name offers no menu.
   - In the Git tab, each changed path gains `openable`. It is false for:
     - a lossy path;
     - a deleted file;
     - an untracked folder, which has a trailing `/`;
     - a path that the display escaping changed;
     - a path whose `/`-split components fail the checks.

   The menu opens on right-click, the context-menu key, or Shift+F10. Enter or
   a double-click views the file.
4. **Rust lists the handlers; the webview gets names and identifiers only.**
   - **Linux** reads the XDG desktop entries and the MIME associations in
     process. No program runs, and neither `xdg-mime` nor `gio` is called.
     - The file's MIME types come from the shared-mime-info `globs2`,
       `aliases`, and `subclasses` files, plus `text/plain` for a broker text
       read.
     - Handlers are listed in this order: the `mimeapps.list` default first,
       then the added associations, then every entry that lists one of those
       types. Removed associations are honoured.
     - An entry is skipped when any of these holds:
       - it is hidden, `NoDisplay`, or `Terminal`;
       - it is not an `Application`;
       - it fails `OnlyShowIn` or `NotShowIn` for `XDG_CURRENT_DESKTOP`;
       - its `TryExec` or program is not found;
       - its `Exec` line cannot be parsed.
     - At most 24 handlers are listed. Every file read is bounded: 64 KiB per
       entry, 1 MiB per list, 4 MiB for `globs2`, and 8,192 directory
       entries, each data folder taking an equal share of what is left so one
       oversized folder cannot hide the rest. A linked folder inside
       `applications` is not entered; a linked desktop entry, as Flatpak
       exports, is read if its target is a regular file.
     - The identifier is the desktop-file id.
   - **Windows** asks the shell for the extension's recommended handlers
     (`SHAssocEnumHandlers` with `ASSOC_FILTER_RECOMMENDED`). The identifier is
     the handler's `GetName` value, usually the program's path, so on Windows
     the webview learns that path. It is only looked up again, never run as
     given. Each shell call runs on its own
     single-threaded COM apartment with a 10-second wait, and only one call
     runs at a time. A busy shell or a call that is still running after the
     wait is an error, never an empty list or a launch reported as done: the
     launch's outcome is then unknown, and the operator is told it may still
     open.
5. **Opening is confirmed, rechecked, and started without a shell.**
   - Rust resolves the file and the chosen handler before showing anything. An
     identifier that is not offered for that file now is refused before any
     dialog.
   - The native confirmation names the file, the application, the program,
     and the host path. It says that the application runs as the operator,
     outside the sandbox, with their access to files and network, that a
     model may have written the file, and that the application opens the
     path, which OMGCode checks again just before starting it but cannot keep
     from being replaced after that check.
   - After the operator confirms, Rust resolves both again. If the file no
     longer passes the workspace-file checks or resolves to another path, or
     the handler is not equal to the one confirmed (its name, program, and,
     on Linux, arguments, icon, entry file, and working folder), nothing
     starts.
   - On Linux the entry's `Exec` line is split by the specification's quoting
     rules. The file's absolute path replaces `%f` or `%F` as one argument,
     and its percent-encoded `file:` URI replaces `%u` or `%U`; the path is
     appended when there is no file code. An empty argument in the entry
     stays an empty argument. An entry that would put a file code inside a
     quoted argument or after a shell or interpreter is not offered
     ([ADR-0159](0159-refuse-desktop-entries-that-put-the-file-path-into-shell-code.md)).
     The program runs directly, never through a shell:
     - in a new process group;
     - in the entry's `Path` folder, or else the workspace folder;
     - with null standard streams;
     - with the desktop's environment;
     - reaped by a detached thread.
   - On Windows the shell handler's `Invoke` receives the file as a data
     object.

   OMGCode does not supervise, confine, or end the program afterwards.
6. **Review folders are not opened elsewhere.** A review folder holds another
   account's pull request files (ADR-0144). The handler list for one of its
   files, once the broker finds the file, is empty with a note, and an open
   request is refused.
7. **Windows adds the `windows` crate to the platform layer.** It is pinned at
   `=0.62.2` with the `Win32_System_Com` and `Win32_UI_Shell` features. The
   crate was already in the lock file through other dependencies, so no new
   crate is downloaded.

## Alternatives considered

- **`xdg-open`, `gio open`, or the default application for View.** These
  start a program the operator did not name, chosen by configuration that
  could be changed. On Windows, `ShellExecute` on a `.bat`, `.ps1`, or `.exe`
  runs it. The operator chose an in-app viewer.
- **`gtk-launch` or `gio launch` to start a desktop entry.** These start a
  helper program that does its own lookup, so what is confirmed and what runs
  could differ. Parsing the entry in Rust lets the dialog name the exact
  program that runs.
- **The Windows "Open with" dialog (`SHOpenWithDialog`).** The application
  would be chosen in a system dialog that OMGCode cannot name in its
  confirmation, and it can change the file type's default.
- **Confirm once per application, or not at all.** A compromised `main`
  webview could then open any workspace file in any listed program without
  the operator seeing a dialog. The operator chose a confirmation each time.
- **An editor in the webview.** Editing needs the checkpointed apply path and
  its writers-stopped acknowledgement. That is a larger change and was not
  asked for.
- **Gate View on the `read` preference.** That preference governs the model.
  The operator can already read the workspace through their own terminal and
  file manager.

## Consequences

- The `main` webview can now receive file content: at most 1 MiB of text from
  one file that the operator chose, shown inertly. The "names only" property
  of ADR-0083 no longer holds for the Files tab as a whole. The tree itself is
  still names and kinds.
- The `main` window has 46 commands and the shell 105.
  `workspace_file_open_with` is the second `main` handler, after
  `terminal_open`, that starts a program, and one more that may open a native
  dialog.
- A launched application runs as the operator, unconfined and unsupervised,
  with the file's host path. On Linux it starts in the desktop's
  `omgcode-supervisor` cgroup leaf (ADR-0153) and stays there.
- Neither the confirmation nor the recheck can stop the file from changing
  between the recheck and the moment the application reads it: the
  application opens the file by path, and a path is not a handle. A process
  that can write the workspace, a model command included, could replace the
  file with a link in that window, and the application would follow it. The
  application runs as the operator, who could open the link's target
  themselves, so this confers no access the operator lacks, but it can show
  them a file other than the one they chose. Launching a private copy would
  stop the swap but would make an editor save to the copy, not the
  workspace, so it was not done. The recheck stops a file swapped for a link,
  a file swapped for another file at another path, or a handler changed in
  any field while the dialog was open. It does not detect one ordinary file
  replaced by another at the same path.
- Observed:
  - Rust tests cover viewing, refusals, links and hard links, the handler
    list, a declined dialog, a file swapped for a link and a desktop entry
    whose arguments changed during the dialog, and a confirmed launch of a
    recording program in a fake XDG desktop on Linux.
  - Frontend tests cover the menu, the viewer, and both tabs.
  - On this Fedora 45 host, a temporary test listed the installed text
    editors, image viewers, and PDF viewer for matching files.
- Not observed:
  - The desktop crate was not built locally for lack of GTK and WebKit
    development packages, so its handlers and policy tests run only in CI.
  - The Windows code was not compiled here, and no Windows handler list or
    launch has run.
  - No real application was opened from the running desktop.

## References

- [ADR-0083](0083-show-a-names-only-workspace-file-tree-in-the-right-panel.md)
- [ADR-0085](0085-read-git-status-with-gix-without-running-programs.md)
- [ADR-0101](0101-make-every-section-divider-movable.md)
- [ADR-0124](0124-add-an-operator-terminal-to-the-desktop-terminal-tab.md)
- [ADR-0144](0144-fetch-reviews-from-github-into-isolated-review-folders-and-run-review-sessions.md)
- [ADR-0159](0159-refuse-desktop-entries-that-put-the-file-path-into-shell-code.md)
- [ADR-0153](0153-prepare-the-linux-desktops-cgroup-before-it-starts-any-child.md)
- [Desktop interface](../desktop-interface.md)
- [Desktop Entry Specification](https://specifications.freedesktop.org/desktop-entry-spec/latest/)
- [Association between MIME types and applications](https://specifications.freedesktop.org/mime-apps-spec/latest/)
