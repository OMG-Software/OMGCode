import { describe, expect, it } from "vitest";
import type { TranscriptEntry } from "../src/ipc/types";
import {
  entryContexts,
  GROUP_NAME_LIMIT,
  groupEntries,
  renderEntries,
  renderToolGroup,
} from "../src/main/transcript";
import { HOSTILE_IMG } from "./helpers";

const AT = "2026-01-02T10:00:00Z";

function user(seq: number): TranscriptEntry {
  return {
    seq,
    timestamp: AT,
    kind: "message",
    role: "user",
    source: "chat",
    text: "go",
    call_id: null,
  };
}

function reply(seq: number): TranscriptEntry {
  return {
    seq,
    timestamp: AT,
    kind: "message",
    role: "assistant",
    source: "chat",
    text: "done",
    call_id: null,
  };
}

function started(seq: number): TranscriptEntry {
  return { seq, timestamp: AT, kind: "turn_started", request_id: "r" };
}

function manifest(seq: number): TranscriptEntry {
  return {
    seq,
    timestamp: AT,
    kind: "request_manifest",
    request_id: "r",
    model: "m",
    prompt_version: "v",
    tools: ["workspace_read_file"],
  };
}

function request(seq: number, tool = "workspace_read_file", callId = `c${seq}`): TranscriptEntry {
  return {
    seq,
    timestamp: AT,
    kind: "tool_requested",
    request_id: "r",
    call_id: callId,
    tool,
    arguments: `{"path":"f${seq}.txt"}`,
  };
}

function result(
  seq: number,
  callId: string,
  outcome: "succeeded" | "failed" | "denied" = "succeeded",
  code: string | null = null,
): TranscriptEntry {
  return {
    seq,
    timestamp: AT,
    kind: "tool_completed",
    request_id: "r",
    call_id: callId,
    outcome,
    code,
    output_bytes: 2,
  };
}

/** The tool's output, which the journal records as a message from the tool. */
function output(seq: number, callId: string | null, text = `output of ${callId}`): TranscriptEntry {
  return {
    seq,
    timestamp: AT,
    kind: "message",
    role: "tool",
    source: "tool",
    text,
    call_id: callId,
  };
}

/** One call as the journal records it: request, result, then the output message. */
function call(
  seq: number,
  tool = "workspace_read_file",
  outcome: "succeeded" | "failed" | "denied" = "succeeded",
): TranscriptEntry[] {
  const id = `c${seq}`;
  return [request(seq, tool, id), result(seq + 1, id, outcome), output(seq + 2, id)];
}

/** A turn that makes two tool calls, with the request manifests the journal records. */
const TURN: TranscriptEntry[] = [
  user(1),
  started(2),
  manifest(3),
  ...call(4),
  manifest(7),
  ...call(8, "workspace_list_dir"),
  manifest(11),
  reply(12),
];

describe("groupEntries", () => {
  it("puts the calls of a turn, their outputs, and the manifests between them in one card", () => {
    expect(groupEntries(TURN)).toEqual([
      { kind: "entry", index: 0 },
      { kind: "entry", index: 1 },
      { kind: "entry", index: 2 },
      { kind: "tools", start: 3, end: 9 },
      { kind: "entry", index: 10 },
      { kind: "entry", index: 11 },
    ]);
  });

  it("does not end a card at the output a tool returned", () => {
    const entries = [user(1), ...call(2), reply(5)];
    expect(groupEntries(entries)).toEqual([
      { kind: "entry", index: 0 },
      { kind: "tools", start: 1, end: 3 },
      { kind: "entry", index: 4 },
    ]);
  });

  it("leaves the manifest after the last tool entry outside the card", () => {
    const items = groupEntries(TURN);
    expect(items[3]).toEqual({ kind: "tools", start: 3, end: 9 });
    expect(TURN[10]?.kind).toBe("request_manifest");
    expect(items[4]).toEqual({ kind: "entry", index: 10 });
  });

  it("starts a new card after an assistant message, so the order is never changed", () => {
    const entries = [...call(1), reply(4), manifest(5), ...call(6)];
    expect(groupEntries(entries)).toEqual([
      { kind: "tools", start: 0, end: 2 },
      { kind: "entry", index: 3 },
      { kind: "entry", index: 4 },
      { kind: "tools", start: 5, end: 7 },
    ]);
  });

  it("returns every entry alone when there is no tool activity", () => {
    const entries = [user(1), started(2), manifest(3), reply(4)];
    expect(groupEntries(entries)).toEqual(entries.map((_, index) => ({ kind: "entry", index })));
  });

  it("makes a card of a result and output whose request is on an earlier page", () => {
    expect(groupEntries([result(5, "c4"), output(6, "c4"), manifest(7), reply(8)])).toEqual([
      { kind: "tools", start: 0, end: 1 },
      { kind: "entry", index: 2 },
      { kind: "entry", index: 3 },
    ]);
  });

  it("makes a card of a request still waiting for its result", () => {
    expect(groupEntries([user(1), request(2)])).toEqual([
      { kind: "entry", index: 0 },
      { kind: "tools", start: 1, end: 1 },
    ]);
  });

  it("handles an empty transcript", () => {
    expect(groupEntries([])).toEqual([]);
  });
});

