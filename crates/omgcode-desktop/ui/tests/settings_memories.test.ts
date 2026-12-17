import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setInvoker } from "../src/ipc/client";
import type { MemoriesView, MemoryView } from "../src/ipc/types";
import { HOSTILE } from "../src/mock/fixtures";
import {
  ADD_LABEL,
  createMemoriesPage,
  GLOBAL_WARNING,
  PROPOSALS_SWITCH_LABEL,
  USE_SWITCH_LABEL,
} from "../src/settings/memories_section";
import { buttonByText, choose, installFakeIpc, mountRoot, rejection, settle } from "./helpers";

const WORKSPACE = "11111111-1111-4111-8111-111111111111";

function memory(overrides: Partial<MemoryView> = {}): MemoryView {
  const text = overrides.text ?? "Prefer metric units.";
  return {
    display_text: overrides.display_text ?? text,
    id: "22222222-2222-4222-8222-222222222222",
    revision: 1,
    scope: "global",
    workspace_id: null,
    workspace_registered: false,
    text,
    enabled: true,
    always: false,
    source: "operator",
    source_session_id: null,
    created_at: "2026-12-01T10:00:00Z",
    updated_at: "2026-12-01T10:00:00Z",
    ...overrides,
  };
}

function page(overrides: Partial<MemoriesView> = {}): MemoriesView {
  return {
    use_memories: true,
    proposals: true,
    error: null,
    workspaces: [{ workspace_id: WORKSPACE, folder_display: "/home/dev/app" }],
    memories: [],
    max_text_bytes: 2048,
    max_memories: 500,
    ...overrides,
  };
}

function switchNamed(root: ParentNode, label: string): HTMLInputElement {
  const found = root.querySelector<HTMLInputElement>(`input[aria-label="${label}"]`);
  if (found === null) {
    throw new Error(`No switch ${label}`);
  }
  return found;
}

let memoriesPage: ReturnType<typeof createMemoriesPage> | null = null;

async function mount(view: MemoriesView, handlers = {}) {
  const ipc = installFakeIpc({
    settings_memories: () => view,
    // Core's escape, for the characters these tests use.
    settings_memory_preview: (args: Record<string, unknown>) => ({
      display_text: String(args.text).replaceAll("\u200B", "\\u{200b}"),
    }),
    ...handlers,
  });
  const root = mountRoot();
  const memories = createMemoriesPage();
  memoriesPage = memories;
  root.append(memories.element);
  memories.refresh();
  await settle();
  return { ipc, root };
}

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  setInvoker(null);
  vi.useRealTimers();
  document.body.replaceChildren();
});

