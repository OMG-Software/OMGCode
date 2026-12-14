import { button, el, replaceChildren } from "../dom";
import { utf8Length } from "../format";
import type { ChatBudgets, ChatDefaultsView, WorkspaceSettingsView } from "../ipc/types";
import { card, pageHead } from "../ui/cards";
import type { ChatDraft, SectionContext } from "./context";
import { gitIdentityBlock } from "./git_identity";
import { settingInfo } from "./parts";

/** What the Chat defaults page says about where its values apply (ADR-0080). */
export const CHAT_DEFAULTS_HELP =
  "Used by every session's next message. The composer keeps auto-compact and the send key.";
/** How the context size holds the compaction trigger down, shown under the budgets. */
export const COMPACTION_HELP =
  "Compaction starts at the composer's threshold or sooner: the context size less the output reserve and 512 tokens must leave room for it, and the Context tab says when it does not.";
export const GLOBAL_INSTRUCTIONS_HELP =
  "Sent with every message, before the workspace's own instructions, which the limit leaves room for. Instructions grant no permission.";
export const WORKSPACE_INSTRUCTIONS_HELP =
  "Sent with messages in this workspace's sessions, after the global instructions, which the limit leaves room for. They grant no permission.";
export const DEFAULTS_UNREADABLE =
  "Saved chat defaults could not be read; built-in values are shown. Saving replaces a damaged file, but is refused while another program holds it.";
export const INSTRUCTIONS_UNREADABLE =
  "Saved instructions for this workspace could not be read, and its sessions cannot send. Saving replaces them, but is refused while another program holds the file.";

/** The draft key of a numeric chat default. */
type NumberKey = Exclude<keyof ChatDraft, "instructions">;

/** One numeric chat default: its draft key, label, and smallest value. */
const NUMBER_FIELDS: ReadonlyArray<readonly [key: NumberKey, label: string, min: number]> = [
  ["context_tokens", "Context tokens", 1],
  ["max_output_tokens", "Max output tokens", 1],
  ["max_tool_calls", "Tool calls per turn", 1],
  ["turn_timeout_seconds", "Tool-enabled turn timeout (seconds)", 1],
  ["request_timeout_seconds", "Chat completion timeout (seconds)", 1],
];

/** The draft of the saved values, as the form shows them. */
export function draftOf(defaults: ChatBudgets): ChatDraft {
  return {
    context_tokens: String(defaults.context_tokens),
    max_output_tokens: String(defaults.max_output_tokens),
    max_tool_calls: String(defaults.max_tool_calls),
    turn_timeout_seconds: String(defaults.turn_timeout_seconds),
    request_timeout_seconds: String(defaults.request_timeout_seconds),
    instructions: defaults.instructions,
  };
}

/** The largest value each numeric field accepts, as Rust reports it. */
function maxOf(key: NumberKey, chat: ChatDefaultsView): number {
  const max: Record<NumberKey, number> = {
    context_tokens: chat.context_tokens_max,
    max_output_tokens: chat.max_output_tokens_max,
    max_tool_calls: chat.tool_call_limit_max,
    turn_timeout_seconds: chat.turn_timeout_seconds_max,
    request_timeout_seconds: chat.request_timeout_seconds_max,
  };
  return max[key];
}

/**
 * The values to save, or the first problem with the draft. Rust checks every value again; this
 * only keeps an obviously wrong value from leaving the window.
 */
export function budgetsOf(draft: ChatDraft, chat: ChatDefaultsView): ChatBudgets | string {
  const parsed = (key: NumberKey): number => Number(draft[key].trim());
  for (const [key, label, min] of NUMBER_FIELDS) {
    const value = parsed(key);
    const max = maxOf(key, chat);
    if (draft[key].trim() === "" || !Number.isSafeInteger(value) || value < min) {
      return `Set ${label} to a whole number of at least ${min}.`;
    }
    if (value > max) {
      return `Set ${label} to a whole number from ${min} to ${max}.`;
    }
  }
  // An unknown room is left to Rust, which reads the other text again when it saves.
  const room = chat.instructions_max_bytes;
  if (room !== null && utf8Length(draft.instructions) > room) {
    return `Shorten the global instructions to at most ${room} bytes, so they fit beside the longest workspace instructions.`;
  }
  return {
    context_tokens: parsed("context_tokens"),
    max_output_tokens: parsed("max_output_tokens"),
    max_tool_calls: parsed("max_tool_calls"),
    turn_timeout_seconds: parsed("turn_timeout_seconds"),
    request_timeout_seconds: parsed("request_timeout_seconds"),
    instructions: draft.instructions,
  };
}

/** What a counter says when other saved instructions cannot be read now. */
export const ROOM_UNKNOWN = "room unknown until the other saved instructions can be read";

/** What the window says when a workspace's text would not fit beside the global text. */
export function workspaceTooLong(maxBytes: number): string {
  return `Shorten these instructions to at most ${maxBytes} bytes, so they fit beside the global instructions.`;
}

/**
 * A byte counter against a room. A `null` room is unknown: other saved instructions cannot be
 * read now, so the counter says so and Rust decides on save.
 */
function byteCounter(maxBytes: number | null): { element: HTMLElement; show(text: string): void } {
  const element = el("span", { class: "muted byte-counter", attrs: { "aria-live": "polite" } });
  return {
    element,
    show(text) {
      const bytes = utf8Length(text);
      replaceChildren(
        element,
        maxBytes === null ? `${bytes} bytes; ${ROOM_UNKNOWN}` : `${bytes} / ${maxBytes} bytes`,
      );
      element.classList.toggle("over", maxBytes !== null && bytes > maxBytes);
    },
  };
}

