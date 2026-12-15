import { append, el, neutralise, text } from "../dom";
import { formatAbsolute } from "../format";
import type { TranscriptEntry } from "../ipc/types";
import { renderPng } from "./capture";
import type { ChatPreview } from "./chat_runner";
import { copyPng, copyText, iconFeedbackButton } from "./clipboard";
import { renderMarkdown } from "./markdown";
import { plainText } from "./plain_text";
import { contextSummary, reviewNote } from "./review_entries";
import {
  type OutputEntry,
  outcomeText,
  type RequestEntry,
  type ResultEntry,
  resultText,
  type ToolCallParts,
  toolCallMarkdown,
  toolCallText,
} from "./tool_call_text";

const ROLE_LABELS = { user: "You", assistant: "Assistant", tool: "Tool" } as const;

function entryShell(entry: TranscriptEntry, className: string): HTMLElement {
  return el("article", { class: `entry ${className}`, attrs: { "data-seq": String(entry.seq) } });
}

/**
 * A card's header: its label, any extra note, the card's copy actions when it has them (left of
 * the time since ADR-0137, shown while the card is hovered or holds focus), and the time.
 */
function head(
  label: string,
  entry: TranscriptEntry,
  extra?: string,
  actions: HTMLElement | null = null,
): HTMLElement {
  return el(
    "div",
    { class: "entry-head" },
    el("span", { class: "entry-label", text: label, attrs: { title: neutralise(label) } }),
    extra === undefined ? null : el("span", { class: "entry-extra", text: extra }),
    actions,
    el("span", { class: "entry-time", text: formatAbsolute(entry.timestamp) }),
  );
}

function note(entry: TranscriptEntry, className: string, message: string): HTMLElement {
  const node = entryShell(entry, className);
  append(node, el("span", { class: "note-text", text: message }));
  return node;
}

/** A thin divider line with centred muted text, for turn notes and request metadata. */
function noteLine(entry: TranscriptEntry, className: string, message: string): HTMLElement {
  return note(entry, `${className} note-line`, message);
}

/** Longest argument preview in a collapsed tool row, in UTF-16 code units. */
export const TOOL_PREVIEW_CHARS = 160;

/**
 * One line of a tool call's arguments for the collapsed row: runs of whitespace become one
 * space and the text is cut at `TOOL_PREVIEW_CHARS`. It is still untrusted text; callers show it
 * only as a text node. The expanded row carries the full arguments.
 */
export function argumentPreview(args: string): string {
  const flat = args.replace(/\s+/g, " ").trim();
  if (flat.length <= TOOL_PREVIEW_CHARS) {
    return flat;
  }
  // Do not end on the first half of a surrogate pair.
  const last = flat.charCodeAt(TOOL_PREVIEW_CHARS - 1);
  const end = last >= 0xd800 && last <= 0xdbff ? TOOL_PREVIEW_CHARS - 1 : TOOL_PREVIEW_CHARS;
  return `${flat.slice(0, end)}…`;
}

export interface LiveEntry {
  element: HTMLElement;
  /** Updates the text node in place; nothing is rebuilt. */
  update(preview: ChatPreview): void;
}

/**
 * Builds the provisional entry shown while a model reply is generated. The text is untrusted and
 * lives in one text node. It is not the recorded reply and goes away when the turn settles.
 */
export function createLiveEntry(model: string | null = null): LiveEntry {
  const body = text("");
  const cutOff = el("p", {
    class: "muted live-note",
    text: "The preview is cut off. The saved reply will appear when the turn ends.",
  });
  cutOff.hidden = true;
  const textBox = el("div", { class: "bubble-text", attrs: { "aria-live": "polite" } });
  textBox.appendChild(body);
  const element = el(
    "article",
    { class: "entry bubble bubble-assistant bubble-live" },
    el(
      "div",
      { class: "entry-head" },
      el("span", {
        class: "entry-label",
        text: `${replyLabel(model)} (generating, not saved yet)`,
      }),
    ),
    textBox,
    cutOff,
  );
  return {
    element,
    update(preview) {
      body.data = neutralise(preview.text);
      cutOff.hidden = !preview.truncated;
    },
  };
}

type MessageEntry = Extract<TranscriptEntry, { kind: "message" }>;

