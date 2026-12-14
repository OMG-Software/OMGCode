import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { setInvoker } from "../src/ipc/client";
import type { TerminalOpened } from "../src/ipc/types";
import { PASTE_CHUNK } from "../src/main/terminal/keys";
import {
  createTerminalTab,
  decodeOutput,
  TERMINAL_DECLINED,
  TERMINAL_INPUT_REFUSED,
  TERMINAL_INTRO,
  TERMINAL_NO_SESSION,
  TERMINAL_PASTE_STUCK,
  TERMINAL_WAITING,
  type TerminalTabOptions,
} from "../src/main/terminal_panel";
import { createMockBackend } from "../src/mock/backend";
import { installFakeIpc, rejection } from "./helpers";

const SESSION = "11111111-1111-4111-8111-111111111111";
const OTHER = "22222222-2222-4222-8222-222222222222";
const TERMINAL = "33333333-3333-4333-8333-333333333333";
const OPENED: TerminalOpened = {
  terminal_id: TERMINAL,
  shell: "powershell.exe",
  folder: "C:\\work\\project",
};
const encoder = new TextEncoder();

type Sink = { onmessage: (value: unknown) => void };

function base64(text: string): string {
  return btoa(String.fromCharCode(...encoder.encode(text)));
}

function output(text: string): unknown {
  return { kind: "output", terminal_id: TERMINAL, data: base64(text) };
}

function deferred<T>(): {
  promise: Promise<T>;
  resolve(value: T): void;
  reject(reason: unknown): void;
} {
  let resolve: (value: T) => void = () => undefined;
  let reject: (reason: unknown) => void = () => undefined;
  const promise = new Promise<T>((done, fail) => {
    resolve = done;
    reject = fail;
  });
  return { promise, resolve, reject };
}

async function until(check: () => boolean, what: string): Promise<void> {
  for (let attempt = 0; attempt < 200; attempt += 1) {
    if (check()) {
      return;
    }
    await new Promise((done) => setTimeout(done, 10));
  }
  throw new Error(`Timed out waiting for ${what}.`);
}

async function settle(): Promise<void> {
  for (let i = 0; i < 8; i += 1) {
    await Promise.resolve();
  }
}

function text(root: Element): string {
  return root.textContent ?? "";
}

function screen(root: Element): string {
  return Array.from(root.querySelectorAll(".term-row"), (row) => row.textContent).join("\n");
}

function startButton(root: Element): HTMLButtonElement {
  const found = Array.from(root.querySelectorAll("button")).find(
    (candidate) => candidate.textContent === "Start terminal",
  );
  if (found === undefined) {
    throw new Error("no Start terminal button");
  }
  return found;
}

function buttonNamed(root: Element, name: string): HTMLButtonElement {
  const found = Array.from(root.querySelectorAll("button")).find(
    (candidate) => candidate.textContent === name,
  );
  if (found === undefined) {
    throw new Error(`no ${name} button`);
  }
  return found;
}

function type(root: Element, key: string, extra: KeyboardEventInit = {}): KeyboardEvent {
  const input = root.querySelector<HTMLTextAreaElement>(".term-input");
  if (input === null) {
    throw new Error("no terminal input");
  }
  const event = new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...extra });
  input.dispatchEvent(event);
  return event;
}

/** A paste event carrying plain text, as the browser delivers one. */
function pasteOf(text: string): Event {
  return Object.assign(new Event("paste", { bubbles: true, cancelable: true }), {
    clipboardData: { getData: () => text },
  });
}

