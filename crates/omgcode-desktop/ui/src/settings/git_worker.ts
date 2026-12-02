import { button, el } from "../dom";
import type { GitWorkerState, WorkspaceSettingsView } from "../ipc/types";
import type { SectionContext } from "./context";
import { settingInfo } from "./parts";

/** Help for the Git worker line (ADR-0139). */
export const GIT_WORKER_HELP =
  "Both model Git tools run in the Git worker, the omgcode executable beside the desktop " +
  "application, started inside this workspace's sandbox. On Windows the sandbox must be able to " +
  "read the worker's folder and write the workspace folder. Read and Git still decide whether " +
  "each tool is offered.";

export const GIT_WORKER_GRANT_LABEL = "Grant the Git worker's folder…";

/** What each state means for the operator. */
const GIT_WORKER_MESSAGES: Readonly<Record<GitWorkerState, string>> = {
  ready: "The Git tools are offered. The Git worker runs them in this workspace's sandbox.",
  no_program:
    "The Git tools are not offered: no omgcode executable sits beside the desktop application. " +
    "Keep the two in the same folder.",
  unavailable: "The Git tools are not offered: the workspace's folder cannot be used now.",
  grants_unsettled:
    "The Git tools are not offered: a sandbox grant of this workspace is pending or being " +
    "revoked, and nothing runs in the sandbox until it settles. Revoke it on the Sandbox grants " +
    "page. A grant on a folder that was moved can be revoked once the folder is back at its " +
    "path; one on a folder that was deleted cannot be.",
  folder_unavailable:
    "The Git tools are not offered: the folder that holds the Git worker cannot be opened now, " +
    "so whether this workspace's sandbox can read it cannot be checked.",
  folder_not_granted:
    "The Git tools are not offered: this workspace's sandbox cannot read the folder that holds " +
    "the Git worker. A copy of OMGCode extracted again after its folder was deleted needs the " +
    "grant again. If an earlier copy's folder was deleted, leave its grant listed: it cannot be " +
    "revoked, and trying stops every run in this workspace.",
  workspace_not_granted:
    "The Git tools are not offered: this workspace's sandbox has no read-write grant on the " +
    "workspace folder, which every run in it needs. Register the folder again to grant it, or " +
    "use Grant the workspace folder… on the Sandbox grants page.",
};

/** The sentence for a Git worker state. */
export function gitWorkerMessage(state: GitWorkerState): string {
  return GIT_WORKER_MESSAGES[state];
}

/**
 * Whether the Git tools are offered for the workspace, and, when the sandbox cannot read the
 * worker's folder, the folder and a button that grants it (ADR-0139). The window sends only the
 * workspace: Rust finds the folder again, refuses one that is too broad, and names it in a native
 * confirmation before anything changes.
 */
export function gitWorkerBlock(
  workspace: WorkspaceSettingsView,
  { submit, actions }: SectionContext,
): HTMLElement {
  const worker = workspace.git_worker;
  const ready = worker.state === "ready";
  const grantable = worker.state === "folder_not_granted";
  return el(
    "div",
    { class: "git-worker inset" },
    el(
      "div",
      { class: "setting-summary" },
      settingInfo("Git worker", GIT_WORKER_HELP),
      el("span", {
        class: "muted git-worker-state",
        text: ready ? "Ready" : "Not offered",
      }),
    ),
    el("p", {
      class: ready ? "muted git-worker-message" : "notice git-worker-message",
      text: gitWorkerMessage(worker.state),
    }),
    grantable && worker.folder_display !== null
      ? el("p", { class: "root git-worker-folder", text: worker.folder_display })
      : null,
    grantable
      ? el(
          "div",
          { class: "row-actions" },
          button(GIT_WORKER_GRANT_LABEL, () =>
            submit(actions.grantGitWorkerFolder(workspace.workspace_id)),
          ),
        )
      : null,
  );
}
