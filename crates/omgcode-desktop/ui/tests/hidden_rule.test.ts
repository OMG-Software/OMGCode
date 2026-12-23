import { describe, expect, it } from "vitest";

const sheets = import.meta.glob<string>("../src/styles/*.css", {
  query: "?raw",
  import: "default",
  eager: true,
});

function sheet(name: string): string {
  const entry = Object.entries(sheets).find(([path]) => path.endsWith(`/${name}`));
  return entry?.[1] ?? "";
}

describe("the hidden attribute in each window stylesheet", () => {
  // `.settings-nav { display: flex }` and `.field { display: grid }` outrank the
  // browser's default `[hidden]`, so each window needs its own generic rule.
  it.each(["main.css", "approvals.css", "settings.css"])(
    "%s hides an element that has the hidden attribute",
    (name) => {
      expect(sheet(name)).toMatch(
        /(^|\n|,\s*)\[hidden\]\s*\{[^}]*display:\s*none(\s*!important)?;\s*\}/,
      );
    },
  );

  // A text match accepts a rule that still loses the cascade: `[hidden]` and `.settings-nav`
  // have equal specificity, so the later `display: flex` won. Check the computed style instead.
  // The settings sidebar, and the collapsible Workspaces group inside it, whose list sets
  // `display: flex` and is hidden when the group is collapsed.
  // The main window's new-session worktree choices, hidden for a worktree workspace (ADR-0164),
  // the fetch's account choice (ADR-0183), and the offer to remove an archived session's worktree.
  it.each([
    ["settings.css", "nav", "settings-nav", "flex"],
    ["settings.css", "div", "nav-children", "flex"],
    ["main.css", "div", "worktree-fields", "grid"],
    ["main.css", "div", "worktree-offer", "flex"],
    ["main.css", "div", "worktree-account", "grid"],
  ] as const)(
    "%s hides a %s.%s when it has the hidden attribute",
    (name, tag, className, shown) => {
      const style = document.createElement("style");
      style.textContent = sheet(name).replace(/@import[^;]*;/g, "");
      document.head.appendChild(style);
      const node = document.createElement(tag);
      node.className = className;
      node.hidden = true;
      document.body.appendChild(node);
      try {
        expect(getComputedStyle(node).display).toBe("none");
        node.hidden = false;
        expect(getComputedStyle(node).display).toBe(shown);
      } finally {
        node.remove();
        style.remove();
      }
    },
  );
});