/** What an entry needs from the entries before it. */
export interface EntryContext {
  /** The model of the current turn's latest request manifest, or null when none is loaded. */
  model: string | null;
}

/**
 * The label of an assistant reply: the model id recorded in the turn's request manifest, or
 * "Assistant" when no manifest precedes the reply. The id is untrusted text chosen by the model
 * server and only names the model that was asked; it is not an identity check.
 */
export function replyLabel(model: string | null): string {
  return model === null || model.trim() === "" ? ROLE_LABELS.assistant : model;
}

function isReplyPart(entry: TranscriptEntry): entry is MessageEntry {
  return entry.kind === "message" && entry.role === "assistant" && entry.source === "provider";
}

/**
 * Joins the parts of one stored reply into one entry (ADR-0131). A reply over one stored message
 * is recorded as consecutive assistant messages, with no other entry between them, so their texts
 * in order are the reply. The joined entry keeps the first part's position and time, and a search
 * hit on a later part is found through `scrollToSeq`'s fallback. Every other entry is unchanged.
 */
export function joinReplyParts(entries: readonly TranscriptEntry[]): TranscriptEntry[] {
  const joined: TranscriptEntry[] = [];
  for (const entry of entries) {
    const previous = joined[joined.length - 1];
    if (previous !== undefined && isReplyPart(previous) && isReplyPart(entry)) {
      joined[joined.length - 1] = { ...previous, text: previous.text + entry.text };
    } else {
      joined.push(entry);
    }
  }
  return joined;
}

/**
 * The `seq` of the joined reply card that holds the stored part `seq`: the first part of the run
 * of consecutive reply parts that includes it. Null when `seq` is not a reply part of `entries`,
 * so a hit that is not loaded matches no card (ADR-0131).
 */
export function replyStartSeq(entries: readonly TranscriptEntry[], seq: number): number | null {
  const at = entries.findIndex((entry) => entry.seq === seq);
  const hit = entries[at];
  if (hit === undefined || !isReplyPart(hit)) {
    return null;
  }
  let start = at;
  while (start > 0 && isReplyPart(entries[start - 1] as TranscriptEntry)) {
    start -= 1;
  }
  return (entries[start] as TranscriptEntry).seq;
}

/**
 * Whether the last entry is a stored reply part. When more entries follow, the next one may be the
 * reply's next part, so a load that stops here would show one reply as two cards (ADR-0131).
 */
export function endsInReplyPart(entries: readonly TranscriptEntry[]): boolean {
  const last = entries[entries.length - 1];
  return last !== undefined && isReplyPart(last);
}

/**
 * The context of each entry, in order. A request manifest sets the model for the replies after
 * it, and a turn start clears it, so a reply is never labelled with an earlier turn's model.
 * Transcripts load from the oldest entry, so every earlier manifest of a turn is present.
 */
export function entryContexts(entries: readonly TranscriptEntry[]): EntryContext[] {
  let model: string | null = null;
  return entries.map((entry) => {
    if (entry.kind === "turn_started") {
      model = null;
    } else if (entry.kind === "request_manifest") {
      model = entry.model;
    }
    return { model };
  });
}

/** Reply actions are small icon buttons; each names its action in its tooltip. */
const REPLY_ACTION_CLASS = "icon-button reply-action";

/**
 * The three copy actions of a card (ADR-0068, ADR-0117): copy its Markdown, copy it as plain text,
 * and copy an image of the whole card. Each writes to the clipboard only on a click; nothing reads
 * it. The row is left out of the image. `markdown` and `text` are read at the click, and both are
 * copied with the same visible markers the screen shows in place of bidirectional overrides.
 */
function copyActions(
  label: string,
  node: HTMLElement,
  markdown: () => string,
  text: () => string,
): HTMLElement {
  return el(
    "div",
    {
      class: "reply-actions",
      attrs: { role: "group", "aria-label": label, "data-capture": "skip" },
    },
    iconFeedbackButton(
      "markdown",
      "Copy Markdown",
      "Copied",
      () => copyText(markdown()),
      REPLY_ACTION_CLASS,
    ),
    iconFeedbackButton("copy", "Copy text", "Copied", () => copyText(text()), REPLY_ACTION_CLASS),
    iconFeedbackButton(
      "image",
      "Copy image",
      "Copied",
      () => copyPng(renderPng(node)),
      REPLY_ACTION_CLASS,
    ),
  );
}