/** A fake transport whose terminal_open can be held, and which keeps the channel. */
function install(options: { open?: () => Promise<TerminalOpened> | TerminalOpened } = {}) {
  let sink: Sink | null = null;
  const inputs: string[] = [];
  const gates: Array<{ resolve: () => void; reject: (reason: unknown) => void }> = [];
  const ipc = installFakeIpc({
    terminal_open: (args) => {
      sink = args.on_event as Sink;
      return options.open === undefined ? OPENED : options.open();
    },
    terminal_input: (args) => {
      inputs.push(args.data as string);
      const gate = deferred<null>();
      gates.push({ resolve: () => gate.resolve(null), reject: gate.reject });
      return gate.promise;
    },
    terminal_resize: () => null,
    terminal_ack: () => null,
    terminal_close: () => null,
  });
  return {
    ipc,
    inputs,
    gates,
    push: (value: unknown) => {
      if (sink === null) {
        throw new Error("no channel yet");
      }
      sink.onmessage(value);
    },
  };
}

async function started(session: string = SESSION, options?: TerminalTabOptions) {
  const world = install();
  const tab = createTerminalTab(options);
  document.body.append(tab.content);
  tab.setSession(session);
  tab.onVisible?.(true);
  startButton(tab.content).click();
  await until(() => text(tab.content).includes("powershell.exe"), "the terminal to start");
  return { ...world, tab };
}

beforeEach(() => {
  document.body.replaceChildren();
});

afterEach(() => {
  setInvoker(null);
  document.body.replaceChildren();
});

describe("the Terminal tab's place in the side panel", () => {
  it("fills the panel's height instead of keeping its own", () => {
    const tab = createTerminalTab();
    expect(tab.fill).toBe(true);
    tab.dispose();
  });
});

describe("terminal tab before a terminal exists", () => {
  it("asks for a session and offers nothing without one", () => {
    const { ipc } = install();
    const tab = createTerminalTab();
    expect(text(tab.content)).toContain(TERMINAL_NO_SESSION);
    expect(tab.content.querySelector("button")).toBeNull();
    expect(tab.content.querySelector("textarea")).toBeNull();
    expect(ipc.calls).toEqual([]);
    expect(tab.id).toBe("terminal");
    expect(tab.label).toBe("Terminal");
  });

  it("says what starting means and starts nothing until asked", () => {
    const { ipc } = install();
    const tab = createTerminalTab();
    tab.setSession(SESSION);
    expect(text(tab.content)).toContain(TERMINAL_INTRO);
    expect(text(tab.content)).toContain("outside the sandbox");
    expect(text(tab.content)).toContain("model cannot type into it");
    expect(startButton(tab.content)).toBeDefined();
    expect(ipc.calls).toEqual([]);
  });
});

describe("terminal tab while starting", () => {
  it("names only the session and a size, waits for the confirmation, then shows the shell", async () => {
    const gate = deferred<TerminalOpened>();
    const { ipc } = install({ open: () => gate.promise });
    const tab = createTerminalTab();
    document.body.append(tab.content);
    tab.setSession(SESSION);
    tab.onVisible?.(true);
    startButton(tab.content).click();
    await settle();
    expect(text(tab.content)).toContain(TERMINAL_WAITING);
    const [call] = ipc.callsTo("terminal_open");
    // No program, no folder, no argument: the webview does not choose them.
    expect(Object.keys(call?.args ?? {}).sort()).toEqual([
      "cols",
      "on_event",
      "rows",
      "session_id",
    ]);
    expect(call?.args.session_id).toBe(SESSION);
    expect(call?.args.cols).toBe(80);
    expect(call?.args.rows).toBe(24);
    gate.resolve(OPENED);
    await until(() => text(tab.content).includes("powershell.exe"), "the shell");
    expect(text(tab.content)).toContain("powershell.exe in C:\\work\\project");
    expect(tab.content.querySelector(".term-input")).not.toBeNull();
    expect(buttonNamed(tab.content, "Close")).toBeDefined();
  });

  it("says nothing happened when the operator does not confirm, and offers to start again", async () => {
    installFakeIpc({
      terminal_open: () => rejection("cancelled", "No change was made."),
    });
    const tab = createTerminalTab();
    tab.setSession(SESSION);
    startButton(tab.content).click();
    await until(() => text(tab.content).includes(TERMINAL_DECLINED), "the declined note");
    expect(startButton(tab.content)).toBeDefined();
    expect(tab.content.querySelector(".term-view")).toBeNull();
  });

  it("shows a refusal from Rust as text", async () => {
    installFakeIpc({
      terminal_open: () =>
        rejection("invalid_request", "4 terminals are open. Close one to start another. <b>x</b>"),
    });
    const tab = createTerminalTab();
    tab.setSession(SESSION);
    startButton(tab.content).click();
    await until(() => text(tab.content).includes("4 terminals are open"), "the refusal");
    expect(tab.content.querySelector("b")).toBeNull();
    expect(text(tab.content)).toContain("<b>x</b>");
  });
});

