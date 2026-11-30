# 0124: Add an operator terminal to the desktop Terminal tab

- Status: Accepted
- Date: 2026-11-30

## Context

The right-hand panel's Terminal tab was a placeholder. ADR-0072 decided it
"has no terminal" and deferred a shell, because an unconfined pseudoterminal
would let the `main` webview run any command with the operator's rights, a
confined shell would need interactive support in the one-shot runner, and
either needs new dependencies and its own record. This is that record. The
operator asked for a terminal in that tab: PowerShell on Windows, `bash` on
Linux, and the platform default elsewhere.

A terminal is a different thing from a model command. The operator types it,
as themselves, in a shell they expect to behave like their own: their
profile, their `PATH`, their network. A sandbox that blocked that would not be
a terminal.

## Decision

1. **The tab runs the operator's shell in a pseudoterminal.** Each session can
   have one terminal, started in the session's registered workspace folder, and
   at most four are open across all sessions. A terminal keeps running while
   its tab is hidden or another session is open, and its screen is drawn only
   while it is visible.
2. **The shell is chosen by Rust, never by the webview.** On Windows it is
   Windows PowerShell under `%SystemRoot%\System32`, by absolute path and never
   through `PATH`, started with `-NoLogo`. Elsewhere it is `$SHELL` when that
   is an absolute program, else `/bin/bash`, else `/bin/sh`. The webview sends
   a session identifier and a size. It names no program, folder, argument, or
   environment variable. The folder comes from the session's record through
   core, which checks that it is still the registered directory
   (`workspace_folder`); the process environment is inherited, with `TERM` and
   `COLORTERM` set.
3. **Starting one needs a native confirmation.** Rust shows a system dialog
   that names the program and the folder and says the terminal runs as the
   operator, outside the sandbox that model commands get, that the model cannot
   type into it, and that nothing it prints is sent to the model. No webview
   can answer it. Declining starts nothing. The dialog can stay open as long as
   the operator likes, and `portable-pty` starts a shell in the home folder,
   without an error, when its working folder is not a directory, so the
   registration and the folder are read and checked again after the answer. The
   shell starts in the folder that was confirmed or not at all. That narrows the
   window to the spawn and cannot close it, because the spawn resolves the folder
   itself.
4. **Five commands, `main` only:** `terminal_open`, `terminal_input`,
   `terminal_resize`, `terminal_ack`, and `terminal_close`, each checked by the
   window policy and granted in the `main` capability. The policy now has 79
   commands, 37 in `main`. Output is pushed through a channel that
   `terminal_open` takes, one per terminal, the form `chat_subscribe` uses.
5. **No model path.** No tool writes to a terminal, and its output is never
   journaled, put in a model's context, or logged. It is untrusted display text.
6. **Output flow is bounded, end to end.** Per terminal, one thread reads
   the pseudoterminal into a bounded queue, one sends to the webview at no more
   than 256 KiB per 100 ms, one writes input from a bounded queue, and one waits
   for the shell. A full queue stops the reader and the pseudoterminal fills.
   That alone does not bound memory, because Tauri accepts a channel send
   without waiting for the webview and holds a large payload in a queue of its
   own until the webview fetches it. So each terminal also has a credit of 1 MiB
   of output sent and not acknowledged. The sender reserves before it sends and
   waits at the bound; the screen calls `terminal_ack` with the bytes it has
   parsed. At the bound the terminal stops reading the shell until the screen
   catches up, and the program blocks on its full pipe. The alternative, ending
   a terminal whose screen falls behind, was not chosen because a slow screen is
   not a fault. A close, or a webview that goes away, wakes a waiting sender. A
   screen that stops acknowledging after the shell has ended is not waited for
   for ever: after five seconds without an acknowledgement, and only when
   there is no room, since a piece that fits is still sent, the rest of the
   output is dropped, the exit is reported, and the terminal gives up its place,
   because a screen that is silent that long is not drawing, and the terminal
   would otherwise hold one of the four places until it was closed. The five
   seconds count from the screen's last acknowledgement that freed anything, so
   a screen that is slow but moving is not cut off, and one that acknowledges
   nothing, or nothing it was owed, is. Output is also read for at most ten
   seconds after the shell has ended, whatever it does, which ends a wait for
   room too, so acknowledgements that free too little cannot hold it open, because a descendant that holds the
   pseudoterminal open and keeps writing never lets it go quiet; what is read
   after that is dropped, the exit is reported, and the place is given up. The
   exit event is unchanged, so the screen is not told that output was dropped. The
   acknowledgement is flow control from the same webview that receives the
   output, not a security boundary: one that lies only removes its own bound.
   Output travels as base64 so a UTF-8 sequence split between reads survives.
   Input is at most 64 KiB per call. A paste longer than one piece goes in
   pieces, one call at a time, and the end marker of a bracketed paste is never
   split between two of them. If a later piece is refused after an earlier one
   was accepted, the shell has been told a paste began, so the tab sends the end
   marker next and the shell is not left inside the bracket; a paste whose first
   piece is refused sends nothing. The marker can be refused too, so the paste
   counts as open until Rust accepts the marker: the tab offers it again after
   a short wait, refuses all other input meanwhile, and after about five seconds
   of refusals closes the terminal and says why, because a shell left inside a
   paste would take everything typed next as pasted text. Once the
   shell has ended, the sender takes the output as complete after one second of
   quiet and does not wait for end-of-output, because a pseudoconsole host that
   is stuck keeps its pipe open, and without that bound the terminal would never
   report that its shell ended.
