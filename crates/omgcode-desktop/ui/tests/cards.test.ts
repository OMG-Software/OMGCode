import { afterEach, describe, expect, it, vi } from "vitest";
import { el } from "../src/dom";
import { setInvoker } from "../src/ipc/client";
import { type MainApp, startMain } from "../src/main/app";
import { createNewSessionDialog, type NewSessionDialog } from "../src/main/new_session";
import { card, navEntry, pageHead, tile } from "../src/ui/cards";
import {
  connectionStatus,
  type Handler,
  HOSTILE_IMG,
  installFakeIpc,
  mainHandlers,
  mountRoot,
  page,
  session,
  settle,
  tree,
} from "./helpers";

const sheets = import.meta.glob<string>("../src/styles/*.css", {
  query: "?raw",
  import: "default",
  eager: true,
});

function sheet(name: string): string {
  const entry = Object.entries(sheets).find(([path]) => path.endsWith(`/${name}`));
  if (entry === undefined) {
    throw new Error(`No stylesheet ${name}`);
  }
  return entry[1];
}

const WINDOWS = ["main.css", "approvals.css", "settings.css"] as const;

afterEach(() => {
  document.body.replaceChildren();
});

describe("shared card builders (ADR-0137)", () => {
  it("builds a page header from an eyebrow, a focusable title, help, and actions", () => {
    const action = el("button", { text: "Register" });
    const head = pageHead("Workspaces", "All workspaces", "Folders the tools reach.", action);
    expect(head.tagName).toBe("HEADER");
    expect(head.className).toBe("page-head");
    const [text, actions] = Array.from(head.children);
    expect(text?.className).toBe("page-head-text");
    const [eyebrow, title, help] = Array.from(text?.children ?? []);
    expect([eyebrow?.tagName, eyebrow?.className, eyebrow?.textContent]).toEqual([
      "P",
      "eyebrow",
      "Workspaces",
    ]);
    expect([title?.tagName, title?.className, title?.textContent]).toEqual([
      "H2",
      "page-title",
      "All workspaces",
    ]);
    // The title can take focus when a page opens, but is not in the tab order.
    expect(title?.getAttribute("tabindex")).toBe("-1");
    expect([help?.className, help?.textContent]).toEqual([
      "section-help",
      "Folders the tools reach.",
    ]);
    expect(actions?.className).toBe("page-actions");
    expect(actions?.firstElementChild).toBe(action);
  });

  it("uses a given title element and leaves out a null help line and empty actions", () => {
    const title = el("h2", { class: "page-title", text: "New session", attrs: { id: "t" } });
    const head = pageHead("Sessions", title, null);
    expect(head.children).toHaveLength(1);
    const text = head.firstElementChild as HTMLElement;
    expect(Array.from(text.children).map((child) => child.className)).toEqual([
      "eyebrow",
      "page-title",
    ]);
    expect(text.lastElementChild).toBe(title);
    expect(head.querySelector(".section-help")).toBeNull();
    expect(head.querySelector(".page-actions")).toBeNull();
  });

  it("builds a card as a section whose heading comes first", () => {
    const body = el("p", { text: "body" });
    const section = card("Request", body);
    expect([section.tagName, section.className]).toEqual(["SECTION", "block"]);
    expect(section.firstElementChild?.tagName).toBe("H3");
    expect(section.firstElementChild?.textContent).toBe("Request");
    expect(section.lastElementChild).toBe(body);
  });

  it("builds decorative tiles in two sizes with no text of their own", () => {
    const small = tile("check");
    const large = tile("check", "large");
    expect(small.className).toBe("tile");
    expect(large.className).toBe("tile tile-large");
    for (const node of [small, large]) {
      expect(node.textContent).toBe("");
      expect(node.querySelector("svg")?.getAttribute("aria-hidden")).toBe("true");
    }
  });

  it("builds a navigation row whose label names the button", () => {
    const onClick = vi.fn();
    const row = navEntry("Settings", "settings", onClick, "nav-row");
    expect(row.type).toBe("button");
    expect(Array.from(row.classList)).toEqual(["nav-entry", "nav-row"]);
    expect(row.firstElementChild?.getAttribute("aria-hidden")).toBe("true");
    expect(row.querySelector(".nav-label")?.textContent).toBe("Settings");
    expect(row.textContent).toBe("Settings");
    row.click();
    expect(onClick).toHaveBeenCalledOnce();
  });

  it("renders hostile text in a header, a card, and a navigation row as text only", () => {
    const parts = [
      pageHead(HOSTILE_IMG, HOSTILE_IMG, HOSTILE_IMG),
      card(HOSTILE_IMG),
      navEntry(HOSTILE_IMG, "web", () => undefined, "nav-item"),
    ];
    for (const part of parts) {
      expect(part.querySelector("img")).toBeNull();
      expect(part.textContent).toContain(HOSTILE_IMG);
    }
  });
});

