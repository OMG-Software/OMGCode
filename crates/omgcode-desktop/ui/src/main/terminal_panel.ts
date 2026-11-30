import { button, el, replaceChildren } from "../dom";
import { api } from "../ipc/client";
import { toIpcError } from "../ipc/errors";
import { isTerminalEvent } from "../ipc/types";
import type { PanelTab } from "./panel_tab";
import { PASTE_CHUNK } from "./terminal/keys";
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
export function createTerminalTab(): PanelTab {
  const instances = new Map<string, Instance>();
  const declined = new Map<string, string>();
  let session: string | null = null;
  let visible = false;
  let disposed = false;

  const body = el("div", { class: "terminal-body" });
  const content = el(
    "section",
    { class: "terminal-tab", attrs: { "aria-label": "Terminal" } },
    body,
  );

  function current(): Instance | undefined {
    return session === null ? undefined : instances.get(session);
  }

  /** Sends pending input, one call at a time so the shell sees keystrokes in order. */
  function flush(instance: Instance): void {
    if (
      instance.sending ||
      instance.pending === "" ||
      instance.terminalId === null ||
      instance.state === "exited"
    ) {
      return;
    }
    const data = instance.pending.slice(0, PASTE_CHUNK);
    instance.pending = instance.pending.slice(data.length);
    instance.sending = true;
    api
      .terminalInput(instance.terminalId, data)
      .catch(() => {
        // The shell may have ended meanwhile; the exit event says so. Otherwise say what happened.
        if (!instance.disposed && instance.state !== "exited") {
          instance.notice = TERMINAL_INPUT_REFUSED;
          render();
        }
      })
      .finally(() => {
        instance.sending = false;
        flush(instance);
      });
  }

  function input(instance: Instance, data: string): void {
    if (instance.state === "exited" || instance.disposed) {
      return;
    }
    if (instance.pending.length + data.length > MAX_PENDING) {
      instance.notice = TERMINAL_INPUT_REFUSED;
      return;
    }
    instance.pending += data;
    flush(instance);
  }

  function onEvent(instance: Instance, value: unknown): void {
    if (instance.disposed || !isTerminalEvent(value)) {
      return;
    }
    if (value.kind === "output") {
      const bytes = decodeOutput(value.data);
      if (bytes !== null) {
        instance.view.write(bytes);
      }
      return;
    }
    instance.state = "exited";
    instance.exitCode = value.code;
    instance.pending = "";
    // The shell is over; free its place among the four.
    if (instance.terminalId !== null) {
      api.terminalClose(instance.terminalId).catch(() => undefined);
    }
    render();
  }

  function release(instance: Instance): void {
    instance.disposed = true;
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

  function bar(instance: Instance): HTMLElement {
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
    for (const instance of instances.values()) {
      instance.view.setActive(false);
    }
    const instance = current();
    if (instance === undefined) {
      replaceChildren(body, startPanel());
      return;
    }
    if (instance.state === "starting") {
      replaceChildren(body, el("p", { class: "terminal-empty", text: TERMINAL_WAITING }));
      return;
    }
    replaceChildren(body, bar(instance), instance.view.element);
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