/** The actions of a recorded reply: its Markdown source, its rendered text, and an image. */
function replyActions(entry: MessageEntry, node: HTMLElement, body: HTMLElement): HTMLElement {
  return copyActions(
    "Reply actions",
    node,
    () => neutralise(entry.text),
    () => plainText(body),
  );
}

/**
 * The actions of your prompt. It is shown as typed, not as Markdown, so the first two copy the
 * same text.
 */
function promptActions(entry: MessageEntry, node: HTMLElement, body: HTMLElement): HTMLElement {
  return copyActions(
    "Prompt actions",
    node,
    () => neutralise(entry.text),
    () => plainText(body),
  );
}

/**
 * A recorded assistant reply is rendered as Markdown built from elements and text nodes
 * (ADR-0067); a reply too long to parse, and every other role, is shown as plain text.
 */
function messageBody(entry: MessageEntry): HTMLElement {
  const rendered = entry.role === "assistant" ? renderMarkdown(entry.text) : null;
  return rendered ?? el("div", { class: "bubble-text", text: entry.text });
}

/** Renders one transcript entry. Every string is shown as text or inert Markdown elements. */
export function renderEntry(entry: TranscriptEntry, context?: EntryContext): HTMLElement {
  switch (entry.kind) {
    case "message": {
      const node = entryShell(entry, `bubble bubble-${entry.role}`);
      const body = messageBody(entry);
      if (entry.role !== "assistant") {
        append(
          node,
          head(
            ROLE_LABELS[entry.role],
            entry,
            entry.source,
            entry.role === "user" ? promptActions(entry, node, body) : null,
          ),
          body,
        );
        return node;
      }
      append(
        node,
        head(
          replyLabel(context?.model ?? null),
          entry,
          entry.source,
          replyActions(entry, node, body),
        ),
        body,
      );
      return node;
    }
    case "tool_requested":
      // A compact row: the tool name and a clamped one-line preview in the summary, the full
      // arguments in the body that opens on demand. In a transcript the call's output and result
      // join this card (`renderToolGroup`).
      return renderToolCall({ request: entry });
    case "tool_completed":
      return note(entry, `tool-result tool-${entry.outcome}`, resultText(entry));
    case "turn_started":
      return noteLine(entry, "turn", "Turn started");
    case "turn_completed":
      return noteLine(entry, "turn", "Turn completed");
    case "turn_failed":
      return noteLine(
        entry,
        "turn turn-failed",
        entry.code === null ? "Turn failed" : `Turn failed: ${entry.code}`,
      );
    case "request_manifest":
      return noteLine(
        entry,
        "manifest",
        `Request to ${entry.model}, prompt ${entry.prompt_version}, tools: ${
          entry.tools.length === 0 ? "none" : entry.tools.join(", ")
        }`,
      );
    case "context_compacted": {
      const node = entryShell(entry, "summary-block");
      append(
        node,
        head(
          "Summary of earlier conversation (generated, unverified)",
          entry,
          `${entry.compacted_messages} messages, ${entry.model}`,
        ),
        el("div", { class: "bubble-text", text: entry.summary }),
      );
      return node;
    }
    case "review":
      return renderReviewEntry(entry);
    case "session_archived":
      return noteLine(entry, "divider", "Session archived");
    case "session_restored":
      return noteLine(entry, "divider", "Session restored");
    default:
      return assertNever(entry);
  }
}

/**
 * A review event (ADR-0144): a short system note, except the PR context message, which is a
 * collapsed block of plain text. The context comes from the host, so it is shown only as text:
 * no Markdown, no link, no image.
 */
function renderReviewEntry(entry: Extract<TranscriptEntry, { kind: "review" }>): HTMLElement {
  const event = entry.event;
  if (event.review_event !== "context") {
    return noteLine(entry, "review-note", reviewNote(event));
  }
  const node = el("details", {
    class: "entry tool-block review-context",
    attrs: { "data-seq": String(entry.seq) },
  });
  append(
    node,
    el(
      "summary",
      { class: "tool-summary" },
      el("span", { class: "tool-label", text: "PR context given to the model" }),
      el("span", {
        class: "tool-preview clamp-1",
        text: contextSummary(event.text, event.complete),
      }),
      el("span", { class: "entry-time", text: formatAbsolute(entry.timestamp) }),
    ),
    el("pre", { class: "tool-args tool-output", text: event.text }),
  );
  return node;
}

