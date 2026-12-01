import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setInvoker } from "../src/ipc/client";
import type { TranscriptEntry } from "../src/ipc/types";
import { type MainApp, startMain } from "../src/main/app";
import { joinReplyParts } from "../src/main/transcript";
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

// A reply over one stored message is recorded as consecutive assistant messages (ADR-0131).

function assistantPart(seq: number, text: string): TranscriptEntry {
  return {
    seq,
    timestamp: `2026-01-02T10:00:0${seq}Z`,
    kind: "message",
    role: "assistant",
    source: "provider",
    text,
    call_id: null,
  };
}

const turnStarted = (seq: number): TranscriptEntry => ({
  seq,
  timestamp: "2026-01-02T10:00:00Z",
  kind: "turn_started",
  request_id: "r1",
});

describe("joinReplyParts", () => {
  it("joins consecutive assistant parts into one entry that keeps the first part's place", () => {
    const joined = joinReplyParts([
      userMessage(1, "q"),
      assistantPart(2, "one "),
      assistantPart(3, "two "),
      assistantPart(4, "three"),
    ]);
    expect(joined).toHaveLength(2);
    expect(joined[1]).toMatchObject({ seq: 2, kind: "message", text: "one two three" });
  });

  it("does not join replies that another entry separates", () => {
    const joined = joinReplyParts([
      assistantPart(1, "first"),
      turnStarted(2),
      assistantPart(3, "second"),
    ]);
    expect(joined).toHaveLength(3);
  });

  it("leaves user messages, a lone reply, and an empty list alone", () => {
    const entries = [userMessage(1, "a"), userMessage(2, "b"), assistantPart(3, "only")];
    expect(joinReplyParts(entries)).toEqual(entries);
    expect(joinReplyParts([])).toEqual([]);
  });

  it("does not change its input", () => {
    const entries = [assistantPart(1, "a"), assistantPart(2, "b")];
    joinReplyParts(entries);
    expect(entries.map((entry) => (entry.kind === "message" ? entry.text : ""))).toEqual([
      "a",
      "b",
    ]);
  });
});

describe("a long reply in the conversation", () => {
  const stored = session({ session_id: "s-long", title: "Long" });
  let app: MainApp | null = null;
  let root: HTMLElement;

  beforeEach(() => {
    vi.useFakeTimers();
  });

  afterEach(() => {
    app?.dispose();
    app = null;
    setInvoker(null);
    vi.useRealTimers();
  });

  async function open(): Promise<void> {
    installFakeIpc(
      mainHandlers({
        session_tree: () => tree([{ id: "g1", folder: "C:\\work", sessions: [stored] }]),
        session_transcript: () =>
          page(stored, [
            userMessage(1, "write a lot"),
            assistantPart(2, "alpha "),
            assistantPart(3, "beta "),
            assistantPart(4, "gamma"),
          ]),
      }),
    );
    root = mountRoot();
    app = startMain(root);
    await settle();
    (root.querySelector("[data-session-id]") as HTMLElement).click();
    await settle(20);
  }

  it("shows the parts as one reply card with the whole text", async () => {
    await open();

    const replies = root.querySelectorAll(".transcript .bubble-assistant");
    expect(replies).toHaveLength(1);
    expect(replies[0]?.textContent).toContain("alpha beta gamma");
  });
});
