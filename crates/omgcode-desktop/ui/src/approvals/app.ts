import { el, replaceChildren } from "../dom";
import { formatCountdown, formatUnix } from "../format";
import { approvalsApi } from "../ipc/approvals_client";
import { toIpcError } from "../ipc/errors";
import type { ApprovalList, ApprovalView } from "../ipc/types";
import { createPoller } from "../poll";
import { tile } from "../ui/cards";
import { brandMark } from "../ui/icons";
import { createSplitter, type SplitAxis, type SplitOrientation } from "../ui/splitter";
import { createTabs, tabIdFor } from "../ui/tabs";
import { operationIcon, operationLabel, orderApprovals, remainingSeconds } from "./model";
import { createReviewPanel, type ShowOptions } from "./review";

export const LIST_POLL_MS = 3000;
const COUNTDOWN_MS = 1000;

/** Matches the `@media` rule in approvals.css that stacks the queue above the review pane. */
export const STACKED_QUERY = "(max-width: 720px)";
/** The queue beside the review pane (ADR-0101). */
export const QUEUE_WIDTH: SplitAxis = {
  property: "--queue-width",
  min: 200,
  max: 640,
  initial: 300,
  neighbourMin: 280,
};
/** The queue above the review pane, in a narrow window. */
export const QUEUE_HEIGHT: SplitAxis = {
  property: "--queue-height",
  min: 96,
  max: 640,
  initial: 240,
  neighbourMin: 160,
};

/** The queue's splitter is vertical unless the window is narrow enough to stack the panes. */
function queueOrientation(): SplitOrientation {
  const stacked =
    typeof window.matchMedia === "function" && window.matchMedia(STACKED_QUERY).matches;
  return stacked ? "horizontal" : "vertical";
}

export interface ApprovalsApp {
  dispose(): void;
}

interface RowRef {
  li: HTMLElement;
  /** Everything the row displays; a row is rebuilt only when this changes. */
  signature: string;
  /** Pending rows only. */
  expires: number | null;
  countdown: HTMLElement | null;
  button: HTMLButtonElement;
}

type QueueTab = "pending" | "history";

function signatureOf(approval: ApprovalView): string {
  return JSON.stringify([
    approval.state,
    approval.summary,
    approval.expires_unix,
    approval.created_unix,
    approval.session_title,
    approval.folder_display,
    approval.operation,
    approval.writers_stopped,
  ]);
}

/** Makes `parent` hold exactly `wanted`, in order, moving only nodes that are out of place. */
function reconcile(parent: HTMLElement, wanted: readonly HTMLElement[]): void {
  let cursor = parent.firstChild;
  for (const node of wanted) {
    if (node === cursor) {
      cursor = cursor.nextSibling;
    } else {
      parent.insertBefore(node, cursor);
    }
  }
  while (cursor !== null) {
    const next = cursor.nextSibling;
    parent.removeChild(cursor);
    cursor = next;
  }
}

function stateChip(state: ApprovalView["state"]): HTMLElement {
  const known = state === "approved" || state === "denied";
  return el("span", { class: known ? `chip chip-${state}` : "chip", text: state });
}

/**
 * Builds the approvals window. It never renders transcript text: it shows only the
 * fields the core returns for each approval.
 */
