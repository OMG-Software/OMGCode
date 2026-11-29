import { describe, expect, it } from "vitest";
import type { TranscriptEntry } from "../src/ipc/types";
import {
  outcomeText,
  resultText,
  type ToolCallParts,
  toolCallMarkdown,
  toolCallText,
} from "../src/main/tool_call_text";

const AT = "2026-01-02T10:00:00Z";
const RLO = String.fromCharCode(0x202e);

type Request = Extract<TranscriptEntry, { kind: "tool_requested" }>;
type Result = Extract<TranscriptEntry, { kind: "tool_completed" }>;
type Output = Extract<TranscriptEntry, { kind: "message" }>;

function request(args = '{"path":"a.txt"}', tool = "workspace_read_file"): Request {
  return {
    seq: 1,
    timestamp: AT,
    kind: "tool_requested",
    request_id: "r",
    call_id: "c",
    tool,
    arguments: args,
  };
}

function result(
  outcome: Result["outcome"] = "succeeded",
  code: string | null = null,
  bytes = 2048,
): Result {
  return {
    seq: 2,
    timestamp: AT,
    kind: "tool_completed",
    request_id: "r",
    call_id: "c",
    outcome,
    code,
    output_bytes: bytes,
  };
}

function output(text: string): Output {
  return {
    seq: 3,
    timestamp: AT,
    kind: "message",
    role: "tool",
    source: "tool",
    text,
    call_id: "c",
  };
}

const FULL: ToolCallParts = {
  request: request(),
  result: result(),
  output: output("fn main() {}\n"),
};

describe("a tool call's outcome", () => {
  it("names the outcome and its code", () => {
    expect(outcomeText(result("succeeded"))).toBe("succeeded");
    expect(outcomeText(result("denied", "approval_required"))).toBe("denied (approval_required)");
  });

  it("says what the result row says", () => {
    expect(resultText(result())).toBe("Tool result: succeeded, 2048 bytes of output");
    expect(resultText(result("failed", "boom", 0))).toBe(
      "Tool result: failed (boom), 0 bytes of output",
    );
  });
});

describe("copying a tool call as Markdown", () => {
  it("gives the tool, its arguments, its output, and its result", () => {
    expect(toolCallMarkdown(FULL)).toBe(
      [
        "### Tool call: workspace_read_file",
        "**Arguments**\n\n```\n" + '{"path":"a.txt"}' + "\n```",
        "**Output**\n\n```\nfn main() {}\n```",
        "**Result:** succeeded, 2048 bytes of output",
      ].join("\n\n"),
    );
  });

  it("leaves out what the call does not have", () => {
    expect(toolCallMarkdown({ request: request("{}") })).toBe(
      "### Tool call: workspace_read_file\n\n**Arguments**\n\n```\n{}\n```",
    );
    expect(toolCallMarkdown({ result: result("denied", "approval_required", 0) })).toBe(
      "### Tool call\n\n**Result:** denied (approval_required), 0 bytes of output",
    );
    expect(toolCallMarkdown({ result: result(), output: output("x") })).toBe(
      "### Tool call\n\n**Output**\n\n```\nx\n```\n\n**Result:** succeeded, 2048 bytes of output",
    );
  });

  it("fences text with more backticks than any run inside it", () => {
    const text = "a\n```\nb\n`````\nc";
    const copied = toolCallMarkdown({ output: output(text) });
    expect(copied).toContain(`**Output**\n\n\`\`\`\`\`\`\n${text}\n\`\`\`\`\`\``);
    // Plain text with no backticks still uses the shortest fence.
    expect(toolCallMarkdown({ output: output("plain") })).toContain("```\nplain\n```");
  });

  it("does not add a blank line when the text already ends with a newline", () => {
    expect(toolCallMarkdown({ output: output("one\ntwo\n") })).toContain("```\none\ntwo\n```");
  });

  it("shows bidirectional overrides as visible markers and keeps markup as text", () => {
    const copied = toolCallMarkdown({
      request: request(`{"x":"${RLO}<img src=x onerror=alert(1)>"}`),
      output: output(`${RLO}gpj`),
    });
    expect(copied).not.toContain(RLO);
    expect(copied).toContain("[U+202E]gpj");
    expect(copied).toContain("<img src=x onerror=alert(1)>");
  });

  it("keeps a tool name on one line", () => {
    expect(toolCallMarkdown({ request: request("{}", "a\n## b") })).toMatch(
      /^### Tool call: a ## b\n/,
    );
  });
});

describe("copying a tool call as text", () => {
  it("gives the tool and arguments, the output, and the result, as the card shows them", () => {
    expect(toolCallText(FULL)).toBe(
      [
        'workspace_read_file\n{"path":"a.txt"}',
        "Output:\nfn main() {}",
        "Tool result: succeeded, 2048 bytes of output",
      ].join("\n\n"),
    );
  });

  it("drops one final newline from each section so the sections are one blank line apart", () => {
    expect(toolCallText({ request: request("{}\n"), output: output("a\r\n") })).toBe(
      "workspace_read_file\n{}\n\nOutput:\na",
    );
  });

  it("leaves out what the call does not have", () => {
    expect(toolCallText({ request: request("{}") })).toBe("workspace_read_file\n{}");
    expect(toolCallText({ result: result("denied", "approval_required", 0) })).toBe(
      "Tool result: denied (approval_required), 0 bytes of output",
    );
  });

  it("shows bidirectional overrides as visible markers", () => {
    const copied = toolCallText({ output: output(`${RLO}gpj`) });
    expect(copied).toBe("Output:\n[U+202E]gpj");
  });
});