7. **Close hangs up, then ends.** Closing drops the master side, which
   closes the pseudoconsole on Windows. On Unix it does not hang the shell up
   by itself, because `portable-pty`'s reader and writer each keep a duplicate
   of the master descriptor, so SIGHUP is sent to the shell's process group
   explicitly. A shell still alive after one second is killed, and on Unix its
   whole process group with it. Application shutdown closes every terminal the
   same way, together, after it has asked every chat turn to stop: the turn table
   closes and each turn is asked to cancel first, so none starts and none keeps
   sending model requests or dispatching tools while terminals are closed, and
   the turns' grace period counts from that request. A start holds a shutdown gate (a read-write lock) for
   reading from its admission until its terminal is in the hub, and shutdown
   takes the gate for writing while it marks the hub closed and drains the
   terminals. So shutdown waits for every start under way, with no deadline that
   could expire first, finds that start's terminal in the hub, and closes it; a
   start admitted after shutdown finds the hub closed. A terminal asked for
   after that is refused before its dialog. The operator's confirmation is
   outside the gate, so a dialog left open cannot hold shutdown; a start that
   wedged inside the operating system's pty or spawn call would. A start whose
   reader or writer cannot be opened after the shell has started ends the shell
   and waits until the child is confirmed gone, for at most one second, before it
   reports the failure and releases its admission, so the gate is not released
   while that shell lives. On Unix the shell's whole process group is killed
   first, because `portable-pty` asks a process to hang up and then kills it
   without waiting. A shell still there after the second is handed to a thread
   that reaps it, so none is left a zombie, and the start does not wait for it.
   That shell is counted until the thread has reaped it, and the count is
   shutdown's to see: it waits for the count within its grace period and reports
   what is left, together with any terminal whose shell outlived its kill, as
   `shells_still_running` in the shutdown report, so an unconfirmed cleanup is
   never reported as a finished one. Only the operating system declining to end
   a process leaves one. If no thread can be had for the reaping, or the reaping
   wait fails, the shell stays counted for good, since nothing will confirm it.
   The same holds for a start that fails because a thread would not start, if
   its shell cannot be seen to end. Such a start ends its terminal without
   dropping the master side, which closes a Windows pseudoconsole and can wait
   for output that no reader is left to read; the waiter drops it once the shell
   has ended. A shell counted as unreaped holds one of the four places, so a
   fifth is not started beside four while one is only presumed dead. A waiter
   that cannot ask about a shell
   records it as ended, so that nothing signals an identifier that may have been
   reused, and as not confirmed, which is a separate fact: the terminal stays
   listed and shutdown reports it.
   The same holds when no thread can be had for the waiter: the child is kept in
   a slot the waiter empties as it starts, so a failed spawn gives it back, to
   be ended and reaped by the start that failed. On Unix a shell is signalled
   only while it is known not to have been reaped, because reaping frees its
   identifier for another process. The waiter asks without blocking, inside a
   lock that every signaller also takes, and sets `exited` before it lets go,
   so a signal that finds `exited` unset holds an identifier that still names the
   shell. The cost is that the waiter looks every 20 milliseconds instead of
   blocking, and the shell's exit is seen that much later. A close removes the
   terminal from the hub only once its shell has ended, so it counts against the
   limit of four while it dies, shutdown still finds it, and a second close
   waits for the shell too. Shutdown does the same: it leaves the terminals
   listed while it closes them, so a close or a second shutdown that comes
   meanwhile finds them, kills the shell and waits for its end as well, and it
   forgets only those whose shells are known to be gone. A terminal whose sender
   has finished is not forgotten for that alone: the output can end and the
   status never come while the shell lives, so a place is released, and a
   terminal forgotten, only when the shell is also known to be gone. A webview
   that goes away
   (its sink refuses an event) ends its shell at once and frees its place. A
   shell that ends by itself frees its place. Either way the terminal closes its
   input queue, which is what ends the writer thread: the writer waits on that
   queue, and the hub keeps the terminal until a later start, a close, or
   shutdown, so without this the writer and its duplicate of the master side
   would stay that long. A terminal whose input is closed answers `not_found`
   to more input.
