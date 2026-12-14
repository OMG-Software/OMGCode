import { el } from "../dom";
import { type IconName, iconButton } from "../ui/icons";
import { createSplitter, type SplitAxis } from "../ui/splitter";
import { createTabs, tabIdFor } from "../ui/tabs";

/**
 * The fixed footer's height (ADR-0101). It starts at its content's height; its splitter makes it
 * taller or shorter, and a shorter footer scrolls.
 */
export const FOOTER_HEIGHT: SplitAxis = {
  property: "--side-footer-height",
  min: 48,
  max: 720,
  initial: null,
  neighbourMin: 96,
};

/** One tab of the right-hand panel: add an entry to the list `createSidePanel` receives. */
export interface SideTab {
  id: string;
  /** The tab's visible label. */
  label: string;
  /** The icon the collapsed rail shows for the tab. */
  icon: IconName;
  /** The tab's content. It lives in a scrolling area above the panel's fixed footer. */
  content: HTMLElement;
  /**
   * Whether the content takes the whole height of that area, growing and shrinking with the
   * panel, instead of its own height. Content that fills must lay itself out in a column and
   * scroll or clip what does not fit. The Terminal tab fills.
   */
  fill?: boolean;
  /**
   * Called when the tab becomes visible (the panel is expanded and the tab selected) or stops
   * being visible. Use it to load lazily and to stop work nobody can see.
   */
  onVisible?(visible: boolean): void;
}

export interface SidePanelHandlers {
  onCollapse(): void;
  onExpand(): void;
}

/** A fixed action the collapsed rail offers below the tab icons; it only expands the panel. */
export interface RailAction {
  icon: IconName;
  /** The button's tooltip and accessible name. */
  label: string;
}

export interface SidePanelOptions {
  /** Rail actions for what the fixed footer holds, since a collapsed panel hides the footer. */
  railActions?: readonly RailAction[];
}

export interface SidePanel {
  element: HTMLElement;
  /**
   * The fixed footer: below the scrolling tab content, outside it, and visible on every tab.
   * The model box fills it (ADR-0089).
   */
  footer: HTMLElement;
  setCollapsed(collapsed: boolean): void;
  /** Selects a tab, without expanding the panel. */
  select(id: string): void;
  /** The selected tab's id. */
  current(): string;
  /**
   * Offers only the tabs named, in their usual order, or every tab with `null`. A tab left out has
   * no tab button and no rail icon, and its content is never visible. When the selected tab is left
   * out, the first one offered is selected. An unknown id is ignored.
   */
  setAvailable(ids: readonly string[] | null): void;
  dispose(): void;
}

/**
 * Builds the right-hand panel: a tab strip with a collapse button, the selected tab's content in a
 * scrolling area, a splitter, and a fixed footer. Collapsed, it is a rail with one icon per tab;
 * an icon expands the panel on its tab. The selection lasts until the window closes. Keys follow
 * the ARIA tabs pattern through `createTabs`. A tab's content must be built from `el` and text
 * nodes.
 */
export function createSidePanel(
  specs: readonly SideTab[],
  handlers: SidePanelHandlers,
  options: SidePanelOptions = {},
): SidePanel {
  const first = specs[0];
  if (first === undefined) {
    throw new Error("A side panel needs at least one tab.");
  }
  let collapsed = true;
  let selected = first.id;
  let available: ReadonlySet<string> | null = null;
  const shown = new Map<string, boolean>();
  const offered = (id: string): boolean => available === null || available.has(id);

  const panes = new Map<string, HTMLElement>();
  for (const spec of specs) {
    const panelId = `side-pane-${spec.id}`;
    const pane = el(
      "div",
      {
        class: spec.fill === true ? "side-pane side-pane-fill" : "side-pane",
        attrs: { id: panelId, role: "tabpanel", "aria-labelledby": tabIdFor(panelId) },
      },
      spec.content,
    );
    pane.hidden = spec.id !== selected;
    panes.set(spec.id, pane);
  }

  const tabs = createTabs(
    "Side panel tabs",
    specs.map((spec) => ({ id: spec.id, label: spec.label, panelId: `side-pane-${spec.id}` })),
    selected,
    (id) => choose(id),
  );
  tabs.element.classList.add("side-tabs");

  /** Tells each tab whether it is now visible, only when that changed. */
  function syncVisibility(): void {
    for (const spec of specs) {
      const visible = !collapsed && spec.id === selected && offered(spec.id);
      if ((shown.get(spec.id) ?? false) !== visible) {
        shown.set(spec.id, visible);
        spec.onVisible?.(visible);
      }
    }
  }

  function choose(id: string): void {
    selected = id;
    for (const [paneId, pane] of panes) {
      pane.hidden = paneId !== id;
    }
    syncVisibility();
  }

  const footer = el("div", { class: "side-footer", attrs: { id: "side-footer" } });
  const paneArea = el("div", { class: "side-panes" }, ...panes.values());
  const footerSplitter = createSplitter({
    label: "side panel footer",
    section: footer,
    neighbour: paneArea,
    placement: "before",
    horizontal: FOOTER_HEIGHT,
  });
  const full = el(
    "div",
    { class: "terminal-full" },
    el(
      "div",
      { class: "terminal-header" },
      tabs.element,
      iconButton("panelRight", "Collapse side panel", handlers.onCollapse),
    ),
    paneArea,
    footerSplitter.element,
    footer,
  );

  const railButtons = new Map<string, HTMLButtonElement>();
  const rail = el("div", { class: "panel-rail terminal-rail" });
  for (const spec of specs) {
    const railButton = iconButton(spec.icon, `Show ${spec.label.toLowerCase()} panel`, () => {
      tabs.select(spec.id);
      choose(spec.id);
      handlers.onExpand();
    });
    railButtons.set(spec.id, railButton);
    rail.append(railButton);
  }
  const actions = options.railActions ?? [];
  if (actions.length > 0) {
    rail.append(el("span", { class: "rail-spacer" }));
    for (const action of actions) {
      rail.append(iconButton(action.icon, action.label, handlers.onExpand));
    }
  }

  const element = el(
    "aside",
    { class: "terminal-panel", attrs: { id: "terminal-panel", "aria-label": "Side panel" } },
    full,
    rail,
  );
  full.hidden = collapsed;

  return {
    element,
    footer,
    current: () => selected,
    select(id) {
      if (!panes.has(id)) {
        return;
      }
      tabs.select(id);
      choose(id);
    },
    setCollapsed(next) {
      if (collapsed === next && rail.hidden === !next) {
        return;
      }
      const hadFocus = (next ? full : rail).contains(document.activeElement);
      collapsed = next;
      full.hidden = next;
      rail.hidden = !next;
      syncVisibility();
      if (hadFocus) {
        const target = next
          ? railButtons.get(selected)
          : full.querySelector<HTMLElement>('[role="tab"][aria-selected="true"]');
        target?.focus();
      }
    },
    setAvailable(ids) {
      const next = ids === null ? null : new Set(ids.filter((id) => panes.has(id)));
      if (next !== null && next.size === 0) {
        return;
      }
      available = next;
      for (const spec of specs) {
        tabs.setHidden(spec.id, !offered(spec.id));
        const railButton = railButtons.get(spec.id);
        if (railButton !== undefined) {
          railButton.hidden = !offered(spec.id);
        }
      }
      if (offered(selected)) {
        syncVisibility();
        return;
      }
      const replacement = specs.find((spec) => offered(spec.id));
      if (replacement !== undefined) {
        tabs.select(replacement.id);
        choose(replacement.id);
      }
    },
    dispose() {
      footerSplitter.dispose();
    },
  };
}
