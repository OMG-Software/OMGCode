import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { TranscriptEntry } from "../src/ipc/types";
import { type MainApp, startMain } from "../src/main/app";
import {
  backdrop,
  CAPTURE_PADDING,
  CaptureError,
  captureScale,
  graphemes,
  MAX_CANVAS_AREA,
  MAX_CANVAS_SIDE,
  MAX_TEXT_RUNS,
  paintElement,
  wrappedPieces,
} from "../src/main/capture";
import { COPY_FEEDBACK_MS } from "../src/main/clipboard";
import { renderMarkdown } from "../src/main/markdown";
import { plainText } from "../src/main/plain_text";
import { toolCallMarkdown, toolCallText } from "../src/main/tool_call_text";
import {
  createLiveEntry,
  entryContexts,
  renderEntry,
  renderToolGroup,
  replyLabel,
} from "../src/main/transcript";
import mainCss from "../src/styles/main.css?raw";
import {
  installFakeIpc,
  mainHandlers,
  mountRoot,
  page,
  session,
  settle,
  tree,
  userMessage,
} from "./helpers";

const RLO = String.fromCharCode(0x202e);
const at = "2026-01-02T10:00:00Z";

function reply(seq: number, text: string): TranscriptEntry {
  return {
    seq,
    timestamp: at,
    kind: "message",
    role: "assistant",
    source: "chat",
    text,
    call_id: null,
  };
}

function manifest(seq: number, model: string): TranscriptEntry {
  return {
    seq,
    timestamp: at,
    kind: "request_manifest",
    request_id: `r${seq}`,
    model,
    prompt_version: "v1",
    tools: [],
  };
}

function turnStarted(seq: number): TranscriptEntry {
  return { seq, timestamp: at, kind: "turn_started", request_id: `t${seq}` };
}

/** The accessible name of an icon button, which is also its tooltip. */
function nameOf(button: Element): string | null {
  return button.getAttribute("aria-label");
}

function actionButton(node: Element, label: string): HTMLButtonElement {
  const found = Array.from(node.querySelectorAll<HTMLButtonElement>(".reply-action")).find(
    (b) => nameOf(b) === label,
  );
  if (found === undefined) {
    throw new Error(`no ${label} button`);
  }
  return found;
}

function stubClipboard(clipboard: Partial<Clipboard>): void {
  Object.defineProperty(navigator, "clipboard", { value: clipboard, configurable: true });
}

function md(source: string): HTMLElement {
  const node = renderMarkdown(source);
  if (node === null) {
    throw new Error("expected Markdown");
  }
  return node;
}

afterEach(() => {
  Reflect.deleteProperty(Range.prototype, "getClientRects");
  vi.useRealTimers();
  vi.restoreAllMocks();
  Reflect.deleteProperty(navigator, "clipboard");
  Reflect.deleteProperty(globalThis, "ClipboardItem");
});

describe("model labels", () => {
  it("labels each reply with its turn's model and clears it at the next turn", () => {
    const entries = [
      turnStarted(1),
      manifest(2, "qwen2.5-coder"),
      reply(3, "first"),
      manifest(4, "gemma-4"),
      reply(5, "after a tool round"),
      turnStarted(6),
      reply(7, "no manifest in this turn"),
    ];
    const contexts = entryContexts(entries);
    expect(contexts.map((c) => c.model)).toEqual([
      null,
      "qwen2.5-coder",
      "qwen2.5-coder",
      "gemma-4",
      "gemma-4",
      null,
      null,
    ]);
    const labels = entries.map(
      (entry, i) => renderEntry(entry, contexts[i]).querySelector(".entry-label")?.textContent,
    );
    expect(labels[2]).toBe("qwen2.5-coder");
    expect(labels[4]).toBe("gemma-4");
    expect(labels[6]).toBe("Assistant");
  });

  it("falls back to Assistant for an empty id and keeps a hostile id as marked text", () => {
    expect(replyLabel(null)).toBe("Assistant");
    expect(replyLabel("  ")).toBe("Assistant");
    const node = renderEntry(reply(1, "x"), { model: `<img src=x>${RLO}gpj` });
    const label = node.querySelector(".entry-label");
    expect(label?.textContent).toBe("<img src=x>[U+202E]gpj");
    expect(label?.getAttribute("title")).toBe("<img src=x>[U+202E]gpj");
    expect(node.querySelector("img")).toBeNull();
  });

  it("names the live entry after the model, or Assistant when it is not known", () => {
    expect(createLiveEntry("llama3").element.textContent).toContain(
      "llama3 (generating, not saved yet)",
    );
    expect(createLiveEntry().element.textContent).toContain(
      "Assistant (generating, not saved yet)",
    );
  });

  it("shows the model on a reply loaded in the window", async () => {
    vi.useFakeTimers();
    const s = session({ session_id: "s-model", title: "Model" });
    installFakeIpc(
      mainHandlers({
        session_tree: () => tree([{ id: "g1", folder: "C:\\work\\one", sessions: [s] }]),
        session_transcript: () =>
          page(s, [
            turnStarted(1),
            manifest(2, "lfm2.5:latest"),
            userMessage(3, "hi"),
            reply(4, "ok"),
          ]),
      }),
    );
    const root = mountRoot();
    const app: MainApp = startMain(root);
    await settle();
    (root.querySelector('[data-session-id="s-model"]') as HTMLElement).click();
    await settle();
    expect(root.querySelector(".bubble-assistant .entry-label")?.textContent).toBe("lfm2.5:latest");
    expect(root.querySelector(".bubble-user .entry-label")?.textContent).toBe("You");
    app.dispose();
  });
});