8. **The webview draws the screen itself.** The VT parser and screen buffer are
   `@xterm/headless` 6.0.0 (MIT), which has no DOM, no network, no clipboard
   and no links, and answers the cursor-position and device-attribute queries
   that a Windows pseudoconsole sends its host at startup and waits for. Our own
   code draws the visible rows as text nodes and class names. The 256 colors are
   classes in a stylesheet, true color is matched to the nearest palette color,
   and no inline style is written, so the content security policy is unchanged
   and ADR-0101's one writer of style still holds. Titles, hyperlinks, clipboard
   writes, and mouse modes in the output are parsed and ignored.
9. **Keyboard, paste, and copy follow terminal convention.** Keys become xterm
   byte sequences (AltGr stays a plain character). A paste has line breaks
   turned into Enter and every control character, including Escape, dropped,
   and is wrapped in bracketed-paste markers when the program asked, so a paste
   cannot end the bracket early and type. Control+Shift+C copies a selection,
   and Control+C copies one when there is a selection and otherwise
   interrupts. The webview reads no clipboard. Input is sent one call at a
   time, because Tauri runs each command on a pool thread and two calls in
   flight could reach the shell reversed.
10. **Dependencies.** `portable-pty` 0.9.0, pinned exactly (MIT, no default
    features): ConPTY on Windows and `openpty` on Unix behind a safe API, so no
    new `unsafe` is added to the workspace, which forbids it outside the
    platform crate. It adds nine more crates to `Cargo.lock`: `cfg_aliases`,
    `downcast-rs`, `filedescriptor`, `lazy_static`, `nix`, `serial2`,
    `shared_library`, `shell-words`, and `winreg`. Their build scripts and
    unsafe code were not reviewed. Frontend: `@xterm/headless` 6.0.0, pinned
    exactly, installed with scripts off, with no runtime dependencies of its own.

## Alternatives considered

- **The full `@xterm/xterm`.** Tried and rejected. Under the shipped policy
  (`style-src 'self'`) its default renderer injects `<style>` elements, which
  the browser blocked (eight violations) and colored cells got no color classes.
  Its WebGL renderer draws correctly under the policy, but the core still tries
  the blocked renderer first, so the violations remain, a lost WebGL context
  falls back to the blocked renderer, and it needs a GPU path that WebKitGTK may
  not give. Allowing inline styles for the whole application was rejected.
- **A confined terminal** in the workspace's AppContainer or Landlock sandbox.
  Not built. It would not be the operator's shell: no profile, a restricted
  `PATH`, no network by default. The interactive support the one-shot runner
  lacks is still missing.
- **A native terminal window** started by Rust. It removes the webview's
  keyboard from the authority, but it is not the in-panel terminal that was
  asked for.
- **A command box that runs one line at a time** with piped output. Rejected:
  no working directory, environment, prompt, or interactive program carries from
  one line to the next.
