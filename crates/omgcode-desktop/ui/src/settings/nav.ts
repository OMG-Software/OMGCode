import { button, el, neutralise, replaceChildren } from "../dom";
import { navEntry } from "../ui/cards";
import { brandMark, type IconName, icon } from "../ui/icons";
import type { SectionId } from "./context";

/** One page entry in the navigation: its section, label, and icon. */
type Entry = readonly [id: SectionId, label: string, icon: IconName];

/** The Chat group, before the workspaces (ADR-0136). */
const CHAT_ENTRIES: ReadonlyArray<Entry> = [
  ["connections", "Connections", "plug"],
  ["chat", "Chat defaults", "settings"],
  ["memories", "Memories", "bookmark"],
];
/** The entry after the workspace list that shows every workspace. */
const ALL_WORKSPACES: Entry = ["workspaces", "All workspaces", "list"];
/**
 * The System group, after the workspaces. Source control holds the accounts that Git, gh, and
 * reviews use (ADR-0149).
 */
const SYSTEM_ENTRIES: ReadonlyArray<Entry> = [
  ["toolchains", "Toolchains", "tool"],
  ["skills", "Skills", "skills"],
  ["grants", "Sandbox grants", "shield"],
  ["source_control", "Source control", "gitStatus"],
  ["updates", "Updates", "package"],
];
/** The Reviews group, after System (ADR-0142): the skills that tell the model how to review. */
const REVIEW_ENTRIES: ReadonlyArray<Entry> = [["review_skills", "Review skills", "eye"]];

/** Every page entry in the order the navigation lists them, workspaces aside. */
export const SECTIONS: ReadonlyArray<readonly [SectionId, string]> = [
  ...CHAT_ENTRIES,
  ALL_WORKSPACES,
  ...SYSTEM_ENTRIES,
  ...REVIEW_ENTRIES,
].map(([id, label]) => [id, label] as const);

/** The heading that opens each page, by section: the group it belongs to. */
export const GROUP_OF: Readonly<Record<SectionId, string>> = {
  connections: "Chat",
  chat: "Chat",
  memories: "Chat",
  workspaces: "Workspaces",
  toolchains: "System",
  skills: "System",
  grants: "System",
  source_control: "System",
  updates: "System",
  review_skills: "Reviews",
};

/** What the navigation shows; the window keeps the state and passes it on every draw. */
export interface NavState {
  section: SectionId;
  /** Whether a workspace, not the All workspaces page, is the page shown. */
  workspacePage: boolean;
  workspaceId: string | null;
  /** Whether the workspace list under Workspaces is open. */
  expanded: boolean;
  workspaces: ReadonlyArray<{ id: string; label: string }>;
}

export interface NavHandlers {
  onSelect(id: SectionId): void;
  onSelectWorkspace(id: string): void;
  onToggleWorkspaces(): void;
  onRefresh(): void;
  /** Opens the first-run setup guide again (ADR-0152). */
  onSetup(): void;
}

export interface Nav {
  element: HTMLElement;
  /** Marks the page shown with `aria-current="page"` and lists the workspaces. */
  update(state: NavState): void;
  setRevision(revision: number | null): void;
  /** Disables every control while a change waits. */
  setDisabled(value: boolean): void;
}

const CHILDREN_ID = "nav-workspaces";

/** The entry that runs the first-run setup guide again (ADR-0152). */
export const SETUP_GUIDE_LABEL = "Setup guide";

/** A group's uppercase label. It names the group for the eye; each button names itself. */
function groupLabel(text: string): HTMLElement {
  return el("span", { class: "nav-group-label", text });
}

/**
 * The left column: the brand, four groups of page buttons with the workspaces as a collapsible
 * list in the second, a fifth group with the setup guide's entry (ADR-0152), then the settings
 * revision and Refresh.
 */