describe("terminal tab with a running shell", () => {
  it("draws the shell's output as text, never markup", async () => {
    const { tab, push } = await started();
    push(output("PS C:\\work> <img src=x onerror=alert(1)>\x1b]0;title\x07"));
    await until(() => screen(tab.content).includes("PS C:\\work>"), "the output");
    expect(screen(tab.content)).toContain("<img src=x onerror=alert(1)>");
    expect(tab.content.querySelector("img")).toBeNull();
    expect(screen(tab.content)).not.toContain("title");
  });

  it("sends keystrokes in order, one call at a time, joining those that wait", async () => {
    const { tab, inputs, gates, ipc } = await started();
    type(tab.content, "a");
    type(tab.content, "b");
    type(tab.content, "c");
    await settle();
    // The first goes alone; the others wait for it.
    expect(inputs).toEqual(["a"]);
    gates[0]?.resolve();
    await until(() => inputs.length === 2, "the second call");
    expect(inputs).toEqual(["a", "bc"]);
    type(tab.content, "Enter");
    await settle();
    expect(inputs).toEqual(["a", "bc"]);
    gates[1]?.resolve();
    await until(() => inputs.length === 3, "the third call");
    expect(inputs.join("")).toBe("abc\r");
    for (const call of ipc.callsTo("terminal_input")) {
      expect(Object.keys(call.args).sort()).toEqual(["data", "terminal_id"]);
      expect(call.args.terminal_id).toBe(TERMINAL);
    }
  });

  it("sends a key's escape sequence and keeps the default action away from the page", async () => {
    const { tab, inputs } = await started();
    const arrow = type(tab.content, "ArrowUp");
    expect(arrow.defaultPrevented).toBe(true);
    await until(() => inputs.length === 1, "the call");
    expect(inputs).toEqual(["\x1b[A"]);
  });

  it("answers the shell's own queries, as the pseudoterminal waits for them", async () => {
    const { tab, inputs, push } = await started();
    push(output("\x1b[6n"));
    await until(() => inputs.length === 1, "the answer");
    // A cursor position report: Escape, `[`, row, `;`, column, `R`.
    expect(inputs[0]?.startsWith("\x1b[")).toBe(true);
    expect(inputs[0]?.slice(2)).toMatch(/^\d+;\d+R$/);
    expect(tab.content.querySelector(".term-view")).not.toBeNull();
  });

  it("pastes plain text with line breaks as Enter, and never an escape", async () => {
    const { tab, inputs } = await started();
    const area = tab.content.querySelector<HTMLTextAreaElement>(".term-input");
    const paste = Object.assign(new Event("paste", { bubbles: true, cancelable: true }), {
      clipboardData: { getData: () => "echo hi\n\x1b[31mred" },
    });
    area?.dispatchEvent(paste);
    expect(paste.defaultPrevented).toBe(true);
    await until(() => inputs.length === 1, "the paste");
    expect(inputs[0]).toBe("echo hi\r[31mred");
  });

  it("sends text that arrives as an input event, once, as dictation and on-screen keyboards deliver it", async () => {
    const { tab, inputs, gates } = await started();
    const area = tab.content.querySelector<HTMLTextAreaElement>(".term-input");
    const edit = (inputType: string, data: string | null, isComposing = false) =>
      area?.dispatchEvent(new InputEvent("input", { inputType, data, isComposing, bubbles: true }));
    edit("insertText", "hi");
    await until(() => inputs.length === 1, "the text");
    gates[0]?.resolve();
    edit("insertLineBreak", null);
    edit("deleteContentBackward", null);
    // A composition in progress is not sent; its end is, once.
    edit("insertCompositionText", "ni", true);
    area?.dispatchEvent(new CompositionEvent("compositionend", { data: "ni" }));
    await until(() => inputs.length === 2, "the edits");
    expect(inputs).toEqual(["hi", "\r\x7fni"]);
    expect(area?.value).toBe("");
  });

  it("copies a selection on Control+C and interrupts when nothing is selected", async () => {
    const { tab, inputs } = await started();
    const written: string[] = [];
    Object.defineProperty(globalThis.navigator, "clipboard", {
      configurable: true,
      value: { writeText: (value: string) => Promise.resolve(void written.push(value)) },
    });
    // Nothing selected: Control+C is the interrupt.
    type(tab.content, "c", { ctrlKey: true });
    await until(() => inputs.length === 1, "the interrupt");
    expect(inputs[0]).toBe("\x03");
    expect(written).toEqual([]);
    // Control+Shift+C copies a selection inside the screen and sends nothing.
    const rows = tab.content.querySelector(".term-rows");
    if (rows === null) {
      throw new Error("no rows");
    }
    rows.firstElementChild?.append("selected text");
    const range = document.createRange();
    range.selectNodeContents(rows.firstElementChild as Node);
    globalThis.getSelection()?.removeAllRanges();
    globalThis.getSelection()?.addRange(range);
    const copy = type(tab.content, "C", { ctrlKey: true, shiftKey: true });
    expect(copy.defaultPrevented).toBe(true);
    await until(() => written.length === 1, "the copy");
    expect(written[0]).toContain("selected text");
    expect(inputs).toHaveLength(1);
    globalThis.getSelection()?.removeAllRanges();
  });

  it("does not take the keyboard when the shell ends or input is refused", async () => {
    const { tab, inputs, gates, push } = await started();
    // The operator is typing in the message box, not in the terminal.
    const composer = document.createElement("textarea");
    document.body.append(composer);
    composer.focus();
    expect(document.activeElement).toBe(composer);
    type(tab.content, "a");
    await until(() => inputs.length === 1, "the call");
    composer.focus();
    gates[0]?.reject({ code: "invalid_request", message: "full" });
    await until(() => text(tab.content).includes(TERMINAL_INPUT_REFUSED), "the notice");
    expect(document.activeElement).toBe(composer);
    push({ kind: "exited", terminal_id: TERMINAL, code: 0 });
    await until(() => text(tab.content).includes("The shell ended"), "the exit");
    expect(document.activeElement).toBe(composer);
    // Selecting the tab is the operator's act, and does take it.
    tab.onVisible?.(false);
    tab.onVisible?.(true);
    expect(document.activeElement).toBe(tab.content.querySelector(".term-input"));
  });

  it("says the shell ended, ends input, frees the place, and offers a new terminal", async () => {
    const { tab, inputs, push, ipc } = await started();
    push({ kind: "exited", terminal_id: TERMINAL, code: 3 });
    await until(() => text(tab.content).includes("The shell ended with code 3."), "the exit");
    expect(buttonNamed(tab.content, "New terminal")).toBeDefined();
    await until(() => ipc.callsTo("terminal_close").length === 1, "the close");
    expect(ipc.callsTo("terminal_close")[0]?.args).toEqual({ terminal_id: TERMINAL });
    type(tab.content, "a");
    await settle();
    expect(inputs).toEqual([]);
  });

  it("closes a terminal and goes back to offering one", async () => {
    const { tab, ipc } = await started();
    buttonNamed(tab.content, "Close").click();
    await until(() => ipc.callsTo("terminal_close").length === 1, "the close");
    expect(ipc.callsTo("terminal_close")[0]?.args).toEqual({ terminal_id: TERMINAL });
    expect(startButton(tab.content)).toBeDefined();
    expect(tab.content.querySelector(".term-view")).toBeNull();
  });

  it("keeps each session's terminal, and shows it again when its session returns", async () => {
    const { tab, push } = await started();
    push(output("kept output"));
    await until(() => screen(tab.content).includes("kept output"), "the output");
    tab.setSession(OTHER);
    expect(text(tab.content)).toContain(TERMINAL_INTRO);
    expect(tab.content.querySelector(".term-view")).toBeNull();
    tab.setSession(SESSION);
    await until(() => screen(tab.content).includes("kept output"), "the terminal again");
    expect(tab.content.querySelector(".term-view")).not.toBeNull();
  });

  it("keeps the screen when the tab is hidden and shown", async () => {
    const { tab, push } = await started();
    push(output("before"));
    await until(() => screen(tab.content).includes("before"), "the output");
    tab.onVisible?.(false);
    push(output(" while hidden"));
    await settle();
    tab.onVisible?.(true);
    await until(() => screen(tab.content).includes("before while hidden"), "the screen");
    expect(screen(tab.content)).toContain("before while hidden");
  });

  it("says so when the shell does not take some input", async () => {
    const { tab, inputs, gates } = await started();
    type(tab.content, "a");
    await until(() => inputs.length === 1, "the call");
    gates[0]?.reject({ code: "invalid_request", message: "full" });
    await until(() => text(tab.content).includes(TERMINAL_INPUT_REFUSED), "the notice");
    expect(tab.content.querySelector(".terminal-status")?.textContent).toBe(TERMINAL_INPUT_REFUSED);
  });

  it("ignores events that are not well formed", async () => {
    const { tab, push } = await started();
    for (const value of [
      null,
      "text",
      42,
      {},
      { kind: "output", terminal_id: TERMINAL },
      { kind: "output", terminal_id: 1, data: "aGk=" },
      { kind: "exited", terminal_id: TERMINAL, code: "3" },
      { kind: "exited", terminal_id: TERMINAL, code: 1.5 },
      { kind: "other", terminal_id: TERMINAL },
      { kind: "output", terminal_id: TERMINAL, data: "!!not base64!!" },
    ]) {
      push(value);
    }
    await settle();
    expect(text(tab.content)).not.toContain("The shell ended");
    expect(tab.content.querySelector(".term-view")).not.toBeNull();
  });

  it("never ends a piece inside a surrogate pair when it splits a long paste", async () => {
    const { tab, inputs, gates } = await started();
    const area = tab.content.querySelector<HTMLTextAreaElement>(".term-input");
    // The boundary of the first piece falls between the two halves of an emoji.
    const text = `${"a".repeat(PASTE_CHUNK - 1)}\u{1f600}b`;
    area?.dispatchEvent(pasteOf(text));
    await until(() => inputs.length === 1, "the first piece");
    gates[0]?.resolve();
    await until(() => inputs.length === 2, "the second piece");
    for (const piece of inputs) {
      const first = piece.charCodeAt(0);
      const last = piece.charCodeAt(piece.length - 1);
      expect(last >= 0xd800 && last <= 0xdbff, "ends in a high surrogate").toBe(false);
      expect(first >= 0xdc00 && first <= 0xdfff, "starts with a low surrogate").toBe(false);
    }
    expect(inputs.join("")).toBe(text);
  });

  it("drops what was queued behind a refused piece, and types again afterwards", async () => {
    const { tab, inputs, gates } = await started();
    type(tab.content, "a");
    await until(() => inputs.length === 1, "the first call");
    type(tab.content, "b");
    type(tab.content, "c");
    gates[0]?.reject({ code: "invalid_request", message: "full" });
    await until(() => text(tab.content).includes(TERMINAL_INPUT_REFUSED), "the notice");
    await settle();
    // The shell never receives "bc" as if it were the whole of what was typed.
    expect(inputs).toEqual(["a"]);
    type(tab.content, "d");
    await until(() => inputs.length === 2, "typing again");
    expect(inputs[1]).toBe("d");
  });

  it("sends nothing that was queued after the operator closed the terminal", async () => {
    const { tab, inputs, gates, ipc } = await started();
    type(tab.content, "a");
    await until(() => inputs.length === 1, "the call in flight");
    type(tab.content, "b");
    buttonNamed(tab.content, "Close").click();
    await until(() => ipc.callsTo("terminal_close").length === 1, "the close");
    gates[0]?.resolve();
    await settle();
    await settle();
    expect(inputs).toEqual(["a"]);
  });

  it("refuses a paste that does not fit whole, at once, and sends none of it", async () => {
    const { tab, inputs } = await started();
    const area = tab.content.querySelector<HTMLTextAreaElement>(".term-input");
    area?.dispatchEvent(pasteOf("x".repeat(300 * 1024)));
    // The refusal shows without another event, and no piece of the paste was sent.
    expect(text(tab.content)).toContain(TERMINAL_INPUT_REFUSED);
    await settle();
    expect(inputs).toEqual([]);
    // A paste that fits still goes.
    area?.dispatchEvent(pasteOf("ok"));
    await until(() => inputs.length === 1, "the small paste");
    expect(inputs[0]).toBe("ok");
  });

  it("closes the bracket a cut-short paste opened, so the shell is not left inside it", async () => {
    const { tab, inputs, gates, ipc, push } = await started();
    // The program asked for bracketed paste, so a paste is wrapped in start and end markers.
    push(output("\x1b[?2004h"));
    await until(() => ipc.callsTo("terminal_ack").length >= 1, "the mode to be parsed");
    const area = tab.content.querySelector<HTMLTextAreaElement>(".term-input");
    area?.dispatchEvent(pasteOf("x".repeat(PASTE_CHUNK * 2)));
    await until(() => inputs.length === 1, "the first piece");
    expect(inputs[0]?.startsWith("\x1b[200~")).toBe(true);
    gates[0]?.resolve();
    await until(() => inputs.length === 2, "the second piece");
    // Rust accepted the start of the paste, and now refuses a later piece while the shell lives.
    gates[1]?.reject({ code: "invalid_request", message: "full" });
    await until(() => inputs.length === 3, "the closing marker");
    expect(inputs[2]).toBe("\x1b[201~");
    expect(text(tab.content)).toContain(TERMINAL_INPUT_REFUSED);
    // Nothing else of the paste follows, and typing works again afterwards.
    gates[2]?.resolve();
    await settle();
    expect(inputs).toHaveLength(3);
    type(tab.content, "d");
    await until(() => inputs.length === 4, "typing again");
    expect(inputs[3]).toBe("d");
  });

  it("offers a refused end marker again and takes no typing until it is accepted", async () => {
    const { tab, inputs, gates, ipc, push } = await started(SESSION, { markerRetryMs: 20 });
    push(output("\x1b[?2004h"));
    await until(() => ipc.callsTo("terminal_ack").length >= 1, "the mode to be parsed");
    const area = tab.content.querySelector<HTMLTextAreaElement>(".term-input");
    area?.dispatchEvent(pasteOf("x".repeat(PASTE_CHUNK * 2)));
    await until(() => inputs.length === 1, "the first piece");
    gates[0]?.resolve();
    await until(() => inputs.length === 2, "the second piece");
    // The second piece is refused, and then so is the marker that closes the paste.
    gates[1]?.reject({ code: "invalid_request", message: "full" });
    await until(() => inputs.length === 3, "the closing marker");
    expect(inputs[2]).toBe("\x1b[201~");
    gates[2]?.reject({ code: "invalid_request", message: "full" });
    // The shell is still inside the paste, so what is typed now would be taken as pasted text.
    await settle();
    type(tab.content, "d");
    await until(() => inputs.length === 4, "the marker offered again");
    expect(inputs[3]).toBe("\x1b[201~");
    expect(inputs).not.toContain("d");
    gates[3]?.resolve();
    await settle();
    // Accepted: the shell is out of the paste and typing goes through again.
    type(tab.content, "e");
    await until(() => inputs.length === 5, "typing after the marker");
    expect(inputs[4]).toBe("e");
  });

  it("closes a terminal that never takes the end of a paste, and says why", async () => {
    const attempts = 3;
    const { tab, inputs, gates, ipc, push } = await started(SESSION, {
      markerRetryMs: 5,
      markerAttempts: attempts,
    });
    push(output("\x1b[?2004h"));
    await until(() => ipc.callsTo("terminal_ack").length >= 1, "the mode to be parsed");
    const area = tab.content.querySelector<HTMLTextAreaElement>(".term-input");
    area?.dispatchEvent(pasteOf("x".repeat(PASTE_CHUNK * 2)));
    await until(() => inputs.length === 1, "the first piece");
    gates[0]?.resolve();
    await until(() => inputs.length === 2, "the second piece");
    // The piece is refused, then every offer of the marker. The piece counts as one refusal, so
    // the refusal of the last allowed offer is the one past the limit, and closes the terminal.
    gates[1]?.reject({ code: "invalid_request", message: "full" });
    for (let offer = 0; offer < attempts; offer += 1) {
      await until(() => inputs.length === 3 + offer, `offer ${offer + 1} of the marker`);
      expect(inputs[2 + offer]).toBe("\x1b[201~");
      gates[2 + offer]?.reject({ code: "invalid_request", message: "full" });
    }
    await until(() => ipc.callsTo("terminal_close").length === 1, "the terminal to be closed");
    await until(() => text(tab.content).includes(TERMINAL_PASTE_STUCK), "the reason");
    expect(inputs).toHaveLength(2 + attempts);
    expect(startButton(tab.content)).toBeTruthy();
  });

  it("sends nothing to close a paste that never opened", async () => {
    const { tab, inputs, gates, ipc, push } = await started();
    push(output("\x1b[?2004h"));
    await until(() => ipc.callsTo("terminal_ack").length >= 1, "the mode to be parsed");
    const area = tab.content.querySelector<HTMLTextAreaElement>(".term-input");
    area?.dispatchEvent(pasteOf("x".repeat(PASTE_CHUNK * 2)));
    await until(() => inputs.length === 1, "the first piece");
    // The very first piece is refused, so the shell never saw the start marker.
    gates[0]?.reject({ code: "invalid_request", message: "full" });
    await until(() => text(tab.content).includes(TERMINAL_INPUT_REFUSED), "the notice");
    await settle();
    expect(inputs).toHaveLength(1);
  });

  it("never cuts inside the end marker of a bracketed paste", async () => {
    const { tab, inputs, gates, ipc, push } = await started();
    push(output("\x1b[?2004h"));
    await until(() => ipc.callsTo("terminal_ack").length >= 1, "the mode to be parsed");
    const area = tab.content.querySelector<HTMLTextAreaElement>(".term-input");
    // With both markers the prepared paste is three units longer than a piece, so a plain cut
    // would leave three units of the end marker for the next piece.
    const body = "x".repeat(PASTE_CHUNK - 9);
    area?.dispatchEvent(pasteOf(body));
    await until(() => inputs.length === 1, "the first piece");
    gates[0]?.resolve();
    await until(() => inputs.length === 2, "the second piece");
    expect(inputs[1]).toBe("\x1b[201~");
    expect(inputs.join("")).toBe(`\x1b[200~${body}\x1b[201~`);
  });

  it("keeps a paste marker whole when typing was queued behind the paste", async () => {
    const { tab, inputs, gates, ipc, push } = await started();
    push(output("\x1b[?2004h"));
    await until(() => ipc.callsTo("terminal_ack").length >= 1, "the mode to be parsed");
    const area = tab.content.querySelector<HTMLTextAreaElement>(".term-input");
    // A call is pending, so what follows is queued behind it and sent together.
    type(tab.content, "a");
    await until(() => inputs.length === 1, "the first call");
    const body = "x".repeat(PASTE_CHUNK - 9);
    area?.dispatchEvent(pasteOf(body));
    type(tab.content, "d");
    gates[0]?.resolve();
    await until(() => inputs.length === 2, "the first piece of the paste");
    // The queued text is the paste and then a letter, so it does not end with the end marker, yet
    // a cut at the piece size would fall inside that marker.
    expect(inputs[1]).toBe(`\x1b[200~${body}`);
    gates[1]?.resolve();
    await until(() => inputs.length === 3, "the rest");
    expect(inputs[2]).toBe("\x1b[201~d");
  });

  it("keeps the keyboard in the screen when only its status changes", async () => {
    const { tab, inputs, gates, push } = await started();
    const area = tab.content.querySelector<HTMLTextAreaElement>(".term-input");
    area?.focus();
    expect(document.activeElement).toBe(area);
    type(tab.content, "a");
    await until(() => inputs.length === 1, "the call");
    gates[0]?.reject({ code: "invalid_request", message: "full" });
    await until(() => text(tab.content).includes(TERMINAL_INPUT_REFUSED), "the notice");
    // The same element, never taken out of the page, so it still holds the keyboard.
    expect(tab.content.querySelector(".term-input")).toBe(area);
    expect(document.activeElement).toBe(area);
    push({ kind: "exited", terminal_id: TERMINAL, code: 0 });
    await until(() => text(tab.content).includes("The shell ended"), "the exit");
    expect(document.activeElement).toBe(area);
  });

  it("tells Rust how much output the screen has parsed, joining what accumulates", async () => {
    const { tab, ipc, push } = await started();
    expect(tab.content.querySelector(".term-view")).not.toBeNull();
    push(output("hello"));
    push(output(" world"));
    const total = () =>
      ipc.callsTo("terminal_ack").reduce((sum, call) => sum + (call.args.bytes as number), 0);
    await until(() => total() === 11, "the acknowledgements");
    for (const call of ipc.callsTo("terminal_ack")) {
      expect(Object.keys(call.args).sort()).toEqual(["bytes", "terminal_id"]);
      expect(call.args.terminal_id).toBe(TERMINAL);
    }
  });

  it("closes every terminal when the window goes", async () => {
    const { tab, ipc } = await started();
    tab.dispose();
    await until(() => ipc.callsTo("terminal_close").length === 1, "the close");
    expect(ipc.callsTo("terminal_close")[0]?.args).toEqual({ terminal_id: TERMINAL });
  });
});

describe("the mock terminals", () => {
  it("never reuse an identifier after one closes, and take acknowledgements", async () => {
    const { invoke } = createMockBackend();
    const open = async (): Promise<string> => {
      const opened = (await invoke("terminal_open", {
        session_id: "00000000-0000-4000-8000-000000000001",
        cols: 80,
        rows: 24,
        on_event: { onmessage: () => undefined },
      })) as TerminalOpened;
      return opened.terminal_id;
    };
    const a = await open();
    const b = await open();
    await invoke("terminal_close", { terminal_id: a });
    const c = await open();
    // Counting the open ones would have given the third the second's identifier.
    expect(new Set([a, b, c]).size).toBe(3);
    await invoke("terminal_ack", { terminal_id: b, bytes: 5 });
  });
});

describe("terminal output decoding", () => {
  it("decodes base64 to bytes", () => {
    expect(Array.from(decodeOutput("aGk=") ?? [])).toEqual([104, 105]);
    expect(Array.from(decodeOutput("") ?? [1])).toEqual([]);
  });

  it("refuses text that is not base64, and text that is too long", () => {
    expect(decodeOutput("%%%")).toBeNull();
    expect(decodeOutput("a".repeat(128 * 1024 + 1))).toBeNull();
  });
});