- **Answering the pseudoconsole's startup query in Rust.** Rejected. The
  webview's emulator answers every query, and a second answer would reach the
  shell as typed input.
- **Our own VT parser.** Rejected. A parser that handles PSReadLine and
  readline's cursor addressing is a large, error-prone surface for a security
  boundary that a maintained parser already covers.
- **Confirming once per workspace or once per application run.** Rejected. A
  terminal is long lived and full authority; one dialog per start is cheap.

## Consequences

- This is the first desktop feature that starts a program on the operator's
  behalf. The terminal is **not sandboxed**: it can read, change, and delete
  anything the operator's account can, and use the network. Nothing a model
  does reaches it.
- After the operator has confirmed one terminal, script running in the `main`
  webview can type into it. The confirmation guards starting a shell, not
  typing. This is the trade every embedded terminal makes, and the webview's
  other defences (the content security policy, inert rendering of model text,
  no remote content) are what keep that script out. A separate `terminal`
  window, whose webview renders no transcript, tool output, or model text and
  which alone holds the terminal commands, would narrow who can type. It is not
  built here: it is a new window, capability file, and policy entry, which is a
  larger change than this one, and the trade above stands until it is.
- A program that detaches from the terminal or ignores the hang-up may keep
  running after the terminal closes. It is not supervised to the end of its
  descendants, as a confined `run` is. The shell's own process group is hung up
  and then killed. With job control a foreground job of an interactive shell runs
  in a group of its own, which the kill does not reach: it gets the hang-up from
  the shell, as in any terminal, and survives if it ignores it. Ending the whole
  tree needs the platform's way of grouping processes (a job object on Windows, a
  control group on Linux), which is not built. On Unix a descendant that keeps
  the pseudoterminal open also keeps its reader thread, and that thread's
  duplicate of the master side, until it ends, because the reader sees the end of
  the output only when no process holds the slave. Every other worker ends once
  the shell is gone (the writer when its queue is closed or its write fails, the
  waiter at the reap, the sender after the output is complete), and a close or
  shutdown joins them within a bound. The screen closes a terminal when it sees
  its exit event, which is that join; a terminal whose webview has gone has no
  one to do it, and its workers end on their own, with nothing left for a join
  to release.
- Terminal output can hold secrets. It is not recorded, but it is on the screen
  and in the emulator's 1,000 lines of scrollback until the terminal is closed.
- Not supported: mouse reporting (so mouse-driven programs such as `tmux`
  with mouse mode, or `vim` with a mouse), links, a changed window title, a
  scrollbar (the wheel and Shift+Page keys scroll), and a resize that reflows
  history. Wide characters are placed by the text flow, so a font whose wide
  glyph is not two cells wide drifts.
