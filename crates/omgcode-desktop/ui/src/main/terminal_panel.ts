import { button, el, replaceChildren } from "../dom";
import { api } from "../ipc/client";
import { toIpcError } from "../ipc/errors";
import { isTerminalEvent } from "../ipc/types";
import type { PanelTab } from "./panel_tab";
import { PASTE_CHUNK, PASTE_END, PASTE_START, splitPoint } from "./terminal/keys";
import { createTerminalView, type TerminalView } from "./terminal/view";

/** What the tab says while no session is open. */
export const TERMINAL_NO_SESSION = "Open a session to use a terminal in its workspace folder.";
/** What the tab says before a terminal is started, which is also what starting it means. */
export const TERMINAL_INTRO =
  "Start your shell in this session's workspace folder. It runs as you, outside the sandbox that model commands use, and the model cannot type into it. You confirm each start in a system dialog.";
/** What the tab says while the operator's confirmation is awaited. */
export const TERMINAL_WAITING = "Waiting for your confirmation in the system dialog.";
/** What the tab says when the operator did not confirm. */
export const TERMINAL_DECLINED = "No terminal was started.";
/** What the tab says when input could not be sent. */
export const TERMINAL_INPUT_REFUSED = "The terminal did not accept some input.";
/** What the tab says when it closed a terminal that would not take the end of a paste. */
export const TERMINAL_PASTE_STUCK =
  "The terminal was closed because it would not take the end of a paste, which left its shell inside the paste.";

/** How long to wait before offering the end of a cut-short paste again, in milliseconds. */
const MARKER_RETRY_MS = 100;
/** How many times a refused end marker is offered before the terminal is closed. About 5 seconds. */
const MARKER_ATTEMPTS = 50;

/** Timings a test can shorten. The tab takes none in use. */
export interface TerminalTabOptions {
  markerRetryMs?: number;
  markerAttempts?: number;
}

/** Most base64 characters in one output event that is accepted. Rust sends at most 44 KiB. */
const MAX_OUTPUT_CHARS = 128 * 1024;
/** Most input kept for a terminal that is slow to answer, in UTF-16 units. */
const MAX_PENDING = 256 * 1024;

/** One session's terminal: its screen, and what the shell has done. */
interface Instance {
  sessionId: string;
  view: TerminalView;
  terminalId: string | null;
  state: "starting" | "running" | "exited";
  shell: string;
  folder: string;
  exitCode: number | null;
  /** Input not yet sent. Sent one call at a time, so keystrokes arrive in order. */
  pending: string;
  sending: boolean;
  /**
   * Whether the shell has been given the start of a bracketed paste and not its end, judged from
   * what Rust accepted. `sentTail` is the last few characters accepted, so a marker that was
   * split between two pieces is still found.
   */
  inPaste: boolean;
  sentTail: string;
  /**
   * A paste was cut short, so the shell is owed the end marker, which is queued. Later input is
   * refused until Rust accepts the marker, or the shell would take it as pasted text.
   */
  owesPasteEnd: boolean;
  /** Times Rust has refused input while the shell was inside a paste. */
  pasteRefusals: number;
  /** The timer that offers the end marker again, while one runs. Input waits for it. */
  retry: ReturnType<typeof setTimeout> | null;
  /** Output bytes the screen has parsed and Rust has not yet been told of. */
  unacked: number;
  ackSending: boolean;
  notice: string;
  disposed: boolean;
}

/**
 * Decodes the base64 of an output event, or `null` for text that is not base64 or is too long.
 * The result is raw terminal output: untrusted bytes for the emulator, never markup.
 */
export function decodeOutput(data: string): Uint8Array | null {
  if (data.length > MAX_OUTPUT_CHARS) {
    return null;
  }
  try {
    const raw = atob(data);
    const bytes = new Uint8Array(raw.length);
    for (let index = 0; index < raw.length; index += 1) {
      bytes[index] = raw.charCodeAt(index);
    }
    return bytes;
  } catch {
    return null;
  }
}

