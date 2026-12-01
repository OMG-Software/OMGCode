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
  rejection,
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

describe("a stored reply at a page boundary", () => {
  const stored = session({ session_id: "s-paged", title: "Paged" });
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

  /** One entry a page: a user message, or a reply part at each seq in `replySeqs`. */
  async function open(replySeqs: number[], last: number, failOnceAt?: number): Promise<void> {
    let failed = false;
    installFakeIpc(
      mainHandlers({
        session_tree: () => tree([{ id: "g1", folder: "C:\\work", sessions: [stored] }]),
        session_transcript: (args) => {
          const seq = Number(args.after_seq ?? 0) + 1;
          if (seq === failOnceAt && !failed) {
            failed = true;
            return rejection("busy", "The session is in use.");
          }
          const entry = replySeqs.includes(seq)
            ? assistantPart(seq, `part${seq} `)
            : userMessage(seq, `q${seq}`);
          return page(stored, [entry], { next_after_seq: seq < last ? seq : null });
        },
      }),
    );
    root = mountRoot();
    app = startMain(root);
    await settle();
    (root.querySelector("[data-session-id]") as HTMLElement).click();
    await settle(20);
  }

  function replyCards(): string[] {
    return Array.from(root.querySelectorAll(".transcript .bubble-assistant")).map(
      (node) => node.textContent ?? "",
    );
  }

  it("reads past the 50-page open to the end of a reply that the cap would cut", async () => {
    // Page 50 holds the first part and page 51 the second.
    await open([50, 51], 51);

    const cards = replyCards();
    expect(cards).toHaveLength(1);
    expect(cards[0]).toContain("part50 part51");
    expect(root.querySelector(".load-more")).toBeNull();
  });

  it("reads on past a Load more page to the end of the reply it ends in", async () => {
    // The open stops at page 50, all user messages. Load more reads page 51, a reply part, and
    // then pages 52 (its next part) and 53 (a user message).
    await open([51, 52], 53);
    expect(replyCards()).toHaveLength(0);
    (root.querySelector(".load-more") as HTMLButtonElement).click();
    await settle(20);

    const cards = replyCards();
    expect(cards).toHaveLength(1);
    expect(cards[0]).toContain("part51 part52");
    expect(root.querySelector(".load-more")).toBeNull();
  });

  it("counts the extra pages from where a search-hit open would normally stop", async () => {
    // Every page is a reply part. The open wants one entry, so it stops after page 1 and may read
    // at most four extra pages, not run on towards the 50-page cap.
    installFakeIpc(
      mainHandlers({
        session_tree: () => tree([{ id: "g1", folder: "C:\\work", sessions: [stored] }]),
        session_search: () => ({
          truncated: false,
          hits: [
            {
              session: stored,
              folder_display: "C:\\work",
              seq: 1,
              role: "assistant",
              snippet: [],
            },
          ],
        }),
        session_transcript: (args) => {
          const seq = Number(args.after_seq ?? 0) + 1;
          return page(stored, [assistantPart(seq, `part${seq} `)], {
            next_after_seq: seq < 60 ? seq : null,
          });
        },
      }),
    );
    root = mountRoot();
    app = startMain(root);
    await settle();
    const input = root.querySelector('input[type="search"]') as HTMLInputElement;
    input.value = "part";
    input.dispatchEvent(new Event("input", { bubbles: true }));
    await settle(250);
    (root.querySelector(".hit") as HTMLButtonElement).click();
    await settle(20);

    const cards = replyCards();
    expect(cards).toHaveLength(1);
    expect(cards[0]).toContain("part5 ");
    expect(cards[0]).not.toContain("part6 ");
    expect(root.querySelector(".load-more")).not.toBeNull();
  });

  it("changes nothing when a follow-up page fails, so Load more does not repeat entries", async () => {
    // Page 51 reads, then page 52 fails once; the second Load more must start again at page 51.
    await open([51, 52], 53, 52);
    (root.querySelector(".load-more") as HTMLButtonElement).click();
    await settle(20);

    expect(replyCards()).toHaveLength(0);
    expect(root.querySelector(".load-more")).not.toBeNull();

    (root.querySelector(".load-more") as HTMLButtonElement).click();
    await settle(20);

    const cards = replyCards();
    expect(cards).toHaveLength(1);
    expect((cards[0] ?? "").split("part51").length - 1).toBe(1);
    expect(cards[0]).toContain("part51 part52");
    expect(root.querySelector(".load-more")).toBeNull();
  });
});
