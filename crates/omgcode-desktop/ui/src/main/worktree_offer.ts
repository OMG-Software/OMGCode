import { button, el, replaceChildren } from "../dom";
import { api } from "../ipc/client";
import { CANCELLED_CODE, toIpcError } from "../ipc/errors";
import type { WorktreeBranchOutcome, WorktreeOffer } from "../ipc/types";

/**
 * What became of a removed worktree's branch (ADR-0163). Rust deletes it only when it is merged
 * into the workspace's current branch, so unmerged work is never lost.
 */
export function branchOutcomeText(outcome: WorktreeBranchOutcome, branch: string): string {
  switch (outcome) {
    case "deleted":
      return `The worktree was removed, and its branch ${branch} was deleted.`;
    case "kept":
      return `The worktree was removed. Its branch ${branch} was kept.`;
    case "kept_not_merged":
      return `The worktree was removed. Its branch ${branch} was kept because it is not merged into the workspace's current branch.`;
    case "kept_no_identity":
      return `The worktree was removed. Its branch ${branch} was kept because no Git identity is set in Settings.`;
    case "kept_unavailable":
      return `The worktree was removed. Its branch ${branch} was kept because it could not be checked.`;
  }
}

export interface WorktreeOfferHandlers {
  /** Called after a removal, so the session list can be read again. */
  onRemoved(sessionId: string): void;
}

export interface WorktreeOfferBar {
  element: HTMLElement;
  /**
   * Asks Rust whether the archived session's worktree may be removed and, when it may, offers
   * **Remove worktree** and **Keep**. Shows nothing when there is no worktree to offer.
   */
  check(sessionId: string): Promise<void>;
  /** Hides the bar and ignores any answer still on its way. */
  clear(): void;
}

/**
 * The offer to remove an archived session's worktree (ADR-0163). The folder and branch are
 * display text from Rust and are never sent back: removal names the session only, and Rust shows
 * a native confirmation that names both before it removes anything.
 */
export function createWorktreeOffer(handlers: WorktreeOfferHandlers): WorktreeOfferBar {
  const element = el("section", {
    class: "worktree-offer",
    attrs: { "aria-label": "Session worktree" },
  });
  element.hidden = true;
  // Increases on each check and clear, so a late answer for an earlier one changes nothing.
  let generation = 0;
  let sessionId: string | null = null;
  let offer: WorktreeOffer | null = null;
  let removing = false;

  function message(text: string, error = false): HTMLElement {
    return el("p", {
      class: error ? "worktree-offer-message error" : "worktree-offer-message",
      text,
      attrs: { role: error ? "alert" : "status" },
    });
  }

  function clear(): void {
    generation += 1;
    sessionId = null;
    offer = null;
    removing = false;
    element.hidden = true;
    replaceChildren(element);
  }

  function showOffer(note: { text: string; error: boolean } | null): void {
    if (offer === null) {
      return;
    }
    const remove = button("Remove worktree", () => void removeWorktree(), { class: "danger" });
    const keep = button("Keep", clear);
    remove.disabled = removing;
    keep.disabled = removing;
    replaceChildren(
      element,
      message(`This session's worktree is still on disk: ${offer.folder} (branch ${offer.branch})`),
      el("div", { class: "actions" }, remove, keep),
      note === null ? null : message(note.text, note.error),
    );
    element.hidden = false;
  }

  async function removeWorktree(): Promise<void> {
    const target = sessionId;
    const shown = offer;
    if (target === null || shown === null || removing) {
      return;
    }
    const token = generation;
    removing = true;
    showOffer(null);
    try {
      const removal = await api.worktreeRemove(target, true);
      handlers.onRemoved(target);
      if (token !== generation) {
        return;
      }
      removing = false;
      replaceChildren(
        element,
        message(branchOutcomeText(removal.branch, shown.branch)),
        el("div", { class: "actions" }, button("Close", clear)),
      );
    } catch (reason) {
      if (token !== generation) {
        return;
      }
      removing = false;
      const failure = toIpcError(reason);
      // Declining the native confirmation removes nothing; the offer stays.
      showOffer(
        failure.code === CANCELLED_CODE
          ? null
          : { text: `${failure.message} (${failure.code})`, error: true },
      );
    }
  }

  async function check(id: string): Promise<void> {
    clear();
    const token = generation;
    sessionId = id;
    try {
      const found = await api.worktreeOffer(id);
      if (token !== generation || found === null) {
        return;
      }
      offer = found;
      showOffer(null);
    } catch (reason) {
      if (token !== generation) {
        return;
      }
      const failure = toIpcError(reason);
      replaceChildren(element, message(`${failure.message} (${failure.code})`, true));
      element.hidden = false;
    }
  }

  return { element, check, clear };
}
