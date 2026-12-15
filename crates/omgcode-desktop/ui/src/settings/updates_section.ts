import { button, el, replaceChildren } from "../dom";
import { toIpcError } from "../ipc/errors";
import { settingsApi } from "../ipc/settings_client";
import type { UpdateView } from "../ipc/types";
import { card, pageHead } from "../ui/cards";

export const UPDATES_HELP =
  "When this is on, OMGCode asks GitHub for its newest release when the main window opens and at most every six hours after. A newer version shows a notice in the main window, which saves a package for this system where you choose. You install it yourself: OMGCode never opens, unpacks, or installs a download. The packages are unsigned; each download is checked against the release's SHA256SUMS, which comes from the same release.";
export const UPDATE_SWITCH_LABEL = "Check GitHub for new versions";
export const CHECK_NOW_LABEL = "Check now";
const SWITCH_ID = "update-check-switch";

/** One line that says what the last check found. */
export function describeUpdate(view: UpdateView): string {
  switch (view.state) {
    case "off":
      return "The check is off.";
    case "not_checked":
      return "Not checked yet.";
    case "up_to_date":
      return `OMGCode ${view.latest_version ?? view.current_version} is the newest version.`;
    case "available": {
      const where = view.dismissed
        ? "You dismissed its notice; Check now shows it again."
        : "Download it from the notice in the main window.";
      return `OMGCode ${view.latest_version ?? ""} is available. ${where}`;
    }
    case "failed":
      return view.error === null
        ? "The last check failed."
        : `The last check failed: ${view.error.message} (${view.error.code})`;
  }
}

export interface UpdatesPage {
  element: HTMLElement;
  /** Reads the switch and the last result from Rust again. */
  refresh(): void;
}

/**
 * The Updates page under System (ADR-0161): the switch, which is off until the operator turns it
 * on, this build's version, the last result, and Check now. The page keeps its own state, which
 * is not part of the settings overview, and sends no package name, address, or path.
 */
export function createUpdatesPage(): UpdatesPage {
  const element = el("div", { class: "updates-page" });
  let view: UpdateView | null = null;
  let busy = false;
  let error: string | null = null;

  async function run(work: () => Promise<UpdateView>): Promise<void> {
    if (busy) {
      return;
    }
    busy = true;
    error = null;
    draw();
    try {
      view = await work();
    } catch (reason) {
      const failure = toIpcError(reason);
      error = `${failure.message} (${failure.code})`;
    }
    busy = false;
    draw();
  }

  function draw(): void {
    const checkNow = button(CHECK_NOW_LABEL, () => void run(settingsApi.checkForUpdates), {
      class: "primary",
    });
    checkNow.disabled = busy || view === null || !view.enabled;
    const input = el("input", {
      attrs: { type: "checkbox", id: SWITCH_ID, "aria-label": UPDATE_SWITCH_LABEL },
    });
    input.checked = view?.enabled ?? false;
    input.disabled = busy || view === null;
    input.addEventListener("change", () => {
      const enabled = input.checked;
      void run(() => settingsApi.setUpdateCheck(enabled));
    });
    const facts = el("dl", { class: "facts" });
    if (view !== null) {
      facts.append(
        el("dt", { text: "This version" }),
        el("dd", { text: view.current_version }),
        el("dt", { text: "Status" }),
        el("dd", { text: busy ? "Checking…" : describeUpdate(view) }),
      );
      if (view.checked_at !== null) {
        facts.append(el("dt", { text: "Last checked" }), el("dd", { text: view.checked_at }));
      }
    }
    const problem = el("p", { class: "error", attrs: { role: "alert" }, text: error ?? "" });
    problem.hidden = error === null;
    const focused = document.activeElement?.id;
    replaceChildren(
      element,
      pageHead("System", "Updates", UPDATES_HELP, checkNow),
      card(
        "Check for updates",
        el("label", { class: "switch-row" }, input, UPDATE_SWITCH_LABEL),
        problem,
      ),
      card("Status", facts),
    );
    if (focused === SWITCH_ID) {
      input.focus();
    }
  }

  draw();
  return {
    element,
    refresh() {
      void run(settingsApi.updates);
    },
  };
}