describe("the shared stylesheet (ADR-0137)", () => {
  it.each(WINDOWS)("%s imports tokens.css, then cards.css, before its own rules", (name) => {
    const imports = Array.from(sheet(name).matchAll(/@import\s+"([^"]+)";/g), (m) => m[1]);
    expect(imports.slice(0, 2)).toEqual(["./tokens.css", "./cards.css"]);
  });

  it("uses only properties that tokens.css declares, and no colour literal", () => {
    const cards = sheet("cards.css");
    const declared = new Set(
      Array.from(sheet("tokens.css").matchAll(/^\s*(--[a-z0-9-]+):/gim), (m) => m[1]),
    );
    const used = new Set(Array.from(cards.matchAll(/var\((--[a-z0-9-]+)\)/g), (m) => m[1]));
    expect(used.size).toBeGreaterThan(0);
    for (const name of used) {
      expect(declared.has(name), name).toBe(true);
    }
    const rules = cards.replace(/\/\*[\s\S]*?\*\//g, "");
    expect(rules).not.toMatch(/#[0-9a-f]{3,8}\b/i);
    expect(rules).not.toMatch(/\brgba?\(/);
  });

  // The shared rules set `display` on the classes below. Each window's own `[hidden]` rule comes
  // later at equal specificity, so a hidden card, panel, header, or row still disappears.
  it.each(
    WINDOWS.flatMap((name) =>
      (
        [
          ["block", "grid"],
          ["inset", "grid"],
          ["page-head", "flex"],
          ["nav-entry", "flex"],
        ] as const
      ).map(([className, shown]) => [name, className, shown] as const),
    ),
  )("%s hides a .%s that has the hidden attribute", (name, className, shown) => {
    const style = document.createElement("style");
    style.textContent = `${sheet("cards.css")}\n${sheet(name).replace(/@import[^;]*;/g, "")}`;
    document.head.appendChild(style);
    const node = document.createElement("div");
    node.className = className;
    node.hidden = true;
    document.body.appendChild(node);
    try {
      expect(getComputedStyle(node).display).toBe("none");
      node.hidden = false;
      expect(getComputedStyle(node).display).toBe(shown);
    } finally {
      style.remove();
    }
  });

  // jsdom has no layout, so check the rule: an `auto` column grew to the search box's own width
  // and pushed the View menu past the sessions panel at its 200-pixel minimum.
  it("keeps the sessions header to one column as wide as the panel", () => {
    const rule = /(?:^|\n)\.sidebar-header\s*\{([^}]*)\}/.exec(sheet("main.css"))?.[1] ?? "";
    expect(rule).toMatch(/grid-template-columns:\s*minmax\(0, 1fr\);/);
  });

  // jsdom has no layout, so check the rules: at the queue's 200-pixel minimum the tile and an
  // unwrapped countdown left a row's text 26 pixels, and the operation drew over the countdown.
  it("wraps a queue row's countdown or state under its text when the text runs out of room", () => {
    const css = sheet("approvals.css");
    // Every rule whose whole selector is the given one, so `.countdown` also finds the rule it
    // shares with `.who` and `.when` on a line of its own.
    const rule = (selector: string): string => {
      const escaped = selector.replace(/[.>]/g, (c) => `\\${c}`).replace(/ /g, "\\s*");
      const pattern = new RegExp(`(?:^|\\n)${escaped}\\s*\\{([^}]*)\\}`, "g");
      return Array.from(css.matchAll(pattern), (m) => m[1]).join("\n");
    };
    expect(rule(".approval-button")).toMatch(/flex-wrap:\s*wrap;/);
    expect(rule(".row-text")).toMatch(/flex:\s*1 1 110px;/);
    expect(rule(".countdown")).toMatch(/margin-left:\s*auto;/);
    // A decided row is the same button, with its state where the countdown would be.
    expect(rule(".approval.decided .approval-button > .chip")).toMatch(/margin-left:\s*auto;/);
  });

  it("draws the segmented control as a darker tray in every window", () => {
    const rule = /(?:^|\n)\.segmented\s*\{([^}]*)\}/.exec(sheet("tokens.css"))?.[1] ?? "";
    expect(rule).toMatch(/background:\s*var\(--bg\);/);
    expect(rule).toMatch(/padding:\s*3px;/);
    expect(rule).toMatch(/border-radius:\s*var\(--radius-lg\);/);
  });

  it.each(["tokens.css", "cards.css", ...WINDOWS])(
    "%s never draws a chosen Allow in the accent colour",
    (name) => {
      const allowRules = Array.from(
        sheet(name).matchAll(/([^{}]*data-value="allow"[^{}]*)\{([^}]*)\}/g),
        (m) => m[2] ?? "",
      );
      for (const body of allowRules) {
        expect(body).not.toMatch(/--accent/);
      }
    },
  );
});

