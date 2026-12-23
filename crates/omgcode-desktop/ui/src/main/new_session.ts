import { button, el, replaceChildren } from "../dom";
import { api } from "../ipc/client";
import { toIpcError } from "../ipc/errors";
import type { ConnectionStatus, SessionSummary, WorkspaceChoice } from "../ipc/types";
import { pageHead } from "../ui/cards";
import { closeDialog, openDialog } from "../ui/dialog";
import { TITLE_MAX_BYTES, titleProblem } from "./model";
import { createSetupFields } from "./setup_fields";

export interface NewSessionDialog {
  element: HTMLDialogElement;
  /**
   * Loads the workspace list and opens the dialog. With `folder`, the workspace that shows that
   * folder is selected; when none does, the dialog says so and offers Settings instead of a form.
   */
  show(folder?: string): Promise<void>;
}

/** The help under **Fetch origin first** (ADR-0164). */
export const FETCH_HELP =
  "Runs git fetch origin through the trusted runner before the worktree is created. It needs the workspace's execute, read, write, and task networking preferences set to Allow or Ask, a Git toolchain profile assigned to the workspace, and a source control account for a private remote, turned on in the workspace's settings. A worktree without a fetch needs none of these. The new branch starts from the branch that origin/HEAD points to, or else the first of origin/main, origin/master, main, and master that exists. Without a fetch, origin's branches are as last fetched.";

/** The workspace's preferences, using the same labels as Settings. */
function permissionText(choice: WorkspaceChoice): string {
  const labels = { allow: "Allow", prompt: "Ask", deny: "Deny" };
  const tools = choice.model_tools ? "Model tools on." : "Model tools off.";
  return `${tools} Read ${labels[choice.read]}, write ${labels[choice.write]}, execute ${labels[choice.execute]}.`;
}

/**
 * Builds the new-session dialog. `onCreated` receives the new summary and the folder
 * label of the chosen workspace.
 */
/**
 * The folder of the workspace group that holds the new session `id`, or `fallback` when the tree
 * cannot be read or does not list it yet.
 */
async function createdFolder(id: string, fallback: string): Promise<string> {
  try {
    const tree = await api.sessionTree("active", "updated", true);
    const group = tree.groups.find((g) => g.sessions.some((s) => s.session_id === id));
    return group?.folder_display ?? fallback;
  } catch {
    return fallback;
  }
}

