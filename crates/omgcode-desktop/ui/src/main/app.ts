import { button, el, replaceChildren } from "../dom";
import { api } from "../ipc/client";
import type { SessionSummary } from "../ipc/types";
import { createPoller } from "../poll";
import { createConnectionModel } from "./connection_state";
import { createContextTab } from "./context_tab";
import { createConversation } from "./conversation";
import { createFileViewer } from "./file_viewer";
import { createFilesTab } from "./files_tab";
import { createGitTab } from "./git_tab";
import { createShellLayout } from "./layout";
import { createModelBox, MODEL_RAIL_LABEL } from "./model_box";
import { createNewReviewDialog } from "./new_review";
import { createNewSessionDialog } from "./new_session";
import { panelTab } from "./panel_tab";
import { createPrContextTab } from "./pr_context_tab";
import { createProcessesTab } from "./processes_tab";
import { createSidePanel } from "./side_panel";
import { createSidebar } from "./sidebar";
import { createStatusFooter } from "./status_footer";
import { createTerminalTab } from "./terminal_panel";
import { REVIEW_FOLDER_LABEL } from "./tree";
import { createUpdateNotice, UPDATE_POLL_MS } from "./update_notice";
import { createWebTab } from "./web_tab";

export const APPROVALS_POLL_MS = 3000;

/**
 * The right-hand panel's tabs for a review session (ADR-0144): its folder, the per-part context
 * estimate, and the pull request's context. There is no Terminal (the folder holds untrusted code
 * and the operator's shell runs outside the sandbox), no Git, no Processes and no Web.
 */
export const REVIEW_TAB_IDS: readonly string[] = ["files", "context", "pr-context"];
/** The tab only a review session has. */
const REVIEW_ONLY_TAB_ID = "pr-context";

/** Whether the right-hand panel offers a tab for a review session, or for any other session. */
function offersTab(id: string, review: boolean): boolean {
  return review ? REVIEW_TAB_IDS.includes(id) : id !== REVIEW_ONLY_TAB_ID;
}

export interface MainApp {
  dispose(): void;
}