describe("reply actions", () => {
  const SOURCE =
    "Run `server.py`:\n\n```bash\npython3 server.py\n```\n\n- **one**\n- [docs](https://x.example)";

  it("appear on assistant replies, outside the image", () => {
    const node = renderEntry(reply(1, SOURCE), { model: "m" });
    const row = node.querySelector(".reply-actions");
    expect(row?.getAttribute("data-capture")).toBe("skip");
    const buttons = Array.from(node.querySelectorAll<HTMLButtonElement>(".reply-action"));
    expect(buttons.map(nameOf)).toEqual(["Copy Markdown", "Copy text", "Copy image"]);
    // Icon buttons: no visible text, an icon, and the name in a tooltip.
    for (const button of buttons) {
      expect(button.textContent).toBe("");
      expect(button.querySelector("svg.icon")).not.toBeNull();
      expect(button.title).toBe(nameOf(button));
      expect(button.classList.contains("icon-button")).toBe(true);
    }
    // The reply's row is named for replies; a prompt and a tool call have their own (below).
    expect(row?.getAttribute("aria-label")).toBe("Reply actions");
    // It sits in the header, left of the time (ADR-0137).
    expect(row?.parentElement?.className).toBe("entry-head");
    expect(row?.nextElementSibling?.className).toBe("entry-time");
    // A reply that is still generating has no recorded text to copy.
    expect(createLiveEntry("m").element.querySelector(".reply-actions")).toBeNull();
  });

  it("copies the Markdown source, with overrides as their visible markers", async () => {
    const writes: string[] = [];
    stubClipboard({ writeText: async (value: string) => void writes.push(value) });
    const source = `${SOURCE}\n\n${RLO}txt`;
    const button = actionButton(renderEntry(reply(1, source)), "Copy Markdown");
    button.click();
    await vi.waitFor(() => expect(nameOf(button)).toBe("Copied"));
    expect(writes).toEqual([source.replace(RLO, "[U+202E]")]);
  });

  it("copies the reply as text without Markdown symbols", async () => {
    const writes: string[] = [];
    stubClipboard({ writeText: async (value: string) => void writes.push(value) });
    const button = actionButton(renderEntry(reply(1, SOURCE)), "Copy text");
    button.click();
    await vi.waitFor(() => expect(nameOf(button)).toBe("Copied"));
    expect(writes).toEqual([
      "Run server.py:\n\npython3 server.py\n\n• one\n• docs (https://x.example)",
    ]);
  });

  it("copies a reply over the Markdown limit as its plain text", async () => {
    const writes: string[] = [];
    stubClipboard({ writeText: async (value: string) => void writes.push(value) });
    const long = `**${"a".repeat(100_001)}**`;
    actionButton(renderEntry(reply(1, long)), "Copy text").click();
    await vi.waitFor(() => expect(writes).toEqual([long]));
  });

  it("reports a refused write and restores the label", async () => {
    vi.useFakeTimers();
    stubClipboard({ writeText: () => Promise.reject(new Error("denied")) });
    const button = actionButton(renderEntry(reply(1, "x")), "Copy Markdown");
    button.click();
    await vi.waitFor(() => expect(nameOf(button)).toBe("Copy failed"));
    expect(button.title).toBe("Copy failed");
    vi.advanceTimersByTime(COPY_FEEDBACK_MS);
    expect(nameOf(button)).toBe("Copy Markdown");
    expect(button.title).toBe("Copy Markdown");
  });
});