export function createNewSessionDialog(
  onCreated: (session: SessionSummary, folder: string) => void,
): NewSessionDialog {
  const dialog = el("dialog", {
    class: "dialog",
    attrs: { "aria-labelledby": "new-session-title" },
  });
  let opening = 0;
  let creating = false;
  dialog.addEventListener("cancel", (event) => {
    if (creating) {
      event.preventDefault();
    }
  });

  const open = (): void => openDialog(dialog);
  const close = (): void => closeDialog(dialog);

  // A page header like the other windows' (ADR-0137): an eyebrow, then the dialog's title.
  const heading = pageHead(
    "Sessions",
    el("h2", { class: "page-title", text: "New session", attrs: { id: "new-session-title" } }),
    null,
  );

  function showMessage(message: string, ...actions: HTMLButtonElement[]): void {
    replaceChildren(
      dialog,
      heading,
      el("p", { text: message }),
      el("div", { class: "dialog-actions" }, ...actions, button("Close", close)),
    );
  }

  /** Shows the settings window, where workspaces are registered, and closes this dialog. */
  function openSettings(): void {
    close();
    api.settingsShowWindow().catch(() => {
      // The settings window is optional here; a failure leaves the main window as it was.
    });
  }

  function showForm(
    workspaces: WorkspaceChoice[],
    status: ConnectionStatus,
    folder?: string,
  ): void {
    const opened = opening;
    const isCurrent = (): boolean => opened === opening && dialog.open;
    const select = el("select", { attrs: { "aria-label": "Workspace" } });
    for (const choice of workspaces) {
      const option = el("option", { text: choice.folder_display });
      option.value = choice.workspace_id;
      select.appendChild(option);
    }
    const detail = el("p", { class: "muted" });
    const title = el("input", {
      attrs: { type: "text", "aria-label": "Title", autocomplete: "off" },
    });
    // A session worktree (ADR-0164): on by default, hidden for a workspace that is itself a
    // worktree. Fetching first is off by default and needs the worktree.
    const worktree = el("input", { attrs: { type: "checkbox" } });
    worktree.checked = true;
    const fetchFirst = el("input", { attrs: { type: "checkbox" } });
    const worktreeFields = el(
      "div",
      { class: "worktree-fields" },
      el(
        "label",
        { class: "field field-check" },
        worktree,
        el("span", { text: "Create a worktree" }),
      ),
      el(
        "label",
        { class: "field field-check" },
        fetchFirst,
        el("span", { text: "Fetch origin first" }),
      ),
      el("p", { class: "muted worktree-help", text: FETCH_HELP }),
    );
    const error = el("p", { class: "error", attrs: { role: "alert" } });
    error.hidden = true;
    const create = el("button", { class: "primary", text: "Create" });
    create.type = "button";
    const closeButton = button("Close", close);

    function showError(message: string): void {
      replaceChildren(error, message);
      error.hidden = message === "";
    }

    function syncControls(): void {
      create.disabled = fields.loading() || creating || !fields.ready();
      closeButton.disabled = creating;
      select.disabled = creating;
      title.disabled = creating;
      worktree.disabled = creating;
      fetchFirst.disabled = creating || !worktree.checked;
    }

    const fields = createSetupFields(status, { isCurrent, showError, onChange: syncControls });

    /** Whether the chosen workspace can get a worktree: a worktree workspace cannot. */
    function worktreeOffered(): boolean {
      const choice = workspaces.find((w) => w.workspace_id === select.value);
      return choice !== undefined && choice.parent_workspace_id === null;
    }

    function syncDetail(): void {
      const choice = workspaces.find((w) => w.workspace_id === select.value);
      replaceChildren(detail, choice === undefined ? "" : permissionText(choice));
      worktreeFields.hidden = !worktreeOffered();
    }
    worktree.addEventListener("change", () => {
      if (!worktree.checked) {
        fetchFirst.checked = false;
      }
      syncControls();
    });
    // The setup load (`fields.start`) lists the connection's providers, models, and efforts and
    // takes no workspace, so a preselected workspace needs no reload: it reaches the new session
    // only through this select, which `syncDetail` and `create` both read.
    const preselected = workspaces.find((w) => w.folder_display === folder);
    if (preselected !== undefined) {
      select.value = preselected.workspace_id;
    }
    select.addEventListener("change", syncDetail);
    syncDetail();

    create.addEventListener("click", () => {
      const problem = titleProblem(title.value);
      if (problem !== null) {
        showError(problem);
        return;
      }
      const choice = workspaces.find((w) => w.workspace_id === select.value);
      const setup = fields.choice();
      if (choice === undefined || setup === null || fields.loading() || creating) {
        return;
      }
      const modelProblem = fields.problem();
      if (modelProblem !== null) {
        showError(modelProblem);
        return;
      }
      creating = true;
      fields.setBusy(true);
      syncControls();
      showError("");
      const inWorktree = worktreeOffered() && worktree.checked;
      api
        .sessionCreate(
          choice.workspace_id,
          title.value.trim(),
          setup,
          inWorktree,
          inWorktree && fetchFirst.checked,
        )
        .then(async (session) => {
          // A worktree session runs in its new worktree, not the chosen workspace.
          const folder = inWorktree
            ? await createdFolder(session.session_id, choice.folder_display)
            : choice.folder_display;
          creating = false;
          close();
          onCreated(session, folder);
        })
        .catch((reason: unknown) => {
          const failure = toIpcError(reason);
          creating = false;
          // A setup is redeemed once, so the next create needs a new one.
          fields.discard();
          fields.setBusy(false);
          syncControls();
          showError(`${failure.message} (${failure.code})`);
        });
    });

    replaceChildren(
      dialog,
      heading,
      el("label", { class: "field" }, el("span", { text: "Workspace" }), select),
      detail,
      el(
        "label",
        { class: "field" },
        el("span", { text: `Title (up to ${TITLE_MAX_BYTES} bytes)` }),
        title,
      ),
      ...fields.nodes,
      worktreeFields,
      error,
      el("div", { class: "dialog-actions" }, fields.reload, closeButton, create),
    );
    title.focus();
    fields.start();
  }

  return {
    element: dialog,
    async show(folder?: string) {
      if (dialog.open) {
        return;
      }
      opening += 1;
      const opened = opening;
      replaceChildren(dialog, heading, el("p", { class: "muted", text: "Loading workspaces…" }));
      open();
      try {
        const list = await api.workspaceList();
        if (opened !== opening || !dialog.open) {
          return;
        }
        if (!list.development_root_set || list.workspaces.length === 0) {
          showMessage(
            "No workspaces are available. Choose a development root and register a workspace in Settings.",
            button("Open settings", openSettings),
          );
          return;
        }
        // A row names its folder by display text, which is lossy and not an identifier, so it
        // selects a workspace only when exactly one registered workspace shows that text.
        const matching =
          folder === undefined ? [] : list.workspaces.filter((w) => w.folder_display === folder);
        if (folder !== undefined && matching.length === 0) {
          showMessage(
            `${folder} is not a registered workspace, so a session cannot start there. Register it in Settings.`,
            button("Open settings", openSettings),
          );
          return;
        }
        if (matching.length > 1) {
          showMessage(
            `${matching.length} registered workspaces show the folder text ${folder}, so this row cannot tell which one to use. Start the session with New session at the top, and choose the workspace there.`,
          );
          return;
        }
        const status = await api.connectionStatus(null);
        if (opened === opening && dialog.open) {
          showForm(list.workspaces, status, folder);
        }
      } catch (reason) {
        if (opened === opening && dialog.open) {
          const failure = toIpcError(reason);
          showMessage(`${failure.message} (${failure.code})`);
        }
      }
    },
  };
}
