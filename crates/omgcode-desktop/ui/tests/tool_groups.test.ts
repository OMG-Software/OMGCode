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

function request(seq: number, tool = "workspace_read_file"): TranscriptEntry {
  return {
    seq,
    timestamp: AT,
    kind: "tool_requested",
    request_id: "r",
    call_id: `c${seq}`,
    tool,
    arguments: "{}",
  };
}

function result(
  seq: number,
  outcome: "succeeded" | "failed" | "denied" = "succeeded",
): TranscriptEntry {
  return {
    seq,
    timestamp: AT,
    kind: "tool_completed",
    request_id: "r",
    call_id: `c${seq - 1}`,
    outcome,
    code: null,
    output_bytes: 2,
  };
}

/** A turn that makes two tool calls, with the request manifests the journal records. */
const TURN: TranscriptEntry[] = [
  user(1),
  started(2),
  manifest(3),
  request(4),
  result(5),
  manifest(6),
  request(7, "workspace_list_dir"),
  result(8),
  manifest(9),
  reply(10),
];

describe("groupEntries", () => {
  it("puts the tool calls of a turn in one card, keeping the manifest between them", () => {
    expect(groupEntries(TURN)).toEqual([
      { kind: "entry", index: 0 },
      { kind: "entry", index: 1 },
      { kind: "entry", index: 2 },
      { kind: "tools", start: 3, end: 7 },
      { kind: "entry", index: 8 },
      { kind: "entry", index: 9 },
    ]);
  });

  it("leaves the manifest after the last tool entry outside the card", () => {
    const items = groupEntries(TURN);
    const card = items.find((item) => item.kind === "tools");
    expect(card).toEqual({ kind: "tools", start: 3, end: 7 });
    expect(TURN[8]?.kind).toBe("request_manifest");
    expect(items[4]).toEqual({ kind: "entry", index: 8 });
  });

  it("starts a new card after a message, leaving the manifest before its first call outside", () => {
    const entries = [request(1), result(2), reply(3), manifest(4), request(5), result(6)];
    expect(groupEntries(entries)).toEqual([
      { kind: "tools", start: 0, end: 1 },
      { kind: "entry", index: 2 },
      { kind: "entry", index: 3 },
      { kind: "tools", start: 4, end: 5 },
    ]);
  });

  it("returns every entry alone when there is no tool activity", () => {
    const entries = [user(1), started(2), manifest(3), reply(4)];
    expect(groupEntries(entries)).toEqual(entries.map((_, index) => ({ kind: "entry", index })));
  });

  it("makes a card of a result whose request is on an earlier page", () => {
    expect(groupEntries([result(5), manifest(6), reply(7)])).toEqual([
      { kind: "tools", start: 0, end: 0 },
      { kind: "entry", index: 1 },
      { kind: "entry", index: 2 },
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
  it("is a closed details element that holds every row in order", () => {
    const node = renderToolGroup(TURN.slice(3, 8));
    expect(node.tagName).toBe("DETAILS");
    expect((node as HTMLDetailsElement).open).toBe(false);
    expect(node.classList.contains("tool-group")).toBe(true);
    const rows = Array.from(node.querySelectorAll<HTMLElement>(".tool-group-body > *"));
    expect(rows).toHaveLength(5);
    expect(rows.map((row) => row.dataset.seq ?? "")).toEqual(["4", "5", "6", "7", "8"]);
    expect(rows[0]?.classList.contains("tool-block")).toBe(true);
    expect(rows[1]?.classList.contains("tool-result")).toBe(true);
    expect(rows[2]?.classList.contains("manifest")).toBe(true);
  });

  it("counts the calls and lists each tool once", () => {
    const node = renderToolGroup([
      request(1),
      result(2),
      request(3),
      result(4),
      request(5, "workspace_list_dir"),
      result(6),
    ]);
    const summary = node.querySelector(":scope > summary") as HTMLElement;
    expect(summary.querySelector(".tool-label")?.textContent).toBe("3 tool calls");
    expect(summary.querySelector(".tool-preview")?.textContent).toBe(
      "workspace_read_file, workspace_list_dir",
    );
  });

  it("says one call in the singular", () => {
    const node = renderToolGroup([request(1)]);
    expect(node.querySelector(".tool-label")?.textContent).toBe("1 tool call");
  });

  it("counts results when the requests are on an earlier page", () => {
    const node = renderToolGroup([result(2), result(4)]);
    expect(node.querySelector(".tool-label")?.textContent).toBe("2 tool calls");
    expect(node.querySelector(".tool-preview")?.textContent).toBe("");
  });

  it("shows a failed or denied call in the closed summary", () => {
    const clean = renderToolGroup([request(1), result(2)]);
    expect(clean.querySelector(".tool-group-problems")).toBeNull();
    const mixed = renderToolGroup([
      request(1),
      result(2, "failed"),
      request(3),
      result(4, "denied"),
      request(5),
      result(6),
    ]);
    expect(mixed.querySelector(":scope > summary .tool-group-problems")?.textContent).toBe(
      "2 not succeeded",
    );
  });

  it("names at most GROUP_NAME_LIMIT tools and counts the rest", () => {
    const tools = Array.from({ length: GROUP_NAME_LIMIT + 2 }, (_, i) => `tool_${i}`);
    const node = renderToolGroup(tools.map((tool, i) => request(i * 2 + 1, tool)));
    expect(node.querySelector(".tool-preview")?.textContent).toBe(
      `${tools.slice(0, GROUP_NAME_LIMIT).join(", ")}, +2 more`,
    );
  });

  it("shows hostile tool names as text with bidirectional marks made visible", () => {
    const rtl = `${String.fromCharCode(0x202e)}gpj`;
    const node = renderToolGroup([request(1, HOSTILE_IMG), request(3, rtl)]);
    expect(node.querySelector("summary img")).toBeNull();
    const preview = node.querySelector(".tool-preview")?.textContent ?? "";
    expect(preview).toContain(HOSTILE_IMG);
    expect(preview).toContain("[U+202E]");
    expect(preview).not.toContain(String.fromCharCode(0x202e));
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
    expect(nodes[3]?.querySelectorAll(".tool-block")).toHaveLength(2);
    // The reply still takes the model of the turn's manifest as its label.
    expect(nodes[5]?.querySelector(".entry-label")?.textContent).toBe("m");
  });
});