function assertNever(value: never): never {
  throw new Error(`Unhandled transcript entry: ${JSON.stringify(value)}`);
}

type ToolEntry = RequestEntry | ResultEntry | OutputEntry;

/** The text a tool returned: the journal records it as a message whose role is "tool". */
function isToolOutput(entry: TranscriptEntry): entry is OutputEntry {
  return entry.kind === "message" && entry.role === "tool";
}

function isToolEntry(entry: TranscriptEntry): entry is ToolEntry {
  return entry.kind === "tool_requested" || entry.kind === "tool_completed" || isToolOutput(entry);
}

/** What a tool returned, as text in a block that scrolls. It is untrusted and never parsed. */
function toolOutput(entry: OutputEntry): HTMLElement {
  return el(
    "div",
    { class: "entry tool-part", attrs: { "data-seq": String(entry.seq) } },
    el("div", { class: "tool-part-label", text: "Output" }),
    el("pre", { class: "tool-args tool-output", text: entry.text }),
  );
}

/**
 * One tool call as a closed card (ADR-0116). The summary shows the tool, a one-line preview of its
 * arguments, and the outcome; opening it shows the full arguments, the output the model saw, and
 * the result, then the copy actions (ADR-0117), which are in the body so a click on the summary
 * only opens the card. The card carries the request's sequence number, or the first part's when
 * the request is on an earlier page, and each other part keeps its own so a search hit can find it.
 */
function renderToolCall(parts: ToolCallParts): HTMLElement {
  const first = parts.request ?? parts.result ?? parts.output;
  const node = el("details", {
    class: "entry tool-block tool-call",
    attrs: first === undefined ? {} : { "data-seq": String(first.seq) },
  });
  const { request, result, output } = parts;
  append(
    node,
    el(
      "summary",
      { class: "tool-summary" },
      el("span", {
        class: "tool-label",
        text: request === undefined ? "Tool call" : "Tool request",
      }),
      request === undefined ? null : el("span", { class: "tool-name", text: request.tool }),
      request === undefined
        ? null
        : el("span", { class: "tool-preview clamp-1", text: argumentPreview(request.arguments) }),
      result === undefined
        ? null
        : el("span", { class: `tool-outcome tool-${result.outcome}`, text: outcomeText(result) }),
      first === undefined
        ? null
        : el("span", { class: "entry-time", text: formatAbsolute(first.timestamp) }),
    ),
    request === undefined ? null : el("pre", { class: "tool-args", text: request.arguments }),
    output === undefined ? null : toolOutput(output),
    result === undefined ? null : renderEntry(result),
    copyActions(
      "Tool call actions",
      node,
      () => toolCallMarkdown(parts),
      () => toolCallText(parts),
    ),
  );
  return node;
}

/** One item of the transcript as shown: a single entry, or a run of tool activity in one card. */
export type EntryItem =
  | { kind: "entry"; index: number }
  | { kind: "tools"; start: number; end: number };

/**
 * Splits entries into display items. A tool entry is a request, a result, or the output a tool
 * returned (a message whose role is "tool"). A run starts at a tool entry and continues through
 * further tool entries and the request manifests between them, so one stretch of tool activity is
 * one card. It ends at the last tool entry before anything else, such as a message from the
 * assistant or the operator. A manifest after that last tool entry stays outside: it belongs to the
 * request that produces the next reply. Order is never changed. A run that begins with a result or
 * an output, because its request is on an earlier page, is still a card.
 */
export function groupEntries(entries: readonly TranscriptEntry[]): EntryItem[] {
  const items: EntryItem[] = [];
  let index = 0;
  while (index < entries.length) {
    const first = entries[index];
    if (first === undefined || !isToolEntry(first)) {
      items.push({ kind: "entry", index });
      index += 1;
      continue;
    }
    let end = index;
    for (let next = index + 1; next < entries.length; next += 1) {
      const entry = entries[next];
      if (entry === undefined) {
        break;
      }
      if (isToolEntry(entry)) {
        end = next;
      } else if (entry.kind !== "request_manifest") {
        break;
      }
    }
    items.push({ kind: "tools", start: index, end });
    index = end + 1;
  }
  return items;
}

