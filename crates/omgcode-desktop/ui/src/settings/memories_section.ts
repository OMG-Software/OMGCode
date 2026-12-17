import { button, el, neutralise, replaceChildren } from "../dom";
import { trimLikeRust, utf8Length } from "../format";
import { toIpcError } from "../ipc/errors";
import { settingsApi } from "../ipc/settings_client";
import type { MemoriesView, MemoryDraft, MemoryScopeKind, MemoryView } from "../ipc/types";
import { card, pageHead } from "../ui/cards";
import { emptyLine, facts } from "./parts";

export const MEMORIES_HELP =
  "Memories are facts and preferences that OMGCode sends with later chat requests, to every model connection. Each request carries only the enabled memories that share words with your message, plus the ones marked Always send, up to 12 memories and 8 KiB. A workspace memory reaches that workspace's sessions; a global memory reaches every workspace. Models can propose a memory, but nothing is saved until you approve the exact text in the approvals window. Memories are supporting context, not permissions: they cannot approve or allow anything. Never save passwords, keys, or tokens here.";
export const USE_SWITCH_LABEL = "Send saved memories with chat requests";
export const PROPOSALS_SWITCH_LABEL = "Let models propose memories (each needs your approval)";
export const ADD_LABEL = "Add memory";
export const GLOBAL_WARNING =
  "Global: every workspace's sessions can receive this text, including other projects.";
const SEARCH_LABEL = "Search memories";
const ALL_SCOPES = "all";

export interface MemoriesPage {
  element: HTMLElement;
  /** Reads the memories from Rust again. A draft in the editor is kept. */
  refresh(): void;
}

/** The memory the editor changes, or `null` while it adds a new one. */
interface Editing {
  id: string | null;
  revision: number;
}

/** A scope choice's option value: `global`, or a workspace identifier. */
function scopeValue(scope: MemoryScopeKind, workspaceId: string | null): string {
  return scope === "global" || workspaceId === null ? "global" : workspaceId;
}

/** A change failed after it may have reached the store: read again, never repeat it blindly. */
const UNCONFIRMED = "memory_store_unconfirmed";

/** The byte length Rust checks, after the same trimming. */
function textBytes(text: string): number {
  return utf8Length(trimLikeRust(text));
}

/**
 * The Memories page under Chat (ADR-0169): the two switches, an editor that adds or changes one
 * memory, a search over the saved memories, and one row per memory with Edit, Enable or Disable,
 * and Delete. Delete asks once on the row. The page keeps its own state, which is not part of
 * the settings overview. Memory text is model- or operator-written and is only ever shown as
 * text. Every change returns the whole page from Rust; a change made against an older view is
 * refused as `memory_conflict` and the page reads again.
 */