describe("plain text", () => {
  it("keeps list numbers, indents nested items, and separates blocks", () => {
    const text = plainText(
      md("# Title\n\n3. three\n4. four\n   - inner\n\n> quoted\n\n---\n\nend ~~old~~ *new*"),
    );
    expect(text).toBe("Title\n\n3. three\n4. four\n   • inner\n\nquoted\n\nend old new");
  });

  it("separates table cells with tabs and keeps code exactly", () => {
    const text = plainText(md("| a | b |\n| - | - |\n| 1 | 2 |\n\n```\n  x\n\ty\n```"));
    expect(text).toBe("a\tb\n1\t2\n\n  x\n\ty");
  });

  it("separates blocks inside a list item and leaves blank lines unindented", () => {
    const text = plainText(md("1. run\n\n   ```\n   a\n\n   b\n   ```"));
    expect(text).toBe("1. run\n\n   a\n\n   b");
    expect(text.split("\n").some((line) => line !== "" && line.trim() === "")).toBe(false);
  });

  it("separates every block in an item, not only the second", () => {
    const text = plainText(md("1. a\n\n   b\n\n   ```\n   c\n   ```\n\n   d"));
    expect(text).toBe("1. a\n\n   b\n\n   c\n\n   d");
  });

  it("keeps paragraphs in an item apart and a nested list on the next line", () => {
    expect(plainText(md("- one\n\n  two\n  - inner"))).toBe("• one\n\n  two\n  • inner");
  });

  it("describes an image as the reply shows it", () => {
    expect(plainText(md("![cat](c.png)"))).toBe("[image: cat] (c.png)");
  });
});

/** A 2D context that records the calls the painter makes. */
function recordingContext(): { context: CanvasRenderingContext2D; calls: string[] } {
  const calls: string[] = [];
  const state = { fillStyle: "", strokeStyle: "", font: "", lineWidth: 1, textBaseline: "" };
  const record =
    (name: string) =>
    (...args: unknown[]): void => {
      calls.push(`${name}(${args.map(String).join(",")})${name === "fill" ? state.fillStyle : ""}`);
    };
  const context = {
    ...state,
    fillRect: record("fillRect"),
    fillText: record("fillText"),
    beginPath: record("beginPath"),
    rect: record("rect"),
    moveTo: record("moveTo"),
    arcTo: record("arcTo"),
    closePath: record("closePath"),
    fill: () => calls.push(`fill ${context.fillStyle}`),
    stroke: () => calls.push(`stroke ${context.strokeStyle}`),
    save: record("save"),
    restore: record("restore"),
    clip: record("clip"),
    setLineDash: record("setLineDash"),
    scale: record("scale"),
    measureText: () => ({ fontBoundingBoxAscent: 10 }),
  };
  return { context: context as unknown as CanvasRenderingContext2D, calls };
}

function placeAt(node: Element, left: number, top: number, width: number, height: number): void {
  Object.defineProperty(node, "getBoundingClientRect", {
    value: () => ({ left, top, width, height, right: left + width, bottom: top + height }),
    configurable: true,
  });
}

/** Lays out text ranges on one line, eight pixels per code unit, from x = 100, y = 50. */
function stubRangeRects(): void {
  // jsdom does not lay out text, so Range has no getClientRects to spy on.
  Object.defineProperty(Range.prototype, "getClientRects", {
    configurable: true,
    value(this: Range) {
      const width = (this.endOffset - this.startOffset) * 8;
      return [{ left: 100 + this.startOffset * 8, top: 50, width, height: 16 }];
    },
  });
}