/** The most tool names the card's summary lists before it counts the rest. */
export const GROUP_NAME_LIMIT = 4;

/** One place in a card's body: a whole tool call, or an entry that is not part of one. */
type BodyItem =
  | { kind: "call"; parts: ToolCallParts }
  | { kind: "entry"; entry: TranscriptEntry; context: EntryContext | undefined };

function addPart(parts: ToolCallParts, entry: ToolEntry): void {
  if (entry.kind === "tool_requested") {
    parts.request = entry;
  } else if (entry.kind === "tool_completed") {
    parts.result = entry;
  } else {
    parts.output = entry;
  }
}

/**
 * Orders a run's body. The entries of one call, found by call identifier wherever they sit, become
 * one item at the place of the call's first entry; every other entry, such as a request manifest,
 * stays where it was. An output with no call identifier is a call of its own.
 */
function bodyItems(
  entries: readonly TranscriptEntry[],
  contexts: readonly EntryContext[],
): BodyItem[] {
  const calls = new Map<string, ToolCallParts>();
  const items: BodyItem[] = [];
  entries.forEach((entry, index) => {
    if (!isToolEntry(entry)) {
      items.push({ kind: "entry", entry, context: contexts[index] });
      return;
    }
    const key = entry.call_id === null ? `seq:${entry.seq}` : `call:${entry.call_id}`;
    let parts = calls.get(key);
    if (parts === undefined) {
      parts = {};
      calls.set(key, parts);
      items.push({ kind: "call", parts });
    }
    addPart(parts, entry);
  });
  return items;
}

/**
 * One collapsed card for a run of tool activity (ADR-0112, ADR-0116). Its summary says how many
 * calls ran, which tools they were, and whether any failed or were denied, so the card can stay
 * closed without hiding a problem. Inside, each call is its own closed card holding the call's
 * arguments, output, and result (`renderToolCall`); a request manifest between calls stays a thin
 * line. Every string is untrusted and shown as text.
 */
export function renderToolGroup(
  entries: readonly TranscriptEntry[],
  contexts: readonly EntryContext[] = [],
): HTMLElement {
  const items = bodyItems(entries, contexts);
  const calls = items.flatMap((item) => (item.kind === "call" ? [item.parts] : []));
  const problems = calls.filter(
    (parts) => parts.result !== undefined && parts.result.outcome !== "succeeded",
  ).length;
  const names = [
    ...new Set(calls.flatMap((parts) => (parts.request === undefined ? [] : [parts.request.tool]))),
  ];
  const listed = names.slice(0, GROUP_NAME_LIMIT).join(", ");
  const more = names.length > GROUP_NAME_LIMIT ? `, +${names.length - GROUP_NAME_LIMIT} more` : "";
  const stamp = entries[0]?.timestamp;
  const node = el("details", { class: "tool-group" });
  append(
    node,
    el(
      "summary",
      { class: "tool-summary tool-group-summary" },
      el("span", {
        class: "tool-label",
        text: calls.length === 1 ? "1 tool call" : `${calls.length} tool calls`,
      }),
      el("span", { class: "tool-preview clamp-1", text: `${listed}${more}` }),
      problems === 0
        ? null
        : el("span", { class: "tool-group-problems", text: `${problems} not succeeded` }),
      stamp === undefined ? null : el("span", { class: "entry-time", text: formatAbsolute(stamp) }),
    ),
    el(
      "div",
      { class: "tool-group-body" },
      ...items.map((item) =>
        item.kind === "call" ? renderToolCall(item.parts) : renderEntry(item.entry, item.context),
      ),
    ),
  );
  return node;
}

/**
 * Renders a transcript: each run of tool activity as one collapsed card and every other entry as
 * `renderEntry` does. `contexts` is `entryContexts(entries)`.
 */
export function renderEntries(
  entries: readonly TranscriptEntry[],
  contexts: readonly EntryContext[],
): HTMLElement[] {
  return groupEntries(entries).map((item) => {
    if (item.kind === "entry") {
      const entry = entries[item.index] as TranscriptEntry;
      return renderEntry(entry, contexts[item.index]);
    }
    return renderToolGroup(
      entries.slice(item.start, item.end + 1),
      contexts.slice(item.start, item.end + 1),
    );
  });
}
