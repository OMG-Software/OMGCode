/**
 * The journal entries of one tool call, and the text its **Copy Markdown** and **Copy text**
 * buttons write (ADR-0116). The strings are built from the recorded entries, not read back from the
 * page, so they do not depend on whether a card is open. Every string is untrusted: it is copied
 * as text, never parsed, and bidirectional overrides become the same visible markers the screen
 * shows.
 */
import { neutralise } from "../dom";
import type { TranscriptEntry } from "../ipc/types";

export type RequestEntry = Extract<TranscriptEntry, { kind: "tool_requested" }>;
export type ResultEntry = Extract<TranscriptEntry, { kind: "tool_completed" }>;
/** The text a tool returned: the journal records it as a message whose role is "tool". */
export type OutputEntry = Extract<TranscriptEntry, { kind: "message" }>;

/**
 * The entries of one tool call, linked by call identifier: the request, the core's result, and the
 * output the model was shown. A call whose request is on an earlier page has no request.
 */
export interface ToolCallParts {
  request?: RequestEntry;
  result?: ResultEntry;
  output?: OutputEntry;
}

/** The outcome and its code, such as `denied (approval_required)`. */
export function outcomeText(result: ResultEntry): string {
  return result.code === null ? result.outcome : `${result.outcome} (${result.code})`;
}

/** The result row's text. */
export function resultText(result: ResultEntry): string {
  return `Tool result: ${outcomeText(result)}, ${result.output_bytes} bytes of output`;
}

function oneLine(value: string): string {
  return value.replace(/\s+/g, " ").trim();
}

function withoutFinalNewline(value: string): string {
  return value.replace(/\r?\n$/, "");
}

/** A code fence longer than any run of backticks in `text`, so the text cannot end it. */
function fenced(text: string): string {
  const longest = Array.from(text.matchAll(/`+/g)).reduce(
    (most, match) => Math.max(most, match[0].length),
    0,
  );
  const mark = "`".repeat(Math.max(3, longest + 1));
  return `${mark}\n${text}${text.endsWith("\n") ? "" : "\n"}${mark}`;
}

/**
 * A tool call as Markdown: a heading with the tool, then the arguments and the output each in a
 * code fence, then the result. A part the call does not have is left out. The tool name is put on
 * one line so it cannot start a block of its own.
 */
export function toolCallMarkdown(parts: ToolCallParts): string {
  const { request, result, output } = parts;
  const sections = [`### Tool call${request === undefined ? "" : `: ${oneLine(request.tool)}`}`];
  if (request !== undefined) {
    sections.push(`**Arguments**\n\n${fenced(request.arguments)}`);
  }
  if (output !== undefined) {
    sections.push(`**Output**\n\n${fenced(output.text)}`);
  }
  if (result !== undefined) {
    sections.push(`**Result:** ${outcomeText(result)}, ${result.output_bytes} bytes of output`);
  }
  return neutralise(sections.join("\n\n"));
}

/**
 * A tool call as the card shows it, without Markdown symbols: the tool and its arguments, the
 * output, and the result row. Each part loses one final newline, so the parts are one blank line
 * apart.
 */
export function toolCallText(parts: ToolCallParts): string {
  const { request, result, output } = parts;
  const sections: string[] = [];
  if (request !== undefined) {
    sections.push(`${oneLine(request.tool)}\n${withoutFinalNewline(request.arguments)}`);
  }
  if (output !== undefined) {
    sections.push(`Output:\n${withoutFinalNewline(output.text)}`);
  }
  if (result !== undefined) {
    sections.push(resultText(result));
  }
  return neutralise(sections.join("\n\n"));
}
