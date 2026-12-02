import { button, type Child, el } from "../dom";
import { type IconName, icon } from "./icons";

/*
 * Builders for the "Cards" design (ADR-0136) that every window shares (ADR-0137). Their rules are
 * in src/styles/cards.css. They build elements and text nodes only and import no IPC code.
 */

/**
 * The header that opens a page: an orange eyebrow, the title, one line of help, and the page's
 * main controls on the right. A string title becomes the page's `h2`, which can take focus but is
 * not in the tab order; an element title is used as given and should carry `page-title`. A string
 * help line becomes muted text, an element is used as given, and `null` leaves it out.
 */
export function pageHead(
  eyebrow: string,
  title: string | HTMLElement,
  help: string | HTMLElement | null,
  ...actions: HTMLElement[]
): HTMLElement {
  const heading =
    typeof title === "string"
      ? el("h2", { class: "page-title", text: title, attrs: { tabindex: "-1" } })
      : title;
  const helpLine = typeof help === "string" ? el("p", { class: "section-help", text: help }) : help;
  return el(
    "header",
    { class: "page-head" },
    el(
      "div",
      { class: "page-head-text" },
      el("p", { class: "eyebrow", text: eyebrow }),
      heading,
      helpLine,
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

/**
 * A navigation row: a decorative icon, then the label, which is the button's accessible name.
 * `className` names the row's own kind, such as `nav-item`, beside the shared `nav-entry`.
 */
export function navEntry(
  label: string,
  name: IconName,
  onClick: () => void,
  className: string,
): HTMLButtonElement {
  const entry = button("", onClick, { class: `nav-entry ${className}` });
  entry.append(icon(name), el("span", { class: "nav-label", text: label }));
  return entry;
}