export function createMemoriesPage(): MemoriesPage {
  let view: MemoriesView | null = null;
  let busy = false;
  let error: string | null = null;
  let editing: Editing | null = null;
  let confirmingDelete: string | null = null;
  // A read asked for while a change or read runs, done once it settles.
  let refreshPending = false;
  // The draft core last escaped, and what it returned. Save waits until the
  // preview is of the draft it would send.
  let previewedDraft: string | null = null;
  let previewedText = "";

  const useSwitch = el("input", {
    attrs: { type: "checkbox", id: "memory-use-switch", "aria-label": USE_SWITCH_LABEL },
  });
  const proposalsSwitch = el("input", {
    attrs: {
      type: "checkbox",
      id: "memory-proposals-switch",
      "aria-label": PROPOSALS_SWITCH_LABEL,
    },
  });
  for (const input of [useSwitch, proposalsSwitch]) {
    input.addEventListener("click", (event) => {
      if (busy) {
        event.preventDefault();
      }
    });
  }
  useSwitch.addEventListener("change", () => {
    const on = useSwitch.checked;
    void run(() => settingsApi.setMemorySwitch("use_memories", on));
  });
  proposalsSwitch.addEventListener("change", () => {
    const on = proposalsSwitch.checked;
    void run(() => settingsApi.setMemorySwitch("proposals", on));
  });

  const addButton = button(ADD_LABEL, () => openEditor(null), { class: "primary" });
  const problem = el("p", { class: "error", attrs: { role: "alert" } });
  const storeProblem = el("p", { class: "error", attrs: { role: "alert" } });

  // The editor: built once, so typing keeps focus across redraws.
  const editorTitle = el("h3", { class: "memory-editor-title" });
  const textInput = el("textarea", {
    attrs: { "aria-label": "Memory text", rows: "4", spellcheck: "true" },
  });
  const counter = el("p", { class: "byte-counter muted", attrs: { "aria-live": "polite" } });
  const scopeSelect = el("select", { attrs: { "aria-label": "Scope" } });
  const globalWarning = el("p", { class: "memory-warning", text: GLOBAL_WARNING });
  const enabledBox = el("input", { attrs: { type: "checkbox", "aria-label": "Enabled" } });
  const alwaysBox = el("input", { attrs: { type: "checkbox", "aria-label": "Always send" } });
  const saveButton = button("Save", () => void save(), { class: "primary" });
  const cancelButton = button("Cancel", () => closeEditor());
  // The saved text of the memory being edited, escaped by core, so a hidden
  // character in a model's approved text shows beside Save.
  const savedPreview = el("p", { class: "memory-saved muted" });
  // The draft as the list will show it, escaped by core, so a hidden
  // character typed or pasted into the draft shows before Save.
  const draftPreview = el("p", { class: "memory-draft-preview muted", attrs: { role: "status" } });
  // Shown when the memory changed or was deleted after the editor opened.
  const staleNote = el("p", { class: "memory-warning", attrs: { role: "status" } });
  const staleButton = button("Use my draft over the change", () => adoptChange());
  textInput.addEventListener("input", () => {
    requestPreview();
    drawEditor();
  });
  scopeSelect.addEventListener("change", () => drawEditor());
  const editor = el(
    "div",
    { class: "memory-editor" },
    editorTitle,
    savedPreview,
    textInput,
    counter,
    el("label", { class: "field" }, el("span", { text: "Scope" }), scopeSelect),
    globalWarning,
    el("label", { class: "switch-row" }, enabledBox, "Enabled"),
    el(
      "label",
      { class: "switch-row" },
      alwaysBox,
      "Always send in its scope, whatever the message says (first in the 12-memory, 8 KiB budget)",
    ),
    staleNote,
    draftPreview,
    el("div", { class: "row-actions save-row" }, staleButton, cancelButton, saveButton),
  );
  editor.hidden = true;

  const search = el("input", {
    attrs: { type: "search", "aria-label": SEARCH_LABEL, placeholder: SEARCH_LABEL },
  });
  const scopeFilter = el("select", { attrs: { "aria-label": "Show" } });
  search.addEventListener("input", () => drawList());
  scopeFilter.addEventListener("change", () => drawList());
  const count = el("p", { class: "muted" });
  const list = el("div", { class: "memory-list" });

  const element = el(
    "div",
    { class: "memories-page" },
    pageHead("Chat", "Memories", MEMORIES_HELP, addButton),
    storeProblem,
    card(
      "Use",
      el("label", { class: "switch-row" }, useSwitch, USE_SWITCH_LABEL),
      el("label", { class: "switch-row" }, proposalsSwitch, PROPOSALS_SWITCH_LABEL),
      el("p", {
        class: "muted",
        text: "Turning memories off keeps every saved memory. Deleting one stops it being sent; copies already sent to a provider are outside OMGCode.",
      }),
    ),
    problem,
    card("Memory", editor),
    card(
      "Saved memories",
      el("div", { class: "memory-filters" }, search, scopeFilter),
      count,
      list,
    ),
  );
  const editorCard = editor.parentElement;

  /**
   * Run one change or read. The result is this call's own: `failure` is its error code, or `null`
   * after a success or when it did not start. A refresh queued meanwhile runs afterwards and keeps
   * this call's error on the page, so it can neither hide the error nor change what the caller
   * sees.
   */
  async function run(
    work: () => Promise<MemoriesView>,
    keepError = false,
  ): Promise<{ done: boolean; failure: string | null }> {
    if (busy) {
      return { done: false, failure: null };
    }
    busy = true;
    if (!keepError) {
      error = null;
    }
    draw();
    let done = false;
    let failed: string | null = null;
    try {
      view = await work();
      done = true;
    } catch (reason) {
      const failure = toIpcError(reason);
      failed = failure.code;
      const shown = `${failure.message} (${failure.code})`;
      // A queued refresh's failure joins the error it was asked to keep, so an add that may have
      // been saved stays reported.
      error = keepError && error !== null ? `${error} ${shown}` : shown;
      // A change made against an older view, or one that may have been saved although its
      // publication failed: show what the store holds now.
      if (
        failure.code === "memory_conflict" ||
        failure.code === "memory_not_found" ||
        failure.code === UNCONFIRMED
      ) {
        try {
          view = await settingsApi.memories();
        } catch {
          // The error above already says what failed.
        }
      }
    }
    busy = false;
    draw();
    if (refreshPending) {
      refreshPending = false;
      void run(settingsApi.memories, true);
    }
    return { done, failure: failed };
  }

  /** The saved memory the editor changes, if it still exists in the view. */
  function editedMemory(): MemoryView | undefined {
    const id = editing?.id ?? null;
    return id === null ? undefined : view?.memories.find((memory) => memory.id === id);
  }

  /**
   * Whether the memory changed or was deleted since the editor opened. Save is then refused by
   * Rust, so the editor says so and waits for the operator's choice.
   */
  function editorStale(): boolean {
    // A list that could not be read says nothing about the memory: it is neither changed nor
    // deleted until a read succeeds, and Save stays off meanwhile.
    if (editing === null || editing.id === null || view === null || view.error !== null) {
      return false;
    }
    return editedMemory()?.revision !== editing.revision;
  }

  /**
   * The operator's explicit choice after a change: keep the draft and save it over the memory's
   * current revision, or, once it was deleted, save the draft as a new memory.
   */
  function adoptChange(): void {
    if (editing === null || busy || view === null || view.error !== null) {
      return;
    }
    const current = editedMemory();
    editing =
      current === undefined
        ? { id: null, revision: 0 }
        : { id: current.id, revision: current.revision };
    draw();
    textInput.focus();
  }

  function workspaceName(workspaceId: string | null): string {
    const found = view?.workspaces.find((workspace) => workspace.workspace_id === workspaceId);
    return found === undefined ? "Unregistered workspace" : found.folder_display;
  }

  function scopeLabel(memory: MemoryView): string {
    if (memory.scope === "global") {
      return "Global";
    }
    const name = workspaceName(memory.workspace_id);
    return memory.workspace_registered ? `Workspace: ${name}` : `${name} (never sent)`;
  }

  function fillScopeOptions(select: HTMLSelectElement, keep: MemoryView | null): void {
    const options: HTMLOptionElement[] = [
      el("option", { text: "Global", attrs: { value: "global" } }),
    ];
    for (const workspace of view?.workspaces ?? []) {
      options.push(
        el("option", {
          text: `Workspace: ${workspace.folder_display}`,
          attrs: { value: workspace.workspace_id },
        }),
      );
    }
    // An edit may keep a scope whose workspace is no longer offered.
    if (
      keep !== null &&
      keep.workspace_id !== null &&
      !options.some((option) => option.value === keep.workspace_id)
    ) {
      options.push(
        el("option", {
          text: `${workspaceName(keep.workspace_id)} (never sent)`,
          attrs: { value: keep.workspace_id },
        }),
      );
    }
    replaceChildren(select, ...options);
  }

  function openEditor(memory: MemoryView | null): void {
    if (busy || view === null || view.error !== null) {
      return;
    }
    editing =
      memory === null ? { id: null, revision: 0 } : { id: memory.id, revision: memory.revision };
    fillScopeOptions(scopeSelect, memory);
    textInput.value = memory?.text ?? "";
    scopeSelect.value = memory === null ? "global" : scopeValue(memory.scope, memory.workspace_id);
    enabledBox.checked = memory?.enabled ?? true;
    alwaysBox.checked = memory?.always ?? false;
    requestPreview();
    draw();
    textInput.focus();
  }

  /** Ask core for the current draft's list text, unless it is already shown. */
  function requestPreview(): void {
    const text = textInput.value;
    if (text === previewedDraft) {
      return;
    }
    // Core trims before it checks or saves, so only the trimmed text is sent and bounded: blank
    // lines around a valid memory never make it unsavable.
    const trimmed = trimLikeRust(text);
    const limit = (view?.max_text_bytes ?? 0) * 4;
    if (trimmed.length === 0 || utf8Length(trimmed) > limit) {
      // Nothing to save, or too long to save: Save is off either way.
      previewedDraft = null;
      previewedText = "";
      return;
    }
    settingsApi.previewMemory(trimmed).then(
      (preview) => {
        // A reply for an older draft is dropped; the newer one is asked for.
        if (textInput.value === text) {
          previewedDraft = text;
          previewedText = preview.display_text;
          drawEditor();
        }
      },
      () => {
        // Without a preview Save stays off; the next edit asks again.
      },
    );
  }

  function closeEditor(): void {
    if (busy) {
      return;
    }
    editing = null;
    draw();
    addButton.focus();
  }

  function draft(): MemoryDraft {
    const choice = scopeSelect.value;
    return choice === "global"
      ? {
          scope: "global",
          workspace_id: null,
          text: trimLikeRust(textInput.value),
          enabled: enabledBox.checked,
          always: alwaysBox.checked,
        }
      : {
          scope: "workspace",
          workspace_id: choice,
          text: trimLikeRust(textInput.value),
          enabled: enabledBox.checked,
          always: alwaysBox.checked,
        };
  }

  async function save(): Promise<void> {
    const target = editing;
    if (target === null || busy) {
      return;
    }
    const fields = draft();
    const { done: saved, failure } = await run(() =>
      target.id === null
        ? settingsApi.addMemory(fields)
        : settingsApi.updateMemory(target.id, target.revision, fields),
    );
    // An add that may have been saved is not offered again: the list now shows whether it was.
    // An edit's revision check refuses a repeat, and a saved one shows as a change.
    if (saved || (failure === UNCONFIRMED && target.id === null)) {
      editing = null;
      draw();
      addButton.focus();
    }
  }

  function toggle(memory: MemoryView): void {
    void run(() =>
      settingsApi.updateMemory(memory.id, memory.revision, {
        scope: memory.scope,
        workspace_id: memory.workspace_id,
        text: memory.text,
        enabled: !memory.enabled,
        always: memory.always,
      }),
    );
  }

  function remove(memory: MemoryView): void {
    confirmingDelete = null;
    void run(() => settingsApi.deleteMemory(memory.id, memory.revision));
  }

  function matches(memory: MemoryView, words: string[], scope: string): boolean {
    if (scope !== ALL_SCOPES && scopeValue(memory.scope, memory.workspace_id) !== scope) {
      return false;
    }
    const haystack = `${memory.text}\n${scopeLabel(memory)}`.toLowerCase();
    return words.every((word) => haystack.includes(word));
  }

  function memoryRow(memory: MemoryView): HTMLElement {
    const body = el("p", { class: "memory-text", text: memory.display_text });
    const details = facts([
      ["Scope", scopeLabel(memory)],
      ["Source", memory.source === "operator" ? "Added by you" : "Model proposal you approved"],
      [
        "State",
        `${memory.enabled ? "Enabled" : "Disabled"}${memory.always ? ", always sent" : ""}`,
      ],
      ["Revision", String(memory.revision)],
      ["Updated", memory.updated_at],
    ]);
    const short = neutralise(memory.display_text.slice(0, 40));
    const actions = el("div", { class: "row-actions" });
    if (confirmingDelete === memory.id) {
      actions.append(
        el("span", { class: "memory-warning", text: "Delete this memory?" }),
        button("Keep", () => {
          confirmingDelete = null;
          drawList();
        }),
        button("Delete", () => remove(memory), { class: "danger" }),
      );
    } else {
      const edit = button("Edit", () => openEditor(memory));
      edit.setAttribute("aria-label", `Edit memory: ${short}`);
      const state = button(memory.enabled ? "Disable" : "Enable", () => toggle(memory));
      state.setAttribute("aria-label", `${memory.enabled ? "Disable" : "Enable"} memory: ${short}`);
      const del = button("Delete", () => {
        confirmingDelete = memory.id;
        drawList();
      });
      del.setAttribute("aria-label", `Delete memory: ${short}`);
      actions.append(edit, state, del);
    }
    // No row change starts while another change is saved.
    for (const control of Array.from(actions.querySelectorAll("button"))) {
      control.disabled = busy;
    }
    const item = el("li", { class: memory.enabled ? "row memory-row" : "row memory-row disabled" });
    item.append(el("div", { class: "row-body" }, body, details, actions));
    return item;
  }

  function drawList(): void {
    if (view === null) {
      replaceChildren(list);
      count.textContent = "";
      return;
    }
    const chosen = scopeFilter.value;
    const filterOptions: HTMLOptionElement[] = [
      el("option", { text: "All scopes", attrs: { value: ALL_SCOPES } }),
      el("option", { text: "Global", attrs: { value: "global" } }),
      ...view.workspaces.map((workspace) =>
        el("option", {
          text: `Workspace: ${workspace.folder_display}`,
          attrs: { value: workspace.workspace_id },
        }),
      ),
    ];
    replaceChildren(scopeFilter, ...filterOptions);
    scopeFilter.value = filterOptions.some((option) => option.value === chosen)
      ? chosen
      : ALL_SCOPES;
    const words = search.value
      .toLowerCase()
      .split(/\s+/)
      .filter((word) => word.length > 0);
    const shown = view.memories.filter((memory) => matches(memory, words, scopeFilter.value));
    count.textContent = `${shown.length} of ${view.memories.length} memories shown (at most ${view.max_memories} can be saved).`;
    replaceChildren(
      list,
      view.memories.length === 0
        ? emptyLine("No memories are saved.")
        : shown.length === 0
          ? emptyLine("No memory matches.")
          : el("ul", { class: "row-list" }, ...shown.map(memoryRow)),
    );
  }

  function drawEditor(): void {
    // While a change is saved, the draft it took stays as it was sent.
    for (const control of [textInput, scopeSelect, enabledBox, alwaysBox]) {
      control.disabled = busy;
    }
    cancelButton.disabled = busy;
    staleButton.disabled = busy;
    const open = editing !== null;
    editor.hidden = !open;
    if (editorCard !== null) {
      editorCard.hidden = !open;
    }
    if (!open || view === null) {
      return;
    }
    editorTitle.textContent = editing?.id === null ? "Add a memory" : "Edit memory";
    const current = editedMemory();
    savedPreview.textContent = current === undefined ? "" : `Saved text: ${current.display_text}`;
    savedPreview.hidden = current === undefined;
    const stale = editorStale();
    staleNote.textContent = !stale
      ? ""
      : current === undefined
        ? "This memory was deleted after you opened it. Your draft is kept."
        : "This memory changed after you opened it. Its saved text is shown above; your draft is kept.";
    staleNote.hidden = !stale;
    staleButton.hidden = !stale;
    staleButton.textContent =
      current === undefined ? "Add my draft as a new memory" : "Use my draft over the change";
    const bytes = textBytes(textInput.value);
    counter.textContent = `${bytes} of ${view.max_text_bytes} bytes`;
    counter.classList.toggle("over", bytes > view.max_text_bytes);
    globalWarning.hidden = scopeSelect.value !== "global";
    const previewed = previewedDraft === textInput.value;
    draftPreview.textContent = previewed ? `Will be saved as: ${previewedText}` : "";
    draftPreview.hidden = !previewed;
    saveButton.disabled =
      view.error !== null || stale || !previewed || bytes === 0 || bytes > view.max_text_bytes;
  }

  function draw(): void {
    const usable = view !== null && view.error === null;
    if (!busy) {
      useSwitch.disabled = !usable;
      proposalsSwitch.disabled = !usable;
      addButton.disabled = !usable;
    }
    for (const control of [useSwitch, proposalsSwitch, addButton, saveButton]) {
      control.setAttribute("aria-disabled", String(busy || control.disabled));
    }
    useSwitch.checked = view?.use_memories ?? false;
    proposalsSwitch.checked = view?.proposals ?? false;
    const storeError = view?.error ?? null;
    storeProblem.textContent =
      storeError === null
        ? ""
        : `The memory store cannot be read, so chat runs without memories: ${storeError.message} (${storeError.code})`;
    storeProblem.hidden = storeError === null;
    problem.textContent = error ?? "";
    problem.hidden = error === null;
    drawEditor();
    drawList();
  }

  draw();
  return {
    element,
    refresh() {
      if (busy) {
        refreshPending = true;
        return;
      }
      void run(settingsApi.memories);
    },
  };
}