export function createNav(handlers: NavHandlers): Nav {
  const buttons = new Map<SectionId, HTMLButtonElement>();
  const entry = ([id, label, name]: Entry): HTMLButtonElement => {
    const choice = navEntry(label, name, () => handlers.onSelect(id), "nav-item");
    buttons.set(id, choice);
    return choice;
  };
  const children = el("div", { class: "nav-children", attrs: { id: CHILDREN_ID } });
  const toggle = button("", handlers.onToggleWorkspaces, {
    class: "nav-toggle",
    attrs: { "aria-label": "Workspaces list", "aria-controls": CHILDREN_ID },
  });
  toggle.title = "Workspaces list";
  toggle.append(icon("chevronDown"));
  let disabled = false;
  const setup = navEntry(SETUP_GUIDE_LABEL, "check", handlers.onSetup, "nav-setup");
  const list = el(
    "div",
    { class: "nav-list" },
    el("div", { class: "nav-group" }, groupLabel("Chat"), ...CHAT_ENTRIES.map(entry)),
    el(
      "div",
      { class: "nav-group" },
      el("div", { class: "nav-group-head" }, groupLabel("Workspaces"), toggle),
      children,
      entry(ALL_WORKSPACES),
    ),
    el("div", { class: "nav-group" }, groupLabel("System"), ...SYSTEM_ENTRIES.map(entry)),
    el("div", { class: "nav-group" }, groupLabel("Reviews"), ...REVIEW_ENTRIES.map(entry)),
    // Not a page: it opens the guide over the pages, so it is never marked current.
    el("div", { class: "nav-group" }, groupLabel("Setup"), setup),
  );
  const refresh = navEntry("Refresh", "refresh", handlers.onRefresh, "nav-refresh");
  const revision = el("span", { class: "revision" });
  const element = el(
    "nav",
    { class: "settings-nav", attrs: { id: "settings-nav", "aria-label": "Settings sections" } },
    el("h1", { class: "brand-title nav-brand" }, brandMark(), "Settings"),
    list,
    el("div", { class: "nav-foot" }, revision, refresh),
  );

  function update(state: NavState): void {
    for (const [key, choice] of buttons) {
      const current = key === state.section && !(key === "workspaces" && state.workspacePage);
      if (current) {
        choice.setAttribute("aria-current", "page");
      } else {
        choice.removeAttribute("aria-current");
      }
    }
    // The children are rebuilt, so a focused one gets focus back on its replacement.
    const active = document.activeElement;
    const focused = active instanceof HTMLElement ? active.dataset.workspaceId : undefined;
    const items = state.workspaces.map((workspace) => {
      const item = navEntry(
        workspace.label,
        "folder",
        () => handlers.onSelectWorkspace(workspace.id),
        "nav-child",
      );
      // The label is cut short with an ellipsis, so the tooltip carries the whole folder text.
      item.title = neutralise(workspace.label);
      item.dataset.workspaceId = workspace.id;
      item.disabled = disabled;
      const shown =
        state.section === "workspaces" && state.workspacePage && state.workspaceId === workspace.id;
      if (shown) {
        item.setAttribute("aria-current", "page");
      }
      return item;
    });
    replaceChildren(children, ...items);
    children.hidden = !state.expanded || items.length === 0;
    toggle.hidden = items.length === 0;
    toggle.setAttribute("aria-expanded", String(state.expanded));
    if (focused !== undefined) {
      items.find((item) => item.dataset.workspaceId === focused)?.focus();
    }
  }

  return {
    element,
    update,
    setRevision(value) {
      replaceChildren(revision, value === null ? "" : `Revision ${value}`);
    },
    setDisabled(value) {
      disabled = value;
      refresh.disabled = value;
      setup.disabled = value;
      toggle.disabled = value;
      for (const choice of buttons.values()) {
        choice.disabled = value;
      }
      for (const child of Array.from(children.querySelectorAll("button"))) {
        child.disabled = value;
      }
    },
  };
}
