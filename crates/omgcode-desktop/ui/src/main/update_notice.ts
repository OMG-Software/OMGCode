import { button, el, replaceChildren } from "../dom";
import { api } from "../ipc/client";
import { toIpcError } from "../ipc/errors";
import type { UpdatePackageView, UpdateView } from "../ipc/types";

/**
 * How often the main window asks Rust for the update check's result (ADR-0162). Rust contacts
 * GitHub at most once every six hours and otherwise answers from memory, so this only bounds how
 * soon a result from Check now in Settings reaches the notice.
 */
export const UPDATE_POLL_MS = 5 * 60 * 1000;

export const DOWNLOAD_LABEL = "Download…";
export const DISMISS_LABEL = "Dismiss";
/** What the notice says once a package is saved: OMGCode never installs or opens it. */
export const INSTALL_YOURSELF =
  "Install it yourself; OMGCode does not open, unpack, or install downloads.";

export interface UpdateNotice {
  element: HTMLElement;
  /** Shows the notice for an available, undismissed version, and hides it otherwise. */
  show(view: UpdateView): void;
  /**
   * Asks Rust for the update check's result and shows it, unless a dismissal started meanwhile:
   * an answer to a request made before the dismissal could still name the dismissed version.
   */
  poll(): Promise<void>;
}

/** Whether `view` is one the notice shows. */
function offers(view: UpdateView): boolean {
  return (
    view.enabled &&
    view.state === "available" &&
    !view.dismissed &&
    view.latest_version !== null &&
    view.packages.length > 0
  );
}

/** A size in MiB with one decimal, for the package list. */
export function formatSize(bytes: number): string {
  return `${(bytes / (1024 * 1024)).toFixed(1)} MiB`;
}

/**
 * What the notice shows: the version and each package's name, size, and recommendation. The rolling
 * release can be replaced with the same version and other packages, so the version alone is not
 * enough.
 */
function noticeKey(view: UpdateView): string {
  return JSON.stringify([
    view.latest_version,
    view.packages.map((item) => [item.name, item.size, item.recommended]),
  ]);
}

function packageLabel(item: UpdatePackageView): string {
  const recommended = item.recommended ? ", recommended" : "";
  return `${item.name} (${formatSize(item.size)}${recommended})`;
}

/**
 * The notice above the status bar that a newer OMGCode exists (ADR-0162). It names the version,
 * offers this platform's packages with the recommended one chosen, and downloads the chosen one
 * where a native save dialog says. The webview sends only the package name; Rust builds the
 * address and checks the file. Dismiss hides this version's notice until a check finds another or
 * Check now runs.
 */
export function createUpdateNotice(): UpdateNotice {
  const element = el("div", {
    class: "update-notice",
    attrs: { role: "status", "aria-live": "polite", "aria-label": "Update available" },
  });
  element.hidden = true;
  /** What is shown, so a poll that finds the same result keeps a message the operator reads. */
  let shownKey: string | null = null;
  let downloading = false;
  /** The package the operator last chose, kept across redraws while the release lists it. */
  let chosen: string | null = null;
  /** The last result received, kept while a download runs and applied when it ends. */
  let latest: UpdateView | null = null;
  /** Advanced when a dismissal starts and when it ends, so a poll that overlapped one is dropped. */
  let dismissals = 0;

  function hide(): void {
    replaceChildren(element);
    element.hidden = true;
    shownKey = null;
  }

  function render(view: UpdateView, message: string | null): void {
    const latest = view.latest_version ?? "";
    const select = el("select", { attrs: { "aria-label": "Package to download" } });
    for (const item of view.packages) {
      select.append(el("option", { text: packageLabel(item), attrs: { value: item.name } }));
    }
    // The operator's choice survives a redraw, such as after a failed download, while the
    // release still lists it; otherwise the recommended package, which comes first, is chosen.
    const kept = view.packages.findIndex((item) => item.name === chosen);
    if (kept < 0) {
      chosen = null;
    }
    select.selectedIndex = Math.max(kept, 0);
    select.addEventListener("change", () => {
      chosen = select.value;
    });
    const download = button(DOWNLOAD_LABEL, () => void save(view, select.value), {
      class: "primary",
    });
    const dismiss = button(DISMISS_LABEL, () => void hideVersion(latest));
    const status = el("span", { class: "update-notice-message", text: message ?? "" });
    status.hidden = message === null;
    for (const control of [select, download, dismiss]) {
      control.disabled = downloading;
    }
    replaceChildren(
      element,
      el("span", {
        class: "update-notice-title",
        text: `OMGCode ${latest} is available. You have ${view.current_version}.`,
      }),
      view.packages.length > 1 ? select : el("span", { text: view.packages[0]?.name ?? "" }),
      download,
      dismiss,
      status,
    );
    element.hidden = false;
    shownKey = noticeKey(view);
  }

  async function save(view: UpdateView, name: string): Promise<void> {
    if (downloading || name === "") {
      return;
    }
    downloading = true;
    chosen = name;
    render(view, `Downloading ${name}…`);
    let message: string;
    try {
      const saved = await api.updateDownload(name);
      message = `Saved ${saved.file_name}, SHA-256 ${saved.sha256}. ${INSTALL_YOURSELF}`;
    } catch (reason) {
      const error = toIpcError(reason);
      message =
        error.code === "cancelled"
          ? "Nothing was saved."
          : `The download failed: ${error.message} (${error.code})`;
    }
    downloading = false;
    // A result that arrived during the download decides what is shown now: the notice is hidden
    // if it no longer offers an update, and otherwise drawn from it with this message.
    const current = latest ?? view;
    if (offers(current)) {
      render(current, message);
    } else {
      hide();
    }
  }

  async function hideVersion(version: string): Promise<void> {
    // Counted when the dismissal starts and again when it ends, so a poll that overlaps any part
    // of it, including one started while it is pending, is dropped.
    dismissals += 1;
    try {
      const view = await api.updateDismiss(version);
      dismissals += 1;
      show(view);
    } catch {
      dismissals += 1;
      // The notice stays; the next poll shows the recorded state.
    }
  }

  function show(view: UpdateView): void {
    latest = view;
    if (!offers(view)) {
      if (!downloading) {
        hide();
      }
      return;
    }
    // A poll with the same version and packages keeps the notice, and any message, as it is; a
    // replaced release of the same version draws its new packages.
    if (shownKey !== noticeKey(view) && !downloading) {
      render(view, null);
    }
  }

  async function poll(): Promise<void> {
    const seen = dismissals;
    const view = await api.updateCheck();
    if (seen === dismissals) {
      show(view);
    }
  }

  return { element, show, poll };
}