/** Builds the main window inside `root` and starts the approvals-count poll. */
export function startMain(root: HTMLElement): MainApp {
  const statusBar = el("div", {
    class: "statusbar",
    attrs: { role: "status", "aria-live": "polite" },
  });
  statusBar.hidden = true;

  function clearNotice(): void {
    // `hidden` alone is not enough while a stylesheet rule sets `display` on
    // the bar (see `.statusbar[hidden]`), so the content is removed too.
    replaceChildren(statusBar);
    statusBar.hidden = true;
  }

  function showError(text: string): void {
    replaceChildren(statusBar, el("span", { text }), button("Dismiss", clearNotice));
    statusBar.hidden = false;
  }

  async function showApprovals(): Promise<void> {
    try {
      await api.approvalsShowWindow();
    } catch {
      showError("The approvals window could not be opened.");
    }
  }

  async function showSettings(): Promise<void> {
    try {
      await api.settingsShowWindow();
    } catch {
      showError("The settings window could not be opened.");
    }
  }

  // The open session's provider and model: one source of truth for the model box's dropdowns and
  // the open session's status read (ADR-0071). The box sits in the side panel footer (ADR-0089).
  const connection = createConnectionModel();
  void connection.open(null);
  const modelBox = createModelBox(connection);
  const footer = createStatusFooter({
    connection,
    onShowApprovals: () => void showApprovals(),
  });
  const conversation = createConversation({
    connection,
    modelBox,
    onSessionShown: (session) => showSession(session),
    onTreeChanged: () => {
      void sidebar.refresh();
      footer.refresh();
      // A turn may have edited files, run commands, or grown the history. Each tab reads again
      // only while visible; a hidden one reads when it is next shown.
      files.refresh();
      for (const tab of sessionTabs) {
        tab.refresh();
      }
    },
  });
  const sidebar = createSidebar({
    onOpen: (session, folder, seq) => {
      void connection.open(session.session_id);
      showSession(session);
      footer.showSession(session, folder);
      void conversation.open(session, folder, seq);
    },
    onNewSession: () => void newSession.show(),
    onNewReview: () => void newReview.show(),
    onNewSessionIn: (folder) => void newSession.show(folder),
    onShowApprovals: () => void showApprovals(),
    onShowSettings: () => void showSettings(),
    onCollapse: () => layout.left.setCollapsed(true),
    onExpand: () => layout.left.setCollapsed(false),
  });
  // The right-hand panel's tabs (ADR-0072, ADR-0083, ADR-0085 to ADR-0087, ADR-0098, ADR-0144). One
  // entry adds one tab. The session views read only while their tab is visible.
  // One read-only file viewer for the Files and Git tabs' file menus (ADR-0155).
  const fileViewer = createFileViewer();
  const files = createFilesTab(fileViewer);
  const terminal = createTerminalTab();
  const sessionTabs = [
    panelTab({ id: "git", label: "Git", icon: "gitStatus" }, createGitTab(fileViewer)),
    panelTab({ id: "processes", label: "Processes", icon: "processes" }, createProcessesTab()),
    panelTab({ id: "web", label: "Web", icon: "web" }, createWebTab()),
    panelTab({ id: "context", label: "Context", icon: "context" }, createContextTab()),
    panelTab({ id: REVIEW_ONLY_TAB_ID, label: "PR context", icon: "review" }, createPrContextTab()),
  ];
  const tabIds = ["terminal", "files", ...sessionTabs.map((tab) => tab.id)];
  /**
   * The session the tabs show and its review state, so a session whose state did not change changes
   * nothing.
   */
  let shown: { id: string; review: SessionSummary["review"] } | null = null;
  /**
   * Points every tab at the open session and offers the tabs its kind has. A review session reads
   * nothing through the Terminal, Git, Processes, and Web tabs: they are not offered and are given
   * no session (ADR-0144).
   */
  function showSession(session: SessionSummary): void {
    const review = session.review !== null;
    if (shown !== null && shown.id === session.session_id && shown.review === session.review) {
      return;
    }
    const closedNow =
      shown !== null &&
      shown.id === session.session_id &&
      shown.review === "open" &&
      session.review === "closed";
    shown = { id: session.session_id, review: session.review };
    if (closedNow) {
      // The review's folder and pull request are gone: read them again, so the tabs say so.
      files.refresh();
      for (const tab of sessionTabs) {
        tab.refresh();
      }
      return;
    }
    sidePanel.setAvailable(tabIds.filter((id) => offersTab(id, review)));
    files.setReview(review);
    files.setSession(session.session_id);
    terminal.setSession(review ? null : session.session_id);
    for (const tab of sessionTabs) {
      tab.setSession(offersTab(tab.id, review) ? session.session_id : null);
    }
  }
  const sidePanel = createSidePanel(
    [terminal, files, ...sessionTabs],
    {
      onCollapse: () => layout.right.setCollapsed(true),
      onExpand: () => layout.right.setCollapsed(false),
    },
    { railActions: [{ icon: "model", label: MODEL_RAIL_LABEL }] },
  );
  sidePanel.footer.append(modelBox.element);
  // No session is open yet, so the tab only a review session has is not offered.
  sidePanel.setAvailable(tabIds.filter((id) => offersTab(id, false)));
  // Sessions, conversation, and the side panel, with a resizable, collapsible panel each side (ADR-0072).
  const layout = createShellLayout({
    left: sidebar,
    center: conversation.element,
    right: sidePanel,
  });
  const newSession = createNewSessionDialog((session, folder) => {
    sidebar.setSelected(session.session_id);
    void connection.open(session.session_id);
    showSession(session);
    footer.showSession(session, folder);
    void conversation.open(session, folder, null);
    void sidebar.refresh();
  });
  const newReview = createNewReviewDialog((session) => {
    sidebar.setSelected(session.session_id);
    void connection.open(session.session_id);
    showSession(session);
    footer.showSession(session, REVIEW_FOLDER_LABEL);
    void conversation.open(session, REVIEW_FOLDER_LABEL, null);
    void sidebar.refresh();
  });

  // The update notice (ADR-0161). Rust contacts GitHub only while Check for updates is on.
  const updateNotice = createUpdateNotice();

  replaceChildren(
    root,
    layout.element,
    updateNotice.element,
    statusBar,
    footer.element,
    newSession.element,
    newReview.element,
    fileViewer.element,
  );

  const approvalsPoller = createPoller(async () => {
    const { pending } = await api.approvalsSummary();
    sidebar.setPending(pending);
    footer.setPending(pending);
  }, APPROVALS_POLL_MS);

  const updatePoller = createPoller(async () => {
    updateNotice.show(await api.updateCheck());
  }, UPDATE_POLL_MS);

  void sidebar.refresh();
  void approvalsPoller.tick();
  approvalsPoller.start();
  void updatePoller.tick();
  updatePoller.start();
  api.appInfo().then(
    (info) => sidebar.setVersion(info.version),
    () => undefined,
  );

  return {
    dispose() {
      approvalsPoller.stop();
      updatePoller.stop();
      newReview.dispose();
      layout.dispose();
      sidePanel.dispose();
      conversation.dispose();
      modelBox.dispose();
      for (const tab of sessionTabs) {
        tab.dispose();
      }
      terminal.dispose();
      sidebar.dispose();
      footer.dispose();
      connection.dispose();
    },
  };
}