describe("the Memories page (ADR-0169)", () => {
  it("shows both switches and sends only the one changed", async () => {
    const { ipc, root } = await mount(page({ proposals: false }), {
      settings_set_memory_switches: () => page({ use_memories: false, proposals: false }),
    });
    const use = switchNamed(root, USE_SWITCH_LABEL);
    expect(use.checked).toBe(true);
    expect(switchNamed(root, PROPOSALS_SWITCH_LABEL).checked).toBe(false);

    use.click();
    await settle();
    expect(ipc.callsTo("settings_set_memory_switches")).toEqual([
      {
        command: "settings_set_memory_switches",
        args: { use_memories: false, proposals: null },
      },
    ]);
    expect(use.checked).toBe(false);
  });

  it("adds a workspace memory and warns only while Global is chosen", async () => {
    const saved = memory({
      scope: "workspace",
      workspace_id: WORKSPACE,
      workspace_registered: true,
    });
    const { ipc, root } = await mount(page(), {
      settings_memory_add: () => page({ memories: [saved] }),
    });
    buttonByText(root, ADD_LABEL).click();
    const text = root.querySelector<HTMLTextAreaElement>('textarea[aria-label="Memory text"]');
    const scope = root.querySelector<HTMLSelectElement>('select[aria-label="Scope"]');
    if (text === null || scope === null) {
      throw new Error("no editor");
    }
    const warning = Array.from(root.querySelectorAll("p")).find(
      (node) => node.textContent === GLOBAL_WARNING,
    );
    expect(warning?.hidden).toBe(false);
    expect(buttonByText(root, "Save").disabled).toBe(true);

    text.value = "  Production storage is PostgreSQL. ";
    text.dispatchEvent(new Event("input"));
    choose(scope, WORKSPACE);
    expect(warning?.hidden).toBe(true);
    // Save waits for core's preview of the draft.
    await settle();
    buttonByText(root, "Save").click();
    await settle();

    expect(ipc.callsTo("settings_memory_add")[0]?.args).toEqual({
      scope: "workspace",
      workspace_id: WORKSPACE,
      // Sent as core will save it: trimmed.
      text: "Production storage is PostgreSQL.",
      enabled: true,
      always: false,
    });
    expect(root.querySelector(".memory-editor")?.hasAttribute("hidden")).toBe(true);
    expect(root.querySelector(".memory-text")?.textContent).toBe("Prefer metric units.");
    expect(root.textContent).toContain("Workspace: /home/dev/app");
  });

  it("edits, disables, and deletes against the shown revision", async () => {
    const shown = memory({ revision: 4 });
    const { ipc, root } = await mount(page({ memories: [shown] }), {
      settings_memory_update: () => page({ memories: [{ ...shown, revision: 5 }] }),
      settings_memory_delete: () => page(),
    });
    buttonByText(root, "Disable").click();
    await settle();
    expect(ipc.callsTo("settings_memory_update")[0]?.args).toEqual({
      id: shown.id,
      revision: 4,
      scope: "global",
      workspace_id: null,
      text: shown.text,
      enabled: false,
      always: false,
    });

    // Delete asks once on the row before it sends anything.
    buttonByText(root, "Delete").click();
    await settle();
    expect(ipc.callsTo("settings_memory_delete")).toHaveLength(0);
    expect(root.textContent).toContain("Delete this memory?");
    const confirm = Array.from(root.querySelectorAll("button")).find(
      (node) => node.textContent === "Delete" && node.classList.contains("danger"),
    );
    confirm?.click();
    await settle();
    expect(ipc.callsTo("settings_memory_delete")[0]?.args).toEqual({ id: shown.id, revision: 5 });
    expect(root.textContent).toContain("No memories are saved.");
  });

  it("reads again after a conflict and says why", async () => {
    const shown = memory();
    const newer = memory({ revision: 2, text: "Prefer SI units." });
    let reads = 0;
    const { root } = await mount(page({ memories: [shown] }), {
      settings_memories: () => {
        reads += 1;
        return reads === 1 ? page({ memories: [shown] }) : page({ memories: [newer] });
      },
      settings_memory_update: () => rejection("memory_conflict", "The memory changed."),
    });
    buttonByText(root, "Disable").click();
    await settle();
    expect(root.querySelector('[role="alert"]:not([hidden])')?.textContent).toBe(
      "The memory changed. (memory_conflict)",
    );
    expect(root.querySelector(".memory-text")?.textContent).toBe("Prefer SI units.");
  });

  it("cancels an open editor and keeps a memory when delete is not confirmed", async () => {
    const { ipc, root } = await mount(page({ memories: [memory()] }));
    buttonByText(root, ADD_LABEL).click();
    expect(root.querySelector(".memory-editor")?.hasAttribute("hidden")).toBe(false);
    buttonByText(root, "Cancel").click();
    expect(root.querySelector(".memory-editor")?.hasAttribute("hidden")).toBe(true);
    expect(document.activeElement).toBe(buttonByText(root, ADD_LABEL));

    buttonByText(root, "Delete").click();
    expect(root.textContent).toContain("Delete this memory?");
    buttonByText(root, "Keep").click();
    expect(root.textContent).not.toContain("Delete this memory?");
    expect(ipc.callsTo("settings_memory_delete")).toHaveLength(0);
  });

  it("edits a memory whose workspace is no longer registered without moving it", async () => {
    const gone = "44444444-4444-4444-8444-444444444444";
    const shown = memory({ revision: 3, scope: "workspace", workspace_id: gone });
    const { ipc, root } = await mount(page({ memories: [shown] }), {
      settings_memory_update: () => page({ memories: [{ ...shown, revision: 4 }] }),
    });
    expect(root.textContent).toContain("Unregistered workspace (never sent)");
    buttonByText(root, "Edit").click();
    expect(root.querySelector(".memory-editor-title")?.textContent).toBe("Edit memory");
    const scope = root.querySelector<HTMLSelectElement>('select[aria-label="Scope"]');
    expect(scope?.value).toBe(gone);
    expect(Array.from(scope?.options ?? []).map((option) => option.textContent)).toEqual([
      "Global",
      "Workspace: /home/dev/app",
      "Unregistered workspace (never sent)",
    ]);
    // Save waits for core's preview of the draft.
    await settle();
    buttonByText(root, "Save").click();
    await settle();
    expect(ipc.callsTo("settings_memory_update")[0]?.args).toEqual({
      id: shown.id,
      revision: 3,
      scope: "workspace",
      workspace_id: gone,
      text: shown.text,
      enabled: true,
      always: false,
    });
  });

  it("shows core's escaped text in the list and beside Save, and edits the saved text", async () => {
    const shown = memory({
      text: "Prefer\u200B SI units.",
      display_text: "Prefer\\u{200b} SI units.",
    });
    const { root } = await mount(page({ memories: [shown] }));
    expect(root.querySelector(".memory-text")?.textContent).toBe("Prefer\\u{200b} SI units.");
    expect(buttonByText(root, "Edit").getAttribute("aria-label")).toContain("\\u{200b}");
    buttonByText(root, "Edit").click();
    expect(root.querySelector(".memory-saved")?.textContent).toBe(
      "Saved text: Prefer\\u{200b} SI units.",
    );
    const text = root.querySelector<HTMLTextAreaElement>('textarea[aria-label="Memory text"]');
    expect(text?.value).toBe("Prefer\u200B SI units.");
  });

  it("shows core's escape of the draft beside Save and waits for it", async () => {
    const { ipc, root } = await mount(page());
    buttonByText(root, ADD_LABEL).click();
    const text = root.querySelector<HTMLTextAreaElement>('textarea[aria-label="Memory text"]');
    if (text === null) {
      throw new Error("no editor");
    }
    text.value = "Prefer\u200B SI units.";
    text.dispatchEvent(new Event("input"));
    // Until core answers for this draft, Save is off and nothing is shown.
    expect(buttonByText(root, "Save").disabled).toBe(true);
    await settle();
    expect(ipc.callsTo("settings_memory_preview").at(-1)?.args).toEqual({
      text: "Prefer\u200B SI units.",
    });
    expect(root.querySelector(".memory-draft-preview")?.textContent).toBe(
      "Will be saved as: Prefer\\u{200b} SI units.",
    );
    expect(buttonByText(root, "Save").disabled).toBe(false);
    // A newer draft needs its own preview.
    text.value = "Prefer SI units.";
    text.dispatchEvent(new Event("input"));
    expect(buttonByText(root, "Save").disabled).toBe(true);
    expect(root.querySelector(".memory-draft-preview")?.hasAttribute("hidden")).toBe(true);
    await settle();
    expect(buttonByText(root, "Save").disabled).toBe(false);
  });

  it("keeps a stale draft until the operator chooses to save it over the change", async () => {
    const shown = memory({ revision: 1 });
    const changed = memory({ revision: 2, enabled: false, text: "Prefer SI units." });
    const { ipc, root } = await mount(page({ memories: [shown] }), {
      settings_memory_update: (args: Record<string, unknown>) =>
        args.revision === 2
          ? page({ memories: [{ ...changed, revision: 3, text: "My draft." }] })
          : page({ memories: [changed] }),
    });
    buttonByText(root, "Edit").click();
    const text = root.querySelector<HTMLTextAreaElement>('textarea[aria-label="Memory text"]');
    if (text === null) {
      throw new Error("no editor");
    }
    text.value = "My draft.";
    text.dispatchEvent(new Event("input"));
    // The row's Disable changes the memory while the editor is open.
    buttonByText(root, "Disable").click();
    await settle();
    expect(root.textContent).toContain("This memory changed after you opened it.");
    expect(buttonByText(root, "Save").disabled).toBe(true);
    expect(text.value).toBe("My draft.");

    buttonByText(root, "Use my draft over the change").click();
    expect(buttonByText(root, "Save").disabled).toBe(false);
    // Save waits for core's preview of the draft.
    await settle();
    buttonByText(root, "Save").click();
    await settle();
    expect(ipc.callsTo("settings_memory_update").at(-1)?.args).toMatchObject({
      revision: 2,
      text: "My draft.",
    });
    expect(root.querySelector(".memory-editor")?.hasAttribute("hidden")).toBe(true);
  });

  it("offers a deleted memory's draft as a new memory", async () => {
    const shown = memory();
    let reads = 0;
    const { ipc, root } = await mount(page({ memories: [shown] }), {
      settings_memories: () => {
        reads += 1;
        return reads === 1 ? page({ memories: [shown] }) : page();
      },
      settings_memory_update: () => rejection("memory_not_found", "No memory has this id."),
      settings_memory_add: () => page({ memories: [memory({ text: "Prefer metric units." })] }),
    });
    buttonByText(root, "Edit").click();
    // Save waits for core's preview of the draft.
    await settle();
    buttonByText(root, "Save").click();
    await settle();
    expect(root.textContent).toContain("This memory was deleted after you opened it.");
    buttonByText(root, "Add my draft as a new memory").click();
    // Save waits for core's preview of the draft.
    await settle();
    buttonByText(root, "Save").click();
    await settle();
    expect(ipc.callsTo("settings_memory_add")).toHaveLength(1);
  });

  it("locks the editor while a save runs and reads again after a refresh asked meanwhile", async () => {
    let finish: (view: MemoriesView) => void = () => undefined;
    const { ipc, root } = await mount(page({ memories: [memory()] }), {
      settings_memory_add: () =>
        new Promise<MemoriesView>((resolve) => {
          finish = resolve;
        }),
    });
    buttonByText(root, ADD_LABEL).click();
    const text = root.querySelector<HTMLTextAreaElement>('textarea[aria-label="Memory text"]');
    if (text === null) {
      throw new Error("no editor");
    }
    text.value = "Use tabs.";
    text.dispatchEvent(new Event("input"));
    // Save waits for core's preview of the draft.
    await settle();
    buttonByText(root, "Save").click();
    await settle();
    expect(text.disabled).toBe(true);
    expect(buttonByText(root, "Cancel").disabled).toBe(true);
    expect(buttonByText(root, "Edit").disabled).toBe(true);
    // A refresh asked for now waits for the save.
    const reads = ipc.callsTo("settings_memories").length;
    memoriesPage?.refresh();
    expect(ipc.callsTo("settings_memories")).toHaveLength(reads);
    finish(
      page({
        memories: [
          memory(),
          memory({ id: "33333333-3333-4333-8333-333333333333", text: "Use tabs." }),
        ],
      }),
    );
    await settle();
    expect(ipc.callsTo("settings_memories")).toHaveLength(reads + 1);
    expect(text.disabled).toBe(false);
  });

  it("filters by words and by scope", async () => {
    const { root } = await mount(
      page({
        memories: [
          memory(),
          memory({
            id: "33333333-3333-4333-8333-333333333333",
            scope: "workspace",
            workspace_id: WORKSPACE,
            workspace_registered: true,
            text: "Run cargo with --locked.",
          }),
        ],
      }),
    );
    const search = root.querySelector<HTMLInputElement>('input[type="search"]');
    const filter = root.querySelector<HTMLSelectElement>('select[aria-label="Show"]');
    if (search === null || filter === null) {
      throw new Error("no filters");
    }
    search.value = "CARGO";
    search.dispatchEvent(new Event("input"));
    expect(Array.from(root.querySelectorAll(".memory-text")).map((n) => n.textContent)).toEqual([
      "Run cargo with --locked.",
    ]);
    search.value = "";
    search.dispatchEvent(new Event("input"));
    choose(filter, "global");
    expect(Array.from(root.querySelectorAll(".memory-text")).map((n) => n.textContent)).toEqual([
      "Prefer metric units.",
    ]);
  });

  it("reads again and closes an add that may have been saved", async () => {
    const saved = memory();
    let stored: MemoryView[] = [];
    const { ipc, root } = await mount(page(), {
      settings_memories: () => page({ memories: stored }),
      settings_memory_add: () => {
        stored = [saved];
        return rejection("memory_store_unconfirmed", "The change may have been saved.");
      },
    });
    buttonByText(root, ADD_LABEL).click();
    const text = root.querySelector<HTMLTextAreaElement>('textarea[aria-label="Memory text"]');
    if (text === null) {
      throw new Error("no editor");
    }
    text.value = "Prefer metric units.";
    text.dispatchEvent(new Event("input"));
    await settle();
    buttonByText(root, "Save").click();
    await settle();
    // The page shows the saved memory and the failure, and Save is not offered again.
    expect(root.textContent).toContain("The change may have been saved.");
    expect(root.querySelector('textarea[aria-label="Memory text"]')?.closest("[hidden]")).not.toBe(
      null,
    );
    expect(root.querySelectorAll(".row-list li")).toHaveLength(1);
    expect(ipc.callsTo("settings_memory_add")).toHaveLength(1);
  });

  it("keeps an unconfirmed add closed and its error shown when a refresh was queued", async () => {
    const saved = memory();
    let stored: MemoryView[] = [];
    const { ipc, root } = await mount(page(), {
      settings_memories: () => page({ memories: stored }),
      settings_memory_add: () => {
        stored = [saved];
        // The window asks for a read while the add runs.
        memoriesPage?.refresh();
        return rejection("memory_store_unconfirmed", "The change may have been saved.");
      },
    });
    buttonByText(root, ADD_LABEL).click();
    const text = root.querySelector<HTMLTextAreaElement>('textarea[aria-label="Memory text"]');
    if (text === null) {
      throw new Error("no editor");
    }
    text.value = "Prefer metric units.";
    text.dispatchEvent(new Event("input"));
    await settle();
    buttonByText(root, "Save").click();
    await settle();
    await settle();
    // The queued read ran, but the add's outcome and error stand.
    expect(ipc.callsTo("settings_memories").length).toBeGreaterThanOrEqual(3);
    expect(root.textContent).toContain("The change may have been saved.");
    expect(root.querySelector('textarea[aria-label="Memory text"]')?.closest("[hidden]")).not.toBe(
      null,
    );
    expect(root.querySelectorAll(".row-list li")).toHaveLength(1);
    expect(ipc.callsTo("settings_memory_add")).toHaveLength(1);
  });

  it("keeps an unconfirmed add's error when the queued refresh fails too", async () => {
    let reads = 0;
    const { ipc, root } = await mount(page(), {
      settings_memories: () => {
        reads += 1;
        // The first read mounts the page and the second follows the add; the queued one fails.
        return reads <= 2 ? page() : rejection("busy", "The settings store is busy.");
      },
      settings_memory_add: () => {
        memoriesPage?.refresh();
        return rejection("memory_store_unconfirmed", "The change may have been saved.");
      },
    });
    buttonByText(root, ADD_LABEL).click();
    const text = root.querySelector<HTMLTextAreaElement>('textarea[aria-label="Memory text"]');
    if (text === null) {
      throw new Error("no editor");
    }
    text.value = "Prefer metric units.";
    text.dispatchEvent(new Event("input"));
    await settle();
    buttonByText(root, "Save").click();
    await settle();
    await settle();
    expect(reads).toBe(3);
    expect(root.textContent).toContain("The change may have been saved.");
    expect(root.textContent).toContain("The settings store is busy.");
    expect(ipc.callsTo("settings_memory_add")).toHaveLength(1);
  });

  it("previews and saves the trimmed draft, so blank padding never blocks Save", async () => {
    const { ipc, root } = await mount(page(), {
      settings_memory_add: () => page({ memories: [memory({ text: "x".repeat(2048) })] }),
    });
    buttonByText(root, ADD_LABEL).click();
    const text = root.querySelector<HTMLTextAreaElement>('textarea[aria-label="Memory text"]');
    if (text === null) {
      throw new Error("no editor");
    }
    text.value = `${"\n".repeat(7000)}${"x".repeat(2048)}  `;
    text.dispatchEvent(new Event("input"));
    await settle();
    expect(ipc.callsTo("settings_memory_preview")[0]?.args).toEqual({ text: "x".repeat(2048) });
    expect(buttonByText(root, "Save").disabled).toBe(false);
    buttonByText(root, "Save").click();
    await settle();
    expect(ipc.callsTo("settings_memory_add")[0]?.args).toMatchObject({ text: "x".repeat(2048) });
  });

  it("never takes an unreadable list for a deleted memory", async () => {
    const shown = memory();
    let readable = true;
    const { ipc, root } = await mount(page({ memories: [shown] }), {
      settings_memories: () =>
        readable
          ? page({ memories: [shown] })
          : page({ error: { code: "memory_store_busy", message: "The store is busy." } }),
    });
    buttonByText(root, "Edit").click();
    await settle();
    expect(buttonByText(root, "Save").disabled).toBe(false);
    readable = false;
    memoriesPage?.refresh();
    await settle();
    // The memory's absence from an unreadable list proves nothing: no deletion, no recovery,
    // and no Save until a read succeeds.
    expect(root.textContent).not.toContain("was deleted after you opened it");
    const offers = Array.from(root.querySelectorAll("button")).filter(
      (node) => !node.hidden && node.textContent === "Add my draft as a new memory",
    );
    expect(offers).toHaveLength(0);
    expect(buttonByText(root, "Save").disabled).toBe(true);
    readable = true;
    memoriesPage?.refresh();
    await settle();
    expect(buttonByText(root, "Save").disabled).toBe(false);
    expect(ipc.callsTo("settings_memory_add")).toHaveLength(0);
  });

  it("counts the draft's bytes after the trim Rust applies", async () => {
    const { root } = await mount(page());
    buttonByText(root, ADD_LABEL).click();
    const text = root.querySelector<HTMLTextAreaElement>('textarea[aria-label="Memory text"]');
    if (text === null) {
      throw new Error("no editor");
    }
    // Rust trims U+0085 and keeps U+FEFF; JavaScript's trim does the opposite.
    text.value = `\u0085${"x".repeat(2048)}`;
    text.dispatchEvent(new Event("input"));
    await settle();
    expect(root.textContent).toContain("2048 of 2048 bytes");
    expect(buttonByText(root, "Save").disabled).toBe(false);
    text.value = `\uFEFF${"x".repeat(2046)}`;
    text.dispatchEvent(new Event("input"));
    await settle();
    expect(root.textContent).toContain("2049 of 2048 bytes");
    expect(buttonByText(root, "Save").disabled).toBe(true);
  });

  it("shows an unreadable store and offers no change", async () => {
    const { root } = await mount(
      page({ error: { code: "memory_store_damaged", message: "The file is not valid." } }),
    );
    expect(root.textContent).toContain("chat runs without memories");
    expect(buttonByText(root, ADD_LABEL).disabled).toBe(true);
    expect(switchNamed(root, USE_SWITCH_LABEL).disabled).toBe(true);
  });

  it("shows hostile memory text as inert text", async () => {
    const { root } = await mount(
      page({
        memories: [memory({ text: `${HOSTILE.img} ${HOSTILE.rtl}`, source: "model_proposal" })],
      }),
    );
    expect(root.querySelector("img")).toBeNull();
    expect(root.querySelector(".memory-text")?.textContent).toContain("<img");
    expect(root.textContent).toContain("Model proposal you approved");
    const label = buttonByText(root, "Edit").getAttribute("aria-label") ?? "";
    expect(label).not.toMatch(/[\u202a-\u202e\u2066-\u2069]/);
  });
});
