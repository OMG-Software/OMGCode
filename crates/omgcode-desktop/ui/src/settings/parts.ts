import { type Child, el } from "../dom";
import { type IconName, icon, iconButton } from "../ui/icons";

/** A setting label with help that is hidden until requested. */
export function settingInfo(
  label: string,
  help: string | HTMLElement,
  heading = el("span", { class: "perm-label", text: label }),
): HTMLElement {
  const description = el("div", { class: "perm-help" }, help);
  description.hidden = true;
  const toggle = iconButton(
    "info",
    `About ${label}`,
    () => {
      description.hidden = !description.hidden;
      toggle.setAttribute("aria-expanded", String(!description.hidden));
    },
    "setting-info",
  );
  toggle.setAttribute("aria-expanded", "false");
  return el(
    "div",
    { class: "setting-description" },
    el("div", { class: "setting-heading" }, heading, toggle),
    description,
  );
}

/** A definition list of display-safe values. */
export function facts(pairs: Array<[string, string]>): HTMLElement {
  const list = el("dl", { class: "facts" });
  for (const [term, value] of pairs) {
    list.append(el("dt", { text: term }), el("dd", { text: value }));
  }
  return list;
}

/**
 * The header that opens a page (ADR-0136): the navigation group as an orange eyebrow, the page
 * title, one line of help, and the page's main buttons on the right.
 */
export function pageHead(
  eyebrow: string,
  title: string,
  help: string,
  ...actions: HTMLElement[]
): HTMLElement {
  return el(
    "header",
    { class: "page-head" },
    el(
      "div",
      { class: "page-head-text" },
      el("p", { class: "eyebrow", text: eyebrow }),
      el("h2", { class: "page-title", text: title, attrs: { tabindex: "-1" } }),
      el("p", { class: "section-help", text: help }),
    ),
    actions.length === 0 ? null : el("div", { class: "page-actions" }, ...actions),
  );
}

/** A decorative rounded square holding one icon, shown before a title. */
export function tile(name: IconName, size: "small" | "large" = "small"): HTMLElement {
  return el("span", { class: size === "large" ? "tile tile-large" : "tile" }, icon(name));
}

/** A card: one section of a page, with an uppercase heading. */
export function card(title: string, ...children: Child[]): HTMLElement {
  return el("section", { class: "block" }, el("h3", { text: title }), ...children);
}

/** One row of a list: a title and its details. */
export function row(title: string, ...children: HTMLElement[]): HTMLElement {
  return el(
    "li",
    { class: "row" },
    el(
      "div",
      { class: "row-body" },
      el("div", { class: "row-head" }, el("span", { class: "row-title", text: title })),
      ...children,
    ),
  );
}

/** A one-line empty state. */
export function emptyLine(text: string): HTMLElement {
  return el("p", { class: "empty", text });
}