describe("image painting", () => {
  beforeEach(() => {
    stubRangeRects();
  });

  it("paints backgrounds and text relative to the origin, without buttons", () => {
    const root = document.createElement("article");
    root.style.backgroundColor = "rgb(22, 24, 27)";
    root.append(document.createTextNode("Hi there"));
    const skipped = document.createElement("div");
    skipped.setAttribute("data-capture", "skip");
    skipped.append("hidden row");
    const control = document.createElement("button");
    control.append("Copy");
    root.append(skipped, control);
    document.body.append(root);
    placeAt(root, 90, 40, 200, 30);

    const { context, calls } = recordingContext();
    paintElement(
      context,
      root,
      { x: 90 - CAPTURE_PADDING, y: 40 - CAPTURE_PADDING },
      {
        runs: 100,
      },
    );
    expect(calls).toContain("fill rgb(22, 24, 27)");
    expect(calls).toContain(
      `fillText(Hi,${100 - 90 + CAPTURE_PADDING},${50 - 40 + CAPTURE_PADDING + 10})`,
    );
    expect(calls).toContain(
      `fillText(there,${124 - 90 + CAPTURE_PADDING},${50 - 40 + CAPTURE_PADDING + 10})`,
    );
    expect(calls.some((c) => c.includes("hidden") || c.includes("Copy"))).toBe(false);
    root.remove();
  });

  it("paints each line of a wrapped inline element, not its bounding box", () => {
    const root = document.createElement("p");
    const code = document.createElement("code");
    code.style.display = "inline";
    code.style.backgroundColor = "rgb(38, 42, 47)";
    code.append("wrapped code");
    root.append("before ", code, " after");
    document.body.append(root);
    placeAt(root, 0, 0, 300, 40);
    placeAt(code, 10, 0, 280, 40);
    Object.defineProperty(code, "getClientRects", {
      value: () => [
        { left: 200, top: 0, width: 90, height: 20 },
        { left: 10, top: 20, width: 60, height: 20 },
      ],
      configurable: true,
    });
    const { context, calls } = recordingContext();
    paintElement(context, root, { x: 0, y: 0 }, { runs: 100 });
    const rects = calls.filter((c) => c.startsWith("rect("));
    expect(rects).toContain("rect(200,0,90,20)");
    expect(rects).toContain("rect(10,20,60,20)");
    expect(rects).not.toContain("rect(10,0,280,40)");
    expect(calls.filter((c) => c === "fill rgb(38, 42, 47)")).toHaveLength(2);
    root.remove();
  });

  it("draws list markers, which have no node of their own", () => {
    const root = md("3. a\n4. b\n   - c");
    document.body.append(root);
    const { context, calls } = recordingContext();
    paintElement(context, root, { x: 0, y: 0 }, { runs: 100 });
    const markers = calls
      .filter((c) => /^fillText\((\d+\.|•|◦),/.test(c))
      .map((c) => c.split(",")[0]);
    expect(markers).toEqual(["fillText(3.", "fillText(4.", "fillText(◦"]);
    root.remove();
  });

  it("strikes through text nested inside a line-through element", () => {
    const root = document.createElement("p");
    const del = document.createElement("del");
    del.style.textDecorationLine = "line-through";
    const strong = document.createElement("strong");
    strong.append("x");
    del.append(strong);
    root.append(del, " y");
    document.body.append(root);
    // The nested element's own computed style has no line-through, as in a browser.
    expect(getComputedStyle(strong).textDecorationLine).not.toContain("line-through");
    const { context, calls } = recordingContext();
    paintElement(context, root, { x: 0, y: 0 }, { runs: 100 });
    const strikes = calls.filter((c) => c.startsWith("fillRect(") && c.endsWith(",1)"));
    // One line through "x", none through "y", which is outside the deletion.
    expect(strikes).toEqual(["fillRect(100,58.8,8,1)"]);
    root.remove();
  });

  it("places each user-perceived character of a wrapped word as one glyph", () => {
    const accented = `e${String.fromCharCode(0x301)}`;
    const thumb = String.fromCodePoint(0x1f44d, 0x1f3fd);
    const segmenter = new Intl.Segmenter(undefined, { granularity: "grapheme" });
    expect(graphemes(`${accented}${thumb}x`, segmenter)).toEqual([accented, thumb, "x"]);

    // A range over the whole word reports two line boxes, so the word is placed in pieces.
    Object.defineProperty(Range.prototype, "getClientRects", {
      configurable: true,
      value(this: Range) {
        const length = this.endOffset - this.startOffset;
        const rect = { left: 100 + this.startOffset * 8, top: 50, width: length * 8, height: 16 };
        return length > 4 ? [rect, { ...rect, top: 66 }] : [rect];
      },
    });
    const root = document.createElement("p");
    root.append(`${accented}${thumb}x`);
    document.body.append(root);
    const { context, calls } = recordingContext();
    paintElement(context, root, { x: 0, y: 0 }, { runs: 100 });
    const glyphs = calls
      .filter((c) => c.startsWith("fillText("))
      .map((c) => c.slice("fillText(".length).split(",")[0]);
    expect(glyphs).toEqual([accented, thumb, "x"]);
    root.remove();
  });

  it("keeps each line's part of a wrapped word whole without Intl.Segmenter", () => {
    // A Hangul syllable written as two jamo, and a family emoji joined by zero-width joiners.
    const hangul = String.fromCharCode(0x1100, 0x1161);
    const family = String.fromCodePoint(0x1f468, 0x200d, 0x1f469);
    const word = `ab${hangul}cd${family}`;
    // The browser breaks the line after the syllable, at offset 4, never inside a cluster.
    // The code point at offset 0 reports no box, so the run takes the next one.
    Object.defineProperty(Range.prototype, "getClientRects", {
      configurable: true,
      value(this: Range) {
        if (this.startOffset === 0) {
          return [];
        }
        const line = this.startOffset < 4 ? 0 : 1;
        const column = line === 0 ? this.startOffset : this.startOffset - 4;
        return [{ left: 100 + column * 8, top: 50 + line * 16, width: 8, height: 16 }];
      },
    });
    const node = document.createTextNode(word);
    const pieces = wrappedPieces(node, 0, word, document.createRange(), null);
    expect(pieces.map((piece) => piece.text)).toEqual([`ab${hangul}`, `cd${family}`]);
    expect(pieces.map((piece) => [piece.rect.left, piece.rect.top])).toEqual([
      [108, 50],
      [100, 66],
    ]);
  });

  it("strikes through every line of a wrapped word without Intl.Segmenter", async () => {
    // The painter picks its segmenter when the module loads, so load it again without one.
    const original = Intl.Segmenter;
    Reflect.defineProperty(Intl, "Segmenter", { value: undefined, configurable: true });
    vi.resetModules();
    try {
      const { paintElement: paintWithoutSegmenter } = await import("../src/main/capture");
      // "abcdef" wraps after "abc": the whole word reports two line boxes, and each code point
      // its own eight-pixel box on its line.
      Object.defineProperty(Range.prototype, "getClientRects", {
        configurable: true,
        value(this: Range) {
          const length = this.endOffset - this.startOffset;
          if (length > 1) {
            return [
              { left: 100, top: 50, width: 24, height: 16 },
              { left: 100, top: 66, width: 24, height: 16 },
            ];
          }
          const line = this.startOffset < 3 ? 0 : 1;
          const column = this.startOffset - line * 3;
          return [{ left: 100 + column * 8, top: 50 + line * 16, width: 8, height: 16 }];
        },
      });
      const root = document.createElement("p");
      const del = document.createElement("del");
      del.style.textDecorationLine = "line-through";
      del.append("abcdef");
      root.append(del);
      document.body.append(root);
      const { context, calls } = recordingContext();
      paintWithoutSegmenter(context, root, { x: 0, y: 0 }, { runs: 100 });
      const texts = calls
        .filter((c) => c.startsWith("fillText("))
        .map((c) => c.slice("fillText(".length).split(",")[0]);
      expect(texts).toEqual(["abc", "def"]);
      const strikes = calls
        .filter((c) => c.startsWith("fillRect(") && c.endsWith(",1)"))
        .map((c) => c.slice("fillRect(".length, -1).split(",").map(Number))
        .map(([x, y, width]) => [x, Math.round(y ?? 0), width]);
      // Each line's line-through spans its whole part of the word, not its first character.
      expect(strikes).toEqual([
        [100, 59, 24],
        [100, 75, 24],
      ]);
      root.remove();
    } finally {
      Reflect.defineProperty(Intl, "Segmenter", { value: original, configurable: true });
      vi.resetModules();
    }
  });

  it("pads the image with the colour behind the entry", () => {
    const pane = document.createElement("section");
    pane.style.backgroundColor = "rgb(1, 2, 3)";
    const wrapper = document.createElement("div");
    const entry = document.createElement("article");
    wrapper.append(entry);
    pane.append(wrapper);
    document.body.append(pane);
    expect(backdrop(entry)).toBe("rgb(1, 2, 3)");
    pane.style.backgroundColor = "";
    // Nothing behind it paints a background, so the padding stays transparent.
    expect(backdrop(entry)).toBeNull();
    pane.remove();
  });

  it("lets a wide code block wrap while it is captured", () => {
    const rules = mainCss.replace(/\s+/g, " ");
    expect(rules).toContain(".capturing .md-code pre { overflow: visible; }");
    expect(rules).toContain(
      ".capturing .md-code pre code { white-space: pre-wrap; overflow-wrap: anywhere; }",
    );
  });

  it("refuses an entry with more text runs than the budget", () => {
    const root = document.createElement("div");
    root.append(document.createTextNode("a b c d"));
    document.body.append(root);
    const { context } = recordingContext();
    expect(() => paintElement(context, root, { x: 0, y: 0 }, { runs: 3 })).toThrow(CaptureError);
    expect(MAX_TEXT_RUNS).toBeGreaterThan(1000);
    root.remove();
  });

  it("reduces the scale to fit the canvas bounds and refuses an entry far too large", () => {
    expect(captureScale(400, 300, 2)).toBe(2);
    expect(captureScale(400, 300, 3)).toBe(2);
    expect(captureScale(400, 300, 0.5)).toBe(1);
    const tall = captureScale(700, 6000, 2);
    expect(6000 * tall).toBeLessThanOrEqual(MAX_CANVAS_SIDE);
    expect(700 * 6000 * tall * tall).toBeLessThanOrEqual(MAX_CANVAS_AREA + 1);
    expect(() => captureScale(700, 40_000, 2)).toThrow(CaptureError);
  });
});

describe("copy image", () => {
  it("paints the entry and writes one PNG to the clipboard", async () => {
    stubRangeRects();
    const { context, calls } = recordingContext();
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(
      context as unknown as ReturnType<HTMLCanvasElement["getContext"]>,
    );
    const png = new Blob(["png"], { type: "image/png" });
    vi.spyOn(HTMLCanvasElement.prototype, "toBlob").mockImplementation((callback) => {
      callback(png);
    });
    const items: Array<Record<string, Promise<Blob>>> = [];
    class FakeItem {
      constructor(readonly parts: Record<string, Promise<Blob>>) {
        items.push(parts);
      }
    }
    Object.defineProperty(globalThis, "ClipboardItem", { value: FakeItem, configurable: true });
    stubClipboard({ write: async () => undefined, writeText: async () => undefined });

    const node = renderEntry(reply(1, "Hello"), { model: "m" });
    document.body.append(node);
    placeAt(node, 0, 0, 300, 80);
    const button = actionButton(node, "Copy image");
    button.click();
    await vi.waitFor(() => expect(nameOf(button)).toBe("Copied"));
    expect(items).toHaveLength(1);
    expect(Object.keys(items[0] ?? {})).toEqual(["image/png"]);
    await expect(items[0]?.["image/png"]).resolves.toBe(png);
    expect(calls.some((c) => c.startsWith("fillText(Hello"))).toBe(true);
    expect(calls.some((c) => c.includes("Copy"))).toBe(false);
    expect(node.classList.contains("capturing")).toBe(false);
    node.remove();
  });

  it("reports a failure when the entry has no area or no image clipboard exists", async () => {
    stubClipboard({ writeText: async () => undefined });
    const node = renderEntry(reply(1, "Hello"));
    const button = actionButton(node, "Copy image");
    button.click();
    await vi.waitFor(() => expect(nameOf(button)).toBe("Copy failed"));
  });
});

describe("prompt and tool call actions", () => {
  type Request = Extract<TranscriptEntry, { kind: "tool_requested" }>;
  type Result = Extract<TranscriptEntry, { kind: "tool_completed" }>;
  type Output = Extract<TranscriptEntry, { kind: "message" }>;

  const REQUEST: Request = {
    seq: 2,
    timestamp: at,
    kind: "tool_requested",
    request_id: "r",
    call_id: "c",
    tool: "workspace_read_file",
    arguments: '{"path":"src/lib.rs"}',
  };
  const RESULT: Result = {
    seq: 3,
    timestamp: at,
    kind: "tool_completed",
    request_id: "r",
    call_id: "c",
    outcome: "succeeded",
    code: null,
    output_bytes: 13,
  };
  const OUTPUT: Output = {
    seq: 4,
    timestamp: at,
    kind: "message",
    role: "tool",
    source: "tool",
    text: "fn main() {}\n",
    call_id: "c",
  };
  const PARTS = { request: REQUEST, result: RESULT, output: OUTPUT };

  function callCard(): HTMLElement {
    const group = renderToolGroup([REQUEST, RESULT, OUTPUT]);
    return group.querySelector(".tool-call") as HTMLElement;
  }

  const NAMES = ["Copy Markdown", "Copy text", "Copy image"];

  it("puts the three actions on your prompt, outside the image", () => {
    const node = renderEntry(userMessage(2, "hi"));
    const row = node.querySelector(".reply-actions");
    expect(row?.getAttribute("aria-label")).toBe("Prompt actions");
    expect(row?.getAttribute("data-capture")).toBe("skip");
    const buttons = Array.from(node.querySelectorAll<HTMLButtonElement>(".reply-action"));
    expect(buttons.map(nameOf)).toEqual(NAMES);
    for (const button of buttons) {
      expect(button.textContent).toBe("");
      expect(button.querySelector("svg.icon")).not.toBeNull();
      expect(button.title).toBe(nameOf(button));
    }
    // The row sits in the header, left of the time, and the text ends the card (ADR-0137).
    expect(row?.parentElement?.className).toBe("entry-head");
    expect(row?.nextElementSibling?.className).toBe("entry-time");
    expect(node.lastElementChild?.className).toBe("bubble-text");
  });

  // jsdom has no pointer, so the hover rule is checked as text; focus is checked computed.
  it("shows a card's header actions only while it is hovered or holds focus", () => {
    const style = document.createElement("style");
    style.textContent = mainCss.replace(/@import[^;]*;/g, "");
    document.head.append(style);
    const transcript = document.createElement("div");
    transcript.className = "transcript";
    document.body.append(transcript);
    try {
      for (const node of [renderEntry(userMessage(2, "hi")), renderEntry(reply(3, "ok"))]) {
        transcript.append(node);
        const row = node.querySelector(".entry-head > .reply-actions") as HTMLElement;
        expect(getComputedStyle(row).opacity).toBe("0");
        // Hidden by opacity only, so every button stays in the tab order.
        const first = row.querySelector("button") as HTMLButtonElement;
        first.focus();
        expect(document.activeElement).toBe(first);
        expect(getComputedStyle(row).opacity).toBe("1");
        first.blur();
      }
    } finally {
      transcript.remove();
      style.remove();
    }
    const rules = mainCss.replace(/\s+/g, " ");
    expect(rules).toContain(
      ".bubble:hover .entry-head > .reply-actions, .bubble:focus-within .entry-head > .reply-actions { opacity: 1; }",
    );
    expect(rules).toMatch(
      /@media \(hover: none\) \{ \.entry-head > \.reply-actions \{ opacity: 1; \} \}/,
    );
  });

  it("copies your prompt as typed, with overrides as their visible markers", async () => {
    const writes: string[] = [];
    stubClipboard({ writeText: async (value: string) => void writes.push(value) });
    const text = `line one\nline two ${RLO}x`;
    const node = renderEntry(userMessage(1, text));
    for (const name of ["Copy Markdown", "Copy text"]) {
      const button = actionButton(node, name);
      button.click();
      await vi.waitFor(() => expect(nameOf(button)).toBe("Copied"));
    }
    // A prompt is not rendered as Markdown, so both copies are the text shown.
    const shown = text.replace(RLO, "[U+202E]");
    expect(writes).toEqual([shown, shown]);
  });

  it("reports a refused write on a prompt and restores the label", async () => {
    vi.useFakeTimers();
    stubClipboard({ writeText: () => Promise.reject(new Error("denied")) });
    const button = actionButton(renderEntry(userMessage(1, "x")), "Copy text");
    button.click();
    await vi.waitFor(() => expect(nameOf(button)).toBe("Copy failed"));
    vi.advanceTimersByTime(COPY_FEEDBACK_MS);
    expect(nameOf(button)).toBe("Copy text");
  });

  it("puts the three actions at the end of a tool call card, not in its summary", () => {
    const card = callCard();
    const row = card.querySelector(":scope > .reply-actions");
    expect(row?.getAttribute("aria-label")).toBe("Tool call actions");
    expect(row?.getAttribute("data-capture")).toBe("skip");
    expect(Array.from(row?.querySelectorAll("button") ?? []).map(nameOf)).toEqual(NAMES);
    expect(card.lastElementChild).toBe(row);
    expect(card.querySelector("summary button, summary .reply-actions")).toBeNull();
  });

  it("gives each call its own row and the outer card none", () => {
    const group = renderToolGroup([
      REQUEST,
      RESULT,
      OUTPUT,
      { ...REQUEST, seq: 5, call_id: "d" },
      { ...RESULT, seq: 6, call_id: "d" },
      { ...OUTPUT, seq: 7, call_id: "d" },
    ]);
    expect(group.querySelectorAll(".tool-call > .reply-actions")).toHaveLength(2);
    expect(group.querySelectorAll(".reply-actions")).toHaveLength(2);
    expect(group.querySelector(":scope > summary .reply-actions")).toBeNull();
  });

  it("gives a request shown alone the same actions", () => {
    const node = renderEntry(REQUEST);
    expect(Array.from(node.querySelectorAll(".reply-action")).map(nameOf)).toEqual(NAMES);
  });

  it("copies a tool call as Markdown and as text", async () => {
    const writes: string[] = [];
    stubClipboard({ writeText: async (value: string) => void writes.push(value) });
    const card = callCard();
    for (const name of ["Copy Markdown", "Copy text"]) {
      const button = actionButton(card, name);
      button.click();
      await vi.waitFor(() => expect(nameOf(button)).toBe("Copied"));
    }
    expect(writes).toEqual([toolCallMarkdown(PARTS), toolCallText(PARTS)]);
    expect(writes[0]).toContain("### Tool call: workspace_read_file");
    expect(writes[0]).toContain("fn main() {}");
    expect(writes[1]).toContain('workspace_read_file\n{"path":"src/lib.rs"}');
  });

  it("copies hostile call text as inert text with overrides made visible", async () => {
    const writes: string[] = [];
    stubClipboard({ writeText: async (value: string) => void writes.push(value) });
    const hostile = `<img src=x onerror=alert(1)> ${RLO}gpj`;
    const group = renderToolGroup([REQUEST, RESULT, { ...OUTPUT, text: hostile }]);
    const card = group.querySelector(".tool-call") as HTMLElement;
    const button = actionButton(card, "Copy text");
    button.click();
    await vi.waitFor(() => expect(nameOf(button)).toBe("Copied"));
    expect(writes[0]).toContain("<img src=x onerror=alert(1)> [U+202E]gpj");
    expect(writes[0]).not.toContain(RLO);
    expect(card.querySelector("img")).toBeNull();
  });

  it("copies a call whose request is on an earlier page from what is loaded", async () => {
    const writes: string[] = [];
    stubClipboard({ writeText: async (value: string) => void writes.push(value) });
    const card = renderToolGroup([RESULT, OUTPUT]).querySelector(".tool-call") as HTMLElement;
    const button = actionButton(card, "Copy Markdown");
    button.click();
    await vi.waitFor(() => expect(nameOf(button)).toBe("Copied"));
    expect(writes).toEqual([toolCallMarkdown({ result: RESULT, output: OUTPUT })]);
    expect(writes[0]).toMatch(/^### Tool call\n/);
  });

  // Each card must paint every word listed. For a call, the tool name is in its summary and
  // `main()` is only in its output, so the image is shown to hold the output as well.
  for (const [what, make, painted] of [
    ["your prompt", () => renderEntry(userMessage(1, "Hello")), ["Hello"]],
    ["a tool call", callCard, ["workspace_read_file", "main()"]],
  ] as const) {
    it(`paints ${what} into one PNG without its buttons`, async () => {
      stubRangeRects();
      const { context, calls } = recordingContext();
      vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(
        context as unknown as ReturnType<HTMLCanvasElement["getContext"]>,
      );
      const png = new Blob(["png"], { type: "image/png" });
      vi.spyOn(HTMLCanvasElement.prototype, "toBlob").mockImplementation((callback) => {
        callback(png);
      });
      const items: Array<Record<string, Promise<Blob>>> = [];
      class FakeItem {
        constructor(readonly parts: Record<string, Promise<Blob>>) {
          items.push(parts);
        }
      }
      Object.defineProperty(globalThis, "ClipboardItem", { value: FakeItem, configurable: true });
      stubClipboard({ write: async () => undefined, writeText: async () => undefined });

      const node = make();
      if (node instanceof HTMLDetailsElement) {
        node.open = true;
      }
      document.body.append(node);
      placeAt(node, 0, 0, 300, 80);
      const button = actionButton(node, "Copy image");
      button.click();
      await vi.waitFor(() => expect(nameOf(button)).toBe("Copied"));
      expect(items).toHaveLength(1);
      await expect(items[0]?.["image/png"]).resolves.toBe(png);
      for (const word of painted) {
        expect(
          calls.some((c) => c.startsWith(`fillText(${word},`)),
          `${word} is painted`,
        ).toBe(true);
      }
      expect(calls.some((c) => c.includes("Copy"))).toBe(false);
      expect(node.classList.contains("capturing")).toBe(false);
      node.remove();
    });
  }

  /**
   * A call's output is in a block that scrolls, and the painter clips such a block to its own box
   * before it paints the text inside. Calling `fillText` is not enough: a block with an empty or
   * wrong box would clip every glyph. So the clip is recorded and the text's coordinates checked
   * against it.
   */
  describe("a call's output in the image", () => {
    function paintCall(blockBox: [number, number, number, number]): string[] {
      stubRangeRects();
      const card = callCard() as HTMLDetailsElement;
      card.open = true;
      document.body.append(card);
      const block = card.querySelector(".tool-output") as HTMLElement;
      // The stylesheet is not loaded here, so give the block the overflow it has on screen.
      block.style.overflow = "auto";
      placeAt(card, 90, 0, 400, 200);
      placeAt(block, ...blockBox);
      const { context, calls } = recordingContext();
      paintElement(context, card, { x: 90, y: 0 }, { runs: 1000 });
      card.remove();
      return calls;
    }

    it("is painted inside the clip of its block", () => {
      // The block is x 0 to 300 and y 40 to 100 in the image; the stub puts text at y 50.
      const calls = paintCall([90, 40, 300, 60]);
      const clip = calls.indexOf("rect(0,40,300,60)");
      expect(clip, "the block is clipped to its own box").toBeGreaterThan(-1);
      expect(calls[clip + 1]).toBe("clip()");
      const text = calls.findIndex((c, i) => i > clip && c.startsWith("fillText(main(),"));
      expect(text, "the output is painted after the clip starts").toBeGreaterThan(clip);
      const end = calls.findIndex((c, i) => i > clip && c === "restore()");
      expect(text).toBeLessThan(end);
      const match = /^fillText\(main\(\),([\d.]+),([\d.]+)\)$/.exec(calls[text] ?? "");
      const x = Number(match?.[1]);
      const y = Number(match?.[2]);
      expect(x).toBeGreaterThanOrEqual(0);
      expect(x).toBeLessThanOrEqual(300);
      expect(y).toBeGreaterThanOrEqual(40);
      expect(y).toBeLessThanOrEqual(100);
    });
  });
});