function labelled(label: string, id: string, control: HTMLElement): HTMLElement {
  return el("div", { class: "field" }, el("label", { text: label, attrs: { for: id } }), control);
}

/**
 * The chat budgets and the global custom instructions, shown beside the model connection. What
 * the operator types is kept in view state until a save succeeds, so a redraw keeps it.
 */
export function chatDefaultsBlock({
  overview,
  view,
  submit,
  actions,
}: SectionContext): HTMLElement {
  const { chat } = overview;
  const draft = view.chatDraft ?? draftOf(chat.defaults);
  const remember = (): void => {
    view.chatDraft = { ...draft };
  };
  const problem = el("p", { class: "error", attrs: { role: "alert" } });
  problem.hidden = true;
  const fields = NUMBER_FIELDS.map(([key, label, min]) => {
    const id = `chat-${key.replace(/_/g, "-")}`;
    const input = el("input", {
      attrs: { id, type: "number", min: String(min), step: "1", inputmode: "numeric" },
    });
    input.max = String(maxOf(key, chat));
    input.value = draft[key];
    input.addEventListener("input", () => {
      draft[key] = input.value;
      remember();
    });
    return labelled(label, id, input);
  });
  const instructions = el("textarea", {
    attrs: { id: "global-instructions", rows: "5", spellcheck: "true" },
  });
  instructions.value = draft.instructions;
  const counter = byteCounter(chat.instructions_max_bytes);
  counter.show(draft.instructions);
  instructions.addEventListener("input", () => {
    draft.instructions = instructions.value;
    counter.show(instructions.value);
    remember();
  });
  const save = button("Save chat defaults", () => {
    const budgets = budgetsOf(draft, chat);
    if (typeof budgets === "string") {
      replaceChildren(problem, budgets);
      problem.hidden = false;
      return;
    }
    const change = actions.saveChatDefaults(budgets);
    submit(async (revision) => {
      const saved = await change(revision);
      // Reached only when Rust saved them; a refusal keeps the draft.
      view.chatDraft = null;
      return saved;
    });
  });
  save.classList.add("primary");
  return el(
    "div",
    { class: "chat-defaults" },
    chat.source === "unreadable" ? el("p", { class: "notice", text: DEFAULTS_UNREADABLE }) : null,
    card(
      "Budgets",
      el("div", { class: "budget-fields" }, ...fields),
      el("p", { class: "muted", text: COMPACTION_HELP }),
    ),
    card(
      "Global instructions",
      labelled("Global custom instructions", "global-instructions", instructions),
      el(
        "div",
        { class: "row-actions" },
        counter.element,
        el("span", { class: "muted", text: GLOBAL_INSTRUCTIONS_HELP }),
      ),
    ),
    problem,
    el("div", { class: "row-actions save-row" }, save),
  );
}

/**
 * The Chat defaults page (ADR-0136): the chat budgets, the global custom instructions, then the
 * Git commit identity (ADR-0134), which grants nothing.
 */
export function renderChat(ctx: SectionContext): HTMLElement[] {
  return [
    pageHead("Chat", "Chat defaults", CHAT_DEFAULTS_HELP),
    chatDefaultsBlock(ctx),
    gitIdentityBlock(ctx),
  ];
}

/**
 * One workspace's custom instructions. A draft is kept per workspace until its save succeeds;
 * an empty save removes them.
 */
export function workspaceInstructionsBlock(
  workspace: WorkspaceSettingsView,
  { view, submit, actions }: SectionContext,
): HTMLElement {
  const id = workspace.workspace_id;
  const maxBytes = workspace.instructions_max_bytes;
  const saved = workspace.instructions;
  const problem = el("p", { class: "error", attrs: { role: "alert" } });
  problem.hidden = true;
  const text = view.instructionDrafts.get(id) ?? saved ?? "";
  const box = el("textarea", {
    attrs: { id: `workspace-instructions-${id}`, rows: "5", spellcheck: "true" },
  });
  box.value = text;
  const counter = byteCounter(maxBytes);
  counter.show(text);
  box.addEventListener("input", () => {
    view.instructionDrafts.set(id, box.value);
    counter.show(box.value);
  });
  const save = button("Save instructions", () => {
    const value = box.value;
    // Rust checks again; this only keeps text that cannot be sent from leaving the window.
    if (maxBytes !== null && utf8Length(value) > maxBytes) {
      replaceChildren(problem, workspaceTooLong(maxBytes));
      problem.hidden = false;
      return;
    }
    const change = actions.setWorkspaceInstructions(id, value);
    submit(async (revision) => {
      const result = await change(revision);
      view.instructionDrafts.delete(id);
      return result;
    });
  });
  save.classList.add("primary");
  return el(
    "div",
    { class: "workspace-instructions" },
    settingInfo(
      "Custom instructions",
      WORKSPACE_INSTRUCTIONS_HELP,
      el("label", {
        class: "perm-label card-title",
        text: "Custom instructions",
        attrs: { for: box.id },
      }),
    ),
    box,
    saved === null ? el("p", { class: "notice", text: INSTRUCTIONS_UNREADABLE }) : null,
    counter.element,
    problem,
    el("div", { class: "row-actions" }, save),
  );
}