/**
 * The Terminal tab (ADR-0124). Each session can have one terminal, which runs the operator's
 * shell in the session's workspace folder: Rust chooses the program and the folder and the
 * operator confirms each start in a native dialog, so this tab names neither. A terminal keeps
 * running while its tab is hidden or another session is open, and the screen is drawn only while
 * it is visible.
 *
 * The tab is not a `panelTab`: those clear when hidden, which would end a shell's screen.
 */
export function createTerminalTab(options?: TerminalTabOptions): PanelTab {
  const markerRetryMs = options?.markerRetryMs ?? MARKER_RETRY_MS;
  const markerAttempts = options?.markerAttempts ?? MARKER_ATTEMPTS;
  const instances = new Map<string, Instance>();
  const declined = new Map<string, string>();
  let session: string | null = null;
  let visible = false;
  let disposed = false;
  /** The terminal now in the page, and its status bar, which can be replaced alone. */
  let shown: { instance: Instance; bar: HTMLElement } | null = null;

  const body = el("div", { class: "terminal-body" });
  const content = el(
    "section",
    { class: "terminal-tab", attrs: { "aria-label": "Terminal" } },
    body,
  );

  function current(): Instance | undefined {
    return session === null ? undefined : instances.get(session);
  }

  /**
   * Sends pending input, one call at a time so the shell sees keystrokes in order. A piece ends
   * between two characters, never inside a surrogate pair, which Rust could not read.
   */
  function flush(instance: Instance): void {
    if (
      instance.sending ||
      instance.disposed ||
      instance.pending === "" ||
      instance.retry !== null ||
      instance.terminalId === null ||
      instance.state === "exited"
    ) {
      return;
    }
    let cut = splitPoint(instance.pending, 0, PASTE_CHUNK);
    // The end of a bracketed paste travels whole in the last piece, so a refusal can never leave
    // the shell with half of it.
    const markerAt = instance.pending.length - PASTE_END.length;
    if (instance.pending.endsWith(PASTE_END) && cut > markerAt && cut < instance.pending.length) {
      cut = markerAt;
    }
    const data = instance.pending.slice(0, cut);
    instance.pending = instance.pending.slice(data.length);
    instance.sending = true;
    api
      .terminalInput(instance.terminalId, data)
      .then(
        () => trackPaste(instance, data),
        () => refuse(instance),
      )
      .finally(() => {
        instance.sending = false;
        flush(instance);
      });
  }

  /** Follows whether what Rust accepted has opened a bracketed paste without closing it. */
  function trackPaste(instance: Instance, piece: string): void {
    const seen = instance.sentTail + piece;
    const opened = seen.lastIndexOf(PASTE_START);
    const closed = seen.lastIndexOf(PASTE_END);
    if (opened > closed) {
      instance.inPaste = true;
    } else if (closed > opened) {
      instance.inPaste = false;
      instance.owesPasteEnd = false;
      instance.pasteRefusals = 0;
    }
    instance.sentTail = seen.slice(-(PASTE_START.length - 1));
  }

  /**
   * Rust refused a piece. What was queued behind it is dropped, because sending the rest would
   * give the shell a different command from the one the operator typed or pasted. Rust can refuse
   * while the shell lives, when its input queue is full, so a paste that was cut short has already
   * opened a bracket: the end marker is queued to close it, or the shell would take whatever is
   * typed next as pasted text. It goes through the same ordered path as any input, and the marker
   * can be refused too, so the paste stays open until Rust accepts the marker: it is offered again
   * after a short wait, later input is refused meanwhile, and a terminal that never takes it is
   * closed. The shell may also have ended; the exit event says so.
   */
  function refuse(instance: Instance): void {
    instance.pending = "";
    if (instance.disposed || instance.state === "exited") {
      return;
    }
    instance.notice = TERMINAL_INPUT_REFUSED;
    if (instance.inPaste) {
      instance.pasteRefusals += 1;
      if (instance.pasteRefusals > markerAttempts) {
        // The shell is inside a paste and cannot be told it ended. A new shell is the only way
        // out, and the operator is told why.
        declined.set(instance.sessionId, TERMINAL_PASTE_STUCK);
        close(instance);
        return;
      }
      instance.owesPasteEnd = true;
      instance.pending = PASTE_END;
      instance.retry = setTimeout(() => {
        instance.retry = null;
        flush(instance);
      }, markerRetryMs);
    }
    render();
  }

  /**
   * Queues input whole, or refuses it whole: a paste cut short would lose the end of a bracketed
   * paste, and the shell would take what the operator typed next as part of it. A refusal shows at
   * once.
   */
  function input(instance: Instance, data: string): void {
    if (instance.state === "exited" || instance.disposed) {
      return;
    }
    if (instance.owesPasteEnd || instance.pending.length + data.length > MAX_PENDING) {
      instance.notice = TERMINAL_INPUT_REFUSED;
      render();
      return;
    }
    instance.pending += data;
    flush(instance);
  }

  /**
   * Tells Rust how much output the screen has parsed, so it may send more: it stops reading the
   * shell at 1 MiB sent and not acknowledged. One call at a time, joining what accumulates.
   */
  function flushAck(instance: Instance): void {
    if (
      instance.ackSending ||
      instance.disposed ||
      instance.unacked === 0 ||
      instance.terminalId === null
    ) {
      return;
    }
    const bytes = instance.unacked;
    instance.unacked = 0;
    instance.ackSending = true;
    api
      .terminalAck(instance.terminalId, bytes)
      .catch(() => undefined)
      .finally(() => {
        instance.ackSending = false;
        flushAck(instance);
      });
  }

  function onEvent(instance: Instance, value: unknown): void {
    if (instance.disposed || !isTerminalEvent(value)) {
      return;
    }
    if (value.kind === "output") {
      const bytes = decodeOutput(value.data);
      if (bytes !== null) {
        // Acknowledge once the screen has parsed it, not when it arrived: that is what keeps a
        // screen that falls behind from being sent more.
        instance.view.write(bytes, () => {
          instance.unacked += bytes.length;
          flushAck(instance);
        });
      }
      return;
    }
    instance.state = "exited";
    instance.exitCode = value.code;
    instance.pending = "";
    clearRetry(instance);
    // The shell is over; free its place among the four.
    if (instance.terminalId !== null) {
      api.terminalClose(instance.terminalId).catch(() => undefined);
    }
    render();
  }

  function clearRetry(instance: Instance): void {
    if (instance.retry !== null) {
      clearTimeout(instance.retry);
      instance.retry = null;
    }
  }

  function release(instance: Instance): void {
    instance.disposed = true;
    // Nothing queued reaches the shell after the operator closed the view, even by a call that
    // was already in flight and now finishes.
    instance.pending = "";
    clearRetry(instance);
    instance.view.dispose();
    instances.delete(instance.sessionId);
  }

  async function start(): Promise<void> {
    const sessionId = session;
    if (sessionId === null || instances.has(sessionId)) {
      return;
    }
    declined.delete(sessionId);
    const instance: Instance = {
      sessionId,
      view: createTerminalView({
        onData: (data) => input(instance, data),
        onResize: (cols, rows) => {
          if (instance.terminalId !== null && instance.state === "running") {
            api.terminalResize(instance.terminalId, cols, rows).catch(() => undefined);
          }
        },
      }),
      terminalId: null,
      state: "starting",
      shell: "",
      folder: "",
      exitCode: null,
      pending: "",
      sending: false,
      inPaste: false,
      sentTail: "",
      owesPasteEnd: false,
      pasteRefusals: 0,
      retry: null,
      unacked: 0,
      ackSending: false,
      notice: "",
      disposed: false,
    };
    instances.set(sessionId, instance);
    render();
    try {
      const size = instance.view.size();
      const opened = await api.terminalOpen(sessionId, size.cols, size.rows, (value) =>
        onEvent(instance, value),
      );
      if (instance.disposed) {
        api.terminalClose(opened.terminal_id).catch(() => undefined);
        return;
      }
      instance.terminalId = opened.terminal_id;
      instance.shell = opened.shell;
      instance.folder = opened.folder;
      if (instance.state === "exited") {
        // The shell ended before this call returned.
        api.terminalClose(opened.terminal_id).catch(() => undefined);
      } else {
        instance.state = "running";
        flush(instance);
        // Output that came before the terminal's identifier was known is already parsed.
        flushAck(instance);
      }
    } catch (reason) {
      if (!instance.disposed) {
        release(instance);
        const error = toIpcError(reason);
        declined.set(sessionId, error.code === "cancelled" ? TERMINAL_DECLINED : error.message);
      }
    }
    // The operator started this and answered the dialog, so the keyboard goes to the new shell,
    // unless they have since opened another session.
    render(session === sessionId);
  }

  function close(instance: Instance): void {
    const id = instance.terminalId;
    release(instance);
    if (id !== null) {
      api.terminalClose(id).catch(() => undefined);
    }
    render();
  }

  function restart(instance: Instance): void {
    close(instance);
    void start();
  }

  function startPanel(): HTMLElement {
    const reason = session === null ? undefined : declined.get(session);
    return el(
      "div",
      { class: "terminal-start" },
      el("p", {
        class: "terminal-empty",
        text: session === null ? TERMINAL_NO_SESSION : TERMINAL_INTRO,
      }),
      session === null ? null : button("Start terminal", () => void start(), { class: "primary" }),
      reason === undefined
        ? null
        : el("p", { class: "terminal-notice", attrs: { role: "alert" }, text: reason }),
    );
  }

  function statusBar(instance: Instance): HTMLElement {
    const status =
      instance.state === "exited"
        ? `The shell ended${instance.exitCode === null ? "" : ` with code ${instance.exitCode}`}.`
        : instance.notice;
    return el(
      "div",
      { class: "terminal-bar" },
      el("span", {
        class: "terminal-where",
        text: instance.shell === "" ? "" : `${instance.shell} in ${instance.folder}`,
      }),
      status === ""
        ? null
        : el("span", { class: "terminal-status", attrs: { role: "status" }, text: status }),
      instance.state === "exited"
        ? button("New terminal", () => restart(instance))
        : button("Close", () => close(instance)),
    );
  }

  /**
   * Draws the current session's state. The keyboard moves to the terminal only when `focus` is
   * set, which the operator's own act sets (selecting the tab, or starting a terminal). A shell
   * that ends, or input that is refused, redraws without taking the keyboard from wherever the
   * operator is typing.
   */
  function render(focus = false): void {
    if (disposed) {
      return;
    }
    const instance = current();
    // The screen stays where it is when only the status bar changed. Taking it out of the page
    // and putting it back would drop its keyboard focus, so a terminal that ended, or a notice,
    // could leave the operator typing into nothing.
    if (
      instance !== undefined &&
      shown !== null &&
      shown.instance === instance &&
      shown.bar.parentElement === body &&
      instance.view.element.parentElement === body
    ) {
      const bar = statusBar(instance);
      shown.bar.replaceWith(bar);
      shown.bar = bar;
      if (visible && focus) {
        instance.view.focus();
      }
      return;
    }
    shown = null;
    for (const other of instances.values()) {
      other.view.setActive(false);
    }
    if (instance === undefined) {
      replaceChildren(body, startPanel());
      return;
    }
    if (instance.state === "starting") {
      replaceChildren(body, el("p", { class: "terminal-empty", text: TERMINAL_WAITING }));
      return;
    }
    const bar = statusBar(instance);
    replaceChildren(body, bar, instance.view.element);
    shown = { instance, bar };
    if (visible) {
      instance.view.setActive(true);
      if (focus) {
        instance.view.focus();
      }
    }
  }

  render();
  return {
    id: "terminal",
    label: "Terminal",
    icon: "terminal",
    content,
    onVisible(now) {
      visible = now;
      const instance = current();
      if (instance !== undefined && instance.state !== "starting") {
        instance.view.setActive(now);
        if (now) {
          instance.view.focus();
        }
      }
    },
    setSession(next) {
      if (next === session) {
        return;
      }
      session = next;
      render();
    },
    refresh() {
      // A terminal reads nothing from a session, so there is nothing to read again.
    },
    dispose() {
      disposed = true;
      for (const instance of [...instances.values()]) {
        const id = instance.terminalId;
        release(instance);
        if (id !== null) {
          api.terminalClose(id).catch(() => undefined);
        }
      }
    },
  };
}