describe("the main window in the Cards design (ADR-0137)", () => {
  let app: MainApp | null = null;
  let root: HTMLElement;

  const s = session({ session_id: "s-card", title: "Card session" });

  async function start(handlers: Record<string, Handler> = {}): Promise<void> {
    vi.useFakeTimers();
    installFakeIpc(
      mainHandlers({
        session_tree: () => tree([{ id: "g1", folder: "C:\\work\\one", sessions: [s] }]),
        session_transcript: () => page(s, []),
        ...handlers,
      }),
    );
    root = mountRoot();
    app = startMain(root);
    await settle();
  }

  async function openSession(): Promise<void> {
    (root.querySelector('[data-session-id="s-card"]') as HTMLElement).click();
    await settle();
  }

  afterEach(() => {
    app?.dispose();
    app = null;
    setInvoker(null);
    vi.useRealTimers();
  });

  it("draws Approvals and Settings as navigation rows, and the badge ends Approvals", async () => {
    await start();
    const footer = root.querySelector(".sidebar-footer") as HTMLElement;
    const rows = Array.from(footer.querySelectorAll<HTMLButtonElement>(".nav-entry.nav-row"));
    expect(rows.map((row) => row.querySelector(".nav-label")?.textContent)).toEqual([
      "Approvals",
      "Settings",
    ]);
    for (const row of rows) {
      expect(row.firstElementChild?.getAttribute("aria-hidden")).toBe("true");
    }
    expect(rows[0]?.lastElementChild?.classList.contains("badge")).toBe(true);
  });

  it("shows a chevron on each workspace group instead of a sign", async () => {
    await start();
    const caret = root.querySelector(".group-row .caret") as HTMLElement;
    expect(caret.textContent).toBe("");
    expect(caret.querySelector("svg")?.getAttribute("aria-hidden")).toBe("true");
  });

  it("leads the empty pane with a tile and the open session's title with an eyebrow", async () => {
    await start();
    expect(root.querySelector(".pane-empty > .tile.tile-large svg")).not.toBeNull();
    await openSession();
    const heading = root.querySelector(".pane-heading") as HTMLElement;
    const eyebrow = heading.firstElementChild as HTMLElement;
    expect([eyebrow.className, eyebrow.textContent]).toEqual(["eyebrow", "Session"]);
    expect(eyebrow.nextElementSibling?.tagName).toBe("H2");
    expect(eyebrow.nextElementSibling?.textContent).toBe("Card session");
  });

  it("draws Auto-compact and Enter to send as switches that stay check boxes", async () => {
    await start();
    await openSession();
    const switches = Array.from(root.querySelectorAll<HTMLInputElement>("input.switch"));
    expect(switches.map((box) => box.type)).toEqual(["checkbox", "checkbox"]);
    expect(switches.map((box) => box.closest("label")?.textContent)).toEqual([
      "Auto-compact",
      "Enter to send",
    ]);
  });
});

describe("the new-session dialog in the Cards design (ADR-0137)", () => {
  let dialog: NewSessionDialog;

  afterEach(() => {
    setInvoker(null);
    vi.useRealTimers();
  });

  it("opens with an eyebrow over the title that still names the dialog", async () => {
    vi.useFakeTimers();
    installFakeIpc({
      workspace_list: () => ({
        development_root_set: true,
        workspaces: [],
        source_control_accounts: [],
      }),
      connection_status: () => connectionStatus(),
      settings_show_window: () => null,
    });
    dialog = createNewSessionDialog(() => undefined);
    document.body.replaceChildren(dialog.element);
    void dialog.show();
    await settle();
    const head = dialog.element.querySelector(".page-head") as HTMLElement;
    expect(head.querySelector(".eyebrow")?.textContent).toBe("Sessions");
    const title = head.querySelector("h2.page-title") as HTMLElement;
    expect(title.textContent).toBe("New session");
    expect(dialog.element.getAttribute("aria-labelledby")).toBe(title.id);
  });
});
