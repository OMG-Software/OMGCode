import { button, el } from "../dom";
import type { GitWorkerState, WorkspaceSettingsView } from "../ipc/types";
import type { SectionContext } from "./context";
import { REPAIR_ACCESS_LABEL } from "./execution_forms";
import { settingInfo } from "./parts";

/** Help for the Git worker line (ADR-0139). */
export const GIT_WORKER_HELP =
  "Both model Git tools run in the Git worker, the omgcode executable beside the desktop " +
  "application, started inside this workspace's sandbox. On Windows the sandbox must be able to " +
  "read the worker's folder and write the workspace folder. Read and Git still decide whether " +
  "each tool is offered.";

export const GIT_WORKER_GRANT_LABEL = "Grant the Git worker's folder…";

/** The states a missing or broken sandbox grant causes, which the repair can end (ADR-0181). */
const REPAIRABLE: ReadonlySet<GitWorkerState> = new Set([
  "grants_unsettled",
  "folder_not_granted",
  "workspace_not_granted",
]);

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
    "page, or use Repair sandbox access….",
  folder_unavailable:
    "The Git tools are not offered: the folder that holds the Git worker cannot be opened now, " +
    "so whether this workspace's sandbox can read it cannot be checked.",
  folder_not_granted:
    "The Git tools are not offered: this workspace's sandbox cannot read the folder that holds " +
    "the Git worker. Each new copy of OMGCode needs the grant again. Repair sandbox access… " +
    "makes it for every workspace and removes the grants of earlier copies.",
  workspace_not_granted:
    "The Git tools are not offered: this workspace's sandbox has no read-write grant on the " +
    "workspace folder, which every run in it needs. Register the folder again to grant it, or " +
    "use Repair sandbox access… or, on the Sandbox grants page, Grant the workspace folder….",
};

/** The sentence for a Git worker state. */
export function gitWorkerMessage(state: GitWorkerState): string {
  return GIT_WORKER_MESSAGES[state];
}

/**
 * Whether the Git tools are offered for the workspace, and, when the sandbox cannot read the
 * worker's folder, the folder and a button that grants it (ADR-0139). A state that a grant causes
 * also offers the repair of every sandbox grant (ADR-0181). The window sends only the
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
    REPAIRABLE.has(worker.state)
      ? el(
          "div",
          { class: "row-actions" },
          grantable
            ? button(GIT_WORKER_GRANT_LABEL, () =>
                submit(actions.grantGitWorkerFolder(workspace.workspace_id)),
              )
            : null,
          button(REPAIR_ACCESS_LABEL, () => submit(actions.repairAccess())),
        )
      : null,
  );
}