describe("renderToolGroup", () => {
  const BODY = ".tool-group-body";

  it("is a closed details element that holds one closed card per call", () => {
    const node = renderToolGroup(TURN.slice(3, 10));
    expect(node.tagName).toBe("DETAILS");
    expect((node as HTMLDetailsElement).open).toBe(false);
    expect(node.classList.contains("tool-group")).toBe(true);
    const children = Array.from(node.querySelectorAll<HTMLElement>(`:scope > ${BODY} > *`));
    // Two calls with the manifest between them.
    expect(children.map((child) => child.classList.contains("tool-call"))).toEqual([
      true,
      false,
      true,
    ]);
    expect(children[1]?.classList.contains("manifest")).toBe(true);
    for (const card of [children[0], children[2]]) {
      expect(card?.tagName).toBe("DETAILS");
      expect((card as HTMLDetailsElement).open).toBe(false);
    }
  });

  it("puts a call's arguments, output, and result inside its own card", () => {
    const node = renderToolGroup(call(4));
    const card = node.querySelector(".tool-call") as HTMLElement;
    expect(card.querySelector("summary")?.textContent).toContain("workspace_read_file");
    expect(card.querySelector("pre.tool-args:not(.tool-output)")?.textContent).toBe(
      '{"path":"f4.txt"}',
    );
    expect(card.querySelector(".tool-output")?.textContent).toBe("output of c4");
    expect(card.querySelector(".tool-result")?.textContent).toBe(
      "Tool result: succeeded, 2 bytes of output",
    );
    // Nothing of the call is outside its card.
    expect(node.querySelectorAll(`${BODY} > .tool-result, ${BODY} > .bubble-tool`)).toHaveLength(0);
    expect(node.querySelectorAll(".bubble-tool")).toHaveLength(0);
  });

  it("keeps the output's sequence number so a search hit can find it", () => {
    const node = renderToolGroup(call(4));
    const seqs = Array.from(node.querySelectorAll<HTMLElement>("[data-seq]")).map(
      (item) => item.dataset.seq,
    );
    expect(seqs).toEqual(["4", "6", "5"]);
    expect(
      node.querySelector(".tool-output")?.closest("[data-seq]")?.getAttribute("data-seq"),
    ).toBe("6");
  });

  it("shows each call's outcome in the closed card's summary", () => {
    const node = renderToolGroup([...call(1), ...call(4, "workspace_run_command", "denied")]);
    const chips = Array.from(node.querySelectorAll(".tool-call > summary .tool-outcome")).map(
      (chip) => chip.textContent,
    );
    expect(chips).toEqual(["succeeded", "denied"]);
    expect(node.querySelectorAll(".tool-outcome.tool-denied")).toHaveLength(1);
  });

  it("counts calls, not entries, and lists each tool once", () => {
    const node = renderToolGroup([...call(1), ...call(4), ...call(7, "workspace_list_dir")]);
    const summary = node.querySelector(":scope > summary") as HTMLElement;
    expect(summary.querySelector(".tool-label")?.textContent).toBe("3 tool calls");
    expect(summary.querySelector(".tool-preview")?.textContent).toBe(
      "workspace_read_file, workspace_list_dir",
    );
  });

  it("says one call in the singular", () => {
    expect(renderToolGroup(call(1)).querySelector(".tool-label")?.textContent).toBe("1 tool call");
    expect(renderToolGroup([request(1)]).querySelector(".tool-label")?.textContent).toBe(
      "1 tool call",
    );
  });

  it("makes one card of a call whose entries are not next to each other", () => {
    const node = renderToolGroup([
      request(1, "workspace_read_file", "a"),
      request(2, "workspace_list_dir", "b"),
      result(3, "a"),
      output(4, "a"),
      result(5, "b", "failed", "boom"),
      output(6, "b"),
    ]);
    const cards = Array.from(node.querySelectorAll(".tool-call"));
    expect(cards).toHaveLength(2);
    expect(cards[0]?.querySelector(".tool-output")?.textContent).toBe("output of a");
    expect(cards[1]?.querySelector(".tool-output")?.textContent).toBe("output of b");
    expect(cards[1]?.querySelector(".tool-outcome")?.textContent).toBe("failed (boom)");
  });

  it("makes a card of an output and result whose request is on an earlier page", () => {
    const node = renderToolGroup([result(5, "c4"), output(6, "c4")]);
    const card = node.querySelector(".tool-call") as HTMLElement;
    expect(node.querySelector(".tool-label")?.textContent).toBe("1 tool call");
    expect(card.querySelector(".tool-name")).toBeNull();
    expect(card.querySelector(".tool-output")?.textContent).toBe("output of c4");
    expect(card.querySelector(".tool-result")).not.toBeNull();
  });

  it("shows a failed or denied call in the closed summary", () => {
    const clean = renderToolGroup(call(1));
    expect(clean.querySelector(".tool-group-problems")).toBeNull();
    const mixed = renderToolGroup([
      ...call(1),
      ...call(4, "workspace_read_file", "failed"),
      ...call(7, "workspace_read_file", "denied"),
    ]);
    expect(mixed.querySelector(":scope > summary .tool-group-problems")?.textContent).toBe(
      "2 not succeeded",
    );
  });

  it("names at most GROUP_NAME_LIMIT tools and counts the rest", () => {
    const tools = Array.from({ length: GROUP_NAME_LIMIT + 2 }, (_, i) => `tool_${i}`);
    const node = renderToolGroup(tools.flatMap((tool, i) => call(i * 3 + 1, tool)));
    expect(node.querySelector(".tool-preview")?.textContent).toBe(
      `${tools.slice(0, GROUP_NAME_LIMIT).join(", ")}, +2 more`,
    );
  });

  it("shows hostile tool names, arguments, and output as text", () => {
    const rtl = `${String.fromCharCode(0x202e)}gpj`;
    const node = renderToolGroup([
      request(1, HOSTILE_IMG, "h"),
      result(2, "h"),
      output(3, "h", `${HOSTILE_IMG} ${rtl}`),
      request(4, rtl, "r"),
    ]);
    expect(node.querySelector("img")).toBeNull();
    const preview = node.querySelector(":scope > summary .tool-preview")?.textContent ?? "";
    expect(preview).toContain(HOSTILE_IMG);
    expect(preview).toContain("[U+202E]");
    expect(preview).not.toContain(String.fromCharCode(0x202e));
    const shown = node.querySelector(".tool-output")?.textContent ?? "";
    expect(shown).toContain(HOSTILE_IMG);
    expect(shown).toContain("[U+202E]");
    expect(node.querySelectorAll("[style], [onerror], [href]")).toHaveLength(0);
  });
});

describe("renderEntries", () => {
  it("renders one card for the turn and every other entry as it was before", () => {
    const contexts = entryContexts(TURN);
    const nodes = renderEntries(TURN, contexts);
    expect(nodes).toHaveLength(6);
    expect(nodes.map((node) => node.tagName)).toEqual([
      "ARTICLE",
      "ARTICLE",
      "ARTICLE",
      "DETAILS",
      "ARTICLE",
      "ARTICLE",
    ]);
    expect(nodes[3]?.classList.contains("tool-group")).toBe(true);
    expect(nodes[3]?.querySelectorAll(".tool-call")).toHaveLength(2);
    // No tool output is a bubble of its own.
    expect(nodes.some((node) => node.classList.contains("bubble-tool"))).toBe(false);
    // The reply still takes the model of the turn's manifest as its label.
    expect(nodes[5]?.querySelector(".entry-label")?.textContent).toBe("m");
  });
});