export function startApprovals(root: HTMLElement): ApprovalsApp {
  let received: ApprovalList = { now_unix: 0, approvals: [] };
  let receivedAtMs = performance.now();
  let selectedId: string | null = null;
  // Counts detail requests, so a late answer to an older one is dropped.
  let detailRequest = 0;
  // The last review load that failed for the selected request, kept across list polls.
  let detailError: string | null = null;
  let rows = new Map<string, RowRef>();
  let pendingOrder: string[] = [];
  let historyOrder: string[] = [];
  // True while the operator has chosen a decided record from History. A poll then leaves the
  // selection alone, as it does for a pending one; choosing the Pending tab ends it.
  let browsingHistory = false;
  let focusedOnce = false;
  let decidedId: string | null = null;
  // The decided review's result, repeated as the notice when the window moves on.
  let decidedMessage: string | null = null;

  const badge = el("span", { class: "badge", attrs: { "aria-label": "Pending approvals" } });
  badge.hidden = true;
  const emptyNote = el(
    "div",
    { class: "empty-state" },
    tile("check", "large"),
    el("p", { text: "No approvals are waiting." }),
  );
  const pendingList = el("ul", { class: "approvals-ul" });
  const historyEmpty = el(
    "div",
    { class: "empty-state" },
    tile("list", "large"),
    el("p", { text: "Nothing has been decided yet." }),
  );
  const historyList = el("ul", { class: "approvals-ul" });
  const queuePanel = (id: string, ...children: HTMLElement[]): HTMLElement =>
    el(
      "div",
      {
        class: "queue-panel",
        attrs: { id, role: "tabpanel", "aria-labelledby": tabIdFor(id) },
      },
      ...children,
    );
  const pendingPanel = queuePanel("pending-panel", emptyNote, pendingList);
  const historyPanel = queuePanel("history-panel", historyEmpty, historyList);
  historyPanel.hidden = true;

  function showTab(id: QueueTab): void {
    pendingPanel.hidden = id !== "pending";
    historyPanel.hidden = id !== "history";
  }

  /** The operator chose a tab. Returning to Pending puts a pending request under review again. */
  function chooseTab(id: QueueTab): void {
    showTab(id);
    if (id === "pending" && browsingHistory) {
      browsingHistory = false;
      autoSelect();
    }
  }

  const tabs = createTabs<QueueTab>(
    "Approval queue",
    [
      { id: "pending", label: "Pending (0)", panelId: "pending-panel" },
      { id: "history", label: "History (0)", panelId: "history-panel" },
    ],
    "pending",
    chooseTab,
  );
  const queue = el(
    "aside",
    { class: "queue", attrs: { id: "approval-queue", tabindex: "-1", "aria-label": "Queue" } },
    tabs.element,
    pendingPanel,
    historyPanel,
  );
  const errorLine = el("p", { class: "error", attrs: { role: "status" } });
  errorLine.hidden = true;
  const noticeLine = el("p", { class: "notice", attrs: { role: "status" } });
  noticeLine.hidden = true;
  const review = createReviewPanel({
    reload: (id, notice) => loadDetail(id, { notice, focus: true }),
    onDecided: (view, message) => {
      decidedId = view.id;
      decidedMessage = message;
      void poller.tick();
    },
  });
  const queueSplitter = createSplitter({
    label: "approval list",
    section: queue,
    neighbour: review.element,
    placement: "after",
    vertical: QUEUE_WIDTH,
    horizontal: QUEUE_HEIGHT,
    orientation: queueOrientation,
  });

  replaceChildren(
    root,
    el(
      "main",
      { class: "approvals" },
      el(
        "header",
        { class: "approvals-header" },
        el("h1", { class: "brand-title" }, brandMark(), "Approvals"),
        badge,
        el("p", {
          class: "intro",
          text: "Approving lets a request run once. If its turn is waiting, it runs as soon as you approve; otherwise the model's next identical request runs it.",
        }),
      ),
      errorLine,
      noticeLine,
      el("div", { class: "approvals-body" }, queue, queueSplitter.element, review.element),
    ),
  );

  function elapsedMs(): number {
    return performance.now() - receivedAtMs;
  }

  function updateCountdowns(): void {
    for (const row of rows.values()) {
      if (row.expires === null || row.countdown === null) {
        continue;
      }
      const left = remainingSeconds(row.expires, received.now_unix, elapsedMs());
      const label = left === 0 ? "expired" : `expires in ${formatCountdown(left)}`;
      if (row.countdown.textContent !== label) {
        replaceChildren(row.countdown, label);
      }
      row.li.classList.toggle("expired", left === 0);
    }
  }

  function syncSelection(): void {
    for (const [id, row] of rows) {
      row.button.setAttribute("aria-pressed", String(id === selectedId));
    }
  }

  /**
   * One queue row: a button that selects the record. A pending row ends in its countdown; a
   * decided row says when it was created and ends in its state, and its review is read only.
   */
  function approvalRow(approval: ApprovalView, pending: boolean): RowRef {
    const signature = signatureOf(approval);
    const title = el(
      "span",
      { class: "row-title" },
      el("span", { class: "op", text: operationLabel(approval.operation) }),
      el("span", { class: "summary clamp-1", text: approval.summary }),
    );
    const who = [approval.session_title, approval.folder_display]
      .filter((part): part is string => part !== null)
      .join(" · ");
    const countdown = pending ? el("span", { class: "countdown" }) : null;
    const select = el(
      "button",
      { class: "approval-button" },
      tile(operationIcon(approval.operation)),
      el(
        "span",
        { class: "row-text" },
        title,
        pending
          ? el("span", { class: "who clamp-1", text: who === "" ? "Unknown session" : who })
          : el("span", { class: "when", text: `Created ${formatUnix(approval.created_unix)}` }),
      ),
      countdown ?? stateChip(approval.state),
    );
    select.type = "button";
    select.setAttribute("aria-pressed", String(approval.id === selectedId));
    select.dataset.approvalId = approval.id;
    select.addEventListener("click", () => {
      browsingHistory = !pending;
      selectApproval(approval.id, { focus: true });
    });
    return {
      li: el("li", { class: pending ? "approval pending" : "approval decided" }, select),
      signature,
      expires: pending ? approval.expires_unix : null,
      countdown,
      button: select,
    };
  }

  function draw(): void {
    const activeId =
      document.activeElement instanceof HTMLElement
        ? document.activeElement.dataset.approvalId
        : undefined;
    const { pending, decided } = orderApprovals(received.approvals);
    const next = new Map<string, RowRef>();
    const rowsFor = (list: ApprovalView[], isPending: boolean): HTMLElement[] =>
      list.map((approval) => {
        const old = rows.get(approval.id);
        const row =
          old !== undefined && old.signature === signatureOf(approval)
            ? old
            : approvalRow(approval, isPending);
        next.set(approval.id, row);
        return row.li;
      });
    const pendingNodes = rowsFor(pending, true);
    const decidedNodes = rowsFor(decided, false);
    rows = next;
    pendingOrder = pending.map((a) => a.id);
    historyOrder = decided.map((a) => a.id);
    reconcile(pendingList, pendingNodes);
    reconcile(historyList, decidedNodes);
    emptyNote.hidden = pending.length > 0;
    pendingList.hidden = pending.length === 0;
    historyEmpty.hidden = decided.length > 0;
    historyList.hidden = decided.length === 0;
    tabs.setLabel("pending", `Pending (${pending.length})`);
    tabs.setLabel("history", `History (${decided.length})`);
    const count = String(pending.length);
    if (badge.textContent !== count) {
      replaceChildren(badge, count);
    }
    badge.hidden = pending.length === 0;
    syncSelection();
    updateCountdowns();
    if (activeId !== undefined) {
      const focused = rows.get(activeId)?.button;
      if (focused !== undefined && document.activeElement !== focused) {
        focused.focus();
      }
    }
  }

  function showNotice(message: string | null): void {
    replaceChildren(noticeLine, message ?? "");
    noticeLine.hidden = message === null;
  }

  function showError(message: string | null): void {
    replaceChildren(errorLine, message ?? "");
    errorLine.hidden = message === null;
  }

  /**
   * Loads one review. Only the newest request's answer is shown: a new detail request replaces
   * the approval's review token in core, so an older answer arriving late would carry a token
   * that no longer works. A reload for a request that is no longer selected (a decision that
   * failed after the operator moved on) is ignored before it counts, so it cannot discard the
   * selected request's answer.
   */
  async function loadDetail(id: string, options: ShowOptions = {}): Promise<void> {
    if (selectedId !== id) {
      return;
    }
    detailRequest += 1;
    const request = detailRequest;
    const current = (): boolean => request === detailRequest && selectedId === id;
    try {
      const detail = await approvalsApi.detail(id);
      if (current()) {
        setDetailError(null);
        review.show(detail, options);
      }
    } catch (reason) {
      if (current()) {
        const error = toIpcError(reason);
        review.clear();
        setDetailError(`${error.message} (${error.code})`);
      }
    }
  }

  /**
   * A failed review load stays on screen until the operator selects a request or a review is
   * shown; a successful list poll does not clear it. The poll never retries the load, because
   * each detail request is an audited read that replaces the review token.
   */
  function setDetailError(message: string | null): void {
    if (detailError === message) {
      return;
    }
    detailError = message;
    showError(message);
  }

  /** Selects a request (or none) and loads its review. Every call starts a fresh review. */
  function selectApproval(id: string | null, options: ShowOptions = {}): void {
    setDetailError(null);
    selectedId = id;
    syncSelection();
    if (id === null) {
      review.clear();
      return;
    }
    void loadDetail(id, options);
  }

  /** Escape in the review: back to the selected row, on whichever tab lists it. */
  function focusSelectedRow(): void {
    const row = selectedId === null ? undefined : rows.get(selectedId);
    const tab: QueueTab =
      selectedId !== null && historyOrder.includes(selectedId) ? "history" : "pending";
    if (tabs.current() !== tab) {
      tabs.select(tab);
      showTab(tab);
    }
    (row?.button ?? queue).focus();
  }

  /**
   * Keeps a pending request selected. It changes the selection only when the selected one is
   * no longer pending; a poll that merely adds a request leaves it alone. A decided record the
   * operator chose from History stays selected while it is listed.
   */
  function autoSelect(): void {
    const { pending } = orderApprovals(received.approvals);
    const selected = received.approvals.find((a) => a.id === selectedId);
    if (selectedId !== null && selected?.state === "pending") {
      return;
    }
    if (browsingHistory && selected !== undefined) {
      return;
    }
    browsingHistory = false;
    const first = pending[0]?.id ?? null;
    if (selectedId !== null && selectedId === decidedId) {
      if (first === null) {
        return;
      }
      decidedId = null;
      showNotice(decidedMessage ?? `Decision recorded: ${selected?.state ?? "recorded"}.`);
      decidedMessage = null;
      selectApproval(first, { focus: true });
      return;
    }
    if (first !== selectedId) {
      selectApproval(first);
    }
  }

  async function refresh(): Promise<void> {
    try {
      received = await approvalsApi.list();
      receivedAtMs = performance.now();
      showError(detailError);
    } catch (reason) {
      const error = toIpcError(reason);
      showError(`${error.message} (${error.code})`);
      return;
    }
    draw();
    autoSelect();
    if (!focusedOnce) {
      focusedOnce = true;
      const first = selectedId === null ? undefined : rows.get(selectedId)?.button;
      (first ?? pendingList.querySelector<HTMLElement>(".approval-button") ?? queue).focus();
    }
  }

  /** The up and down arrow keys move the selection within one list. */
  function arrowKeys(list: HTMLElement, order: () => readonly string[], history: boolean): void {
    list.addEventListener("keydown", (event) => {
      if (event.key !== "ArrowDown" && event.key !== "ArrowUp") {
        return;
      }
      const target = event.target;
      const current = target instanceof HTMLElement ? target.dataset.approvalId : undefined;
      const ids = order();
      const index = current === undefined ? -1 : ids.indexOf(current);
      if (index < 0) {
        return;
      }
      event.preventDefault();
      const nextId = ids[index + (event.key === "ArrowDown" ? 1 : -1)];
      if (nextId === undefined) {
        return;
      }
      browsingHistory = history;
      selectApproval(nextId);
      rows.get(nextId)?.button.focus();
    });
  }
  arrowKeys(pendingList, () => pendingOrder, false);
  arrowKeys(historyList, () => historyOrder, true);
  review.element.addEventListener("keydown", (event) => {
    if (event.key === "Escape") {
      event.preventDefault();
      focusSelectedRow();
    }
  });

  const poller = createPoller(refresh, LIST_POLL_MS);
  const countdownTimer = setInterval(updateCountdowns, COUNTDOWN_MS);
  void poller.tick();
  poller.start();

  /**
   * Rust shows and may focus this window when a turn starts waiting (ADR-0105); the
   * list should not wait for the next poll. A tick changes only the list: the selection
   * rule above still keeps a pending request under review.
   */
  function onWindowFocus(): void {
    void poller.tick();
  }
  window.addEventListener("focus", onWindowFocus);

  return {
    dispose() {
      window.removeEventListener("focus", onWindowFocus);
      poller.stop();
      clearInterval(countdownTimer);
      queueSplitter.dispose();
      review.dispose();
    },
  };
}