- Verification. The real Rust path ran against a real PowerShell through
  ConPTY on Windows, and against a real shell through a pseudoterminal on
  Ubuntu 24.04 under WSL, with the same eleven tests on both: it started in the
  workspace folder after a confirmation, evaluated a command there, reported
  `exit 7` as `Some(7)`, closed safely twice, refused a fifth terminal, ended
  four at shutdown and then refused a new one without asking, held output the
  screen had not acknowledged to the 1 MiB bound and resumed on acknowledgement,
  ended the shell of a subscriber that went away and freed its place (the shell
  writes down its own process identifier first, and the test then asks the
  system whether that process still exists, which does not depend on the place or
  on the subscriber), started nothing when its folder went away during the
  dialog, and
  refused a declined confirmation, an unknown session, and out-of-range sizes.
  The frontend ran in jsdom and, against the mock backend, in the browser pane,
  where real key events drew a prompt, echoed input, and a response. Not
  observed: a terminal in the running Tauri shell (the `main` window, its
  dialog, and its channel), a Linux desktop session, and WebView2 or WebKitGTK
  rendering of the screen. On Unix, unit tests make a shell ignore the hang-up
  (for a failed start, a close in progress, and a reaping race), so the kill after
  the grace period is exercised there; on Windows only a subscriber that goes
  away exercises it. A first version of that test never answered the pseudoconsole's startup
  query, which left its host stuck and showed that the sender had no bound on
  waiting for the end of the output after the shell ended; decision 6's
  quiet-after-exit rule came from that. The integration tests run in parallel in
  one process, and starting a shell forks: until the child executes its program
  it holds a copy of every descriptor the process has open, and a copy keeps a
  file lock held after its owner closed the file. A CI runner then reported a
  test's settings store as busy while another test started its shell, and the
  failure reproduced in 29 of 120 runs pinned to two cores. The tests now take a
  process-wide gate while a fixture is built and while a shell is started.
  Unit tests with a real shell hold three more rules of decision 7. The gate:
  shutdown cannot pass a start in progress, which the tests establish from the
  lock itself and from a count of shutdowns at the gate, which a shutdown raises
  before it asks for the gate, so the tests wait for that state instead of
  pausing (both fail, by timing out, with the gate taken out), and a shell
  started before shutdown but not yet in the hub is closed by it. The writer: a vanished
  subscriber lets the writer thread end, which the test watches and which fails,
  after 20 seconds, when the input queue is left open. The failed start: the
  failure is injected after the shell started, into a shell that ignores the
  hang-up, and the process is gone when the start returns; on Linux the same
  test fails against the earlier kill-and-return. That Unix check needs no
  `unsafe`; on Windows only the helper's own confirmation is tested. The paths a
  real shell does not take are reached with a stand-in child: one that is still
  there when the grace period ends, one that cannot be asked, a reaping thread
  that cannot start, a reaping wait that fails, and a waiter that cannot ask,
  each counted as above, and shutdown waiting for the count and reporting what is
  left. The sender is run against stand-in channels with its bounds shortened,
  with a source that never stops writing and a screen that never acknowledges,
  and must still report the exit once and finish. A stand-in terminal whose
  sender has finished while its shell lives is not forgotten and is reported by
  shutdown; another, whose shell does not end until the test says so, stays
  listed through a first shutdown, a second shutdown and a close, and the second
  shutdown, which has the short grace period, is the one that kills it. Each of
  these fails with its fix reverted, and so do four more: a wait for room that
  ran out refuses nothing that fits, an unconfirmed failed start keeps its place,
  ending a failed start leaves the master side undropped (a real pseudoterminal
  stands in for it), and shutdown waits for a reaper, which the test knows from a
  count of shutdowns waiting and not from a pause. The marker test runs in `sh`
  on Unix, because its command is Bourne syntax. The close:
  a terminal being closed still counts and is still found (Unix, with a shell that
  ignores the hang-up, ended by the test), and a second close, shutdown's, kills
  that shell and returns only once it has ended. That real-shell test checks the
  property end to end and does not tell the code from one without the wait, since
  the close that kills also joins the threads. A stand-in terminal whose thread
  handles another close has already taken pins the race: its killer says when it
  was used, the test records the end later, and a close that returns before that
  fails, in a hundredth of a second, with the wait after the kill taken out. The reaping: the shell is not reaped
  while a signaller holds the lock, and nothing is signalled after it has been
  (Unix). The waiter: a spawn that fails gives the child back, and one that
  succeeds hands it over. The credit: the tests that wait for room read a count
  of waiting reservations, not a pause, and the bound after the shell's exit is
  a function tested with chosen instants. Panel tests
  in jsdom hold decision 6's paste rules (the end marker is closed after a
  refused later piece, is offered again when it is refused, closes the terminal
  when it never goes through, nothing is sent to close a paste that never
  opened, and a cut never falls inside the end marker).
- A new `main` command set is a change to the policy. The tests that pin the
  command counts and the frontend's calls were updated, and a new test holds the
  five commands to the `main` window.

## References

- [ADR-0072](0072-resize-and-collapse-the-main-window-panels-and-follow-the-transcript-end.md),
  decision 5 and the deferred alternative
- [ADR-0046](0046-isolate-the-desktop-approvals-window.md) and
  [ADR-0059](0059-configure-trusted-settings-in-an-isolated-desktop-settings-window.md),
  the window policy
- [ADR-0049](0049-stream-local-model-replies-and-push-chat-events.md), the
  push channel
- [ADR-0101](0101-make-every-section-divider-movable.md), the one writer of style
- [Desktop interface](../desktop-interface.md) and
  [security coding rules](../security-coding-rules.md)
