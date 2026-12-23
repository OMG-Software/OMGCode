import { el } from "../dom";
import type { ReviewHostView, WorkspaceSettingsView } from "../ipc/types";
import type { SectionContext } from "./context";
import { facts, settingInfo } from "./parts";

/** Help for the workspace's source control accounts (ADR-0149). */
export const ACCOUNTS_HELP =
  "The model's git push, fetch, pull, clone, and ls-remote in this workspace, and gh for a " +
  "GitHub account, use the accounts turned on here, and so does a new session's Fetch origin " +
  "first. A worktree uses its parent's. Each such command still needs Execute and " +
  "Task network, and a system dialog names the account and where its token goes before it is " +
  "turned on. Turning one off stops the runs that use it. One account of each host at a time: " +
  "turning on a second replaces the first.";

export const ACCOUNTS_EMPTY =
  "No source control account is recorded. Add one under System > Source control.";

/** The accessible name of one account's switch. */
export function useAccountLabel(name: string): string {
  return `Use ${name} in this workspace`;
}

/** Whether the workspace uses `name`, compared as core compares names: case-insensitively. */
function selected(workspace: WorkspaceSettingsView, name: string): boolean {
  const wanted = name.toLowerCase();
  return workspace.source_control_accounts.some((account) => account.toLowerCase() === wanted);
}

/** How an account authenticates, for its information popover. */
function authentication(account: ReviewHostView): string {
  if (account.credential_manager !== null) {
    return `Git Credential Manager login as ${account.credential_manager}`;
  }
  if (account.sign_in !== null) {
    return `GitHub sign-in as @${account.sign_in.login}`;
  }
  return "Stored token";
}

function accountSwitch(
  workspace: WorkspaceSettingsView,
  account: ReviewHostView,
  { submit, actions }: SectionContext,
): HTMLElement {
  const box = el("input", {
    class: "switch",
    attrs: {
      type: "checkbox",
      id: `workspace-account-${account.name}`,
      "aria-label": useAccountLabel(account.name),
    },
  });
  box.checked = selected(workspace, account.name);
  box.addEventListener("change", () => {
    const id = workspace.workspace_id;
    submit(
      box.checked
        ? actions.selectSourceControlAccount(id, account.name)
        : actions.deselectSourceControlAccount(id, account.name),
    );
  });
  return el(
    "div",
    { class: "toggle workspace-profile" },
    box,
    settingInfo(
      account.name,
      facts([
        ["Provider", account.kind_label],
        ["REST address", account.rest_origin],
        ["Authentication", authentication(account)],
      ]),
      el("label", { class: "perm-label", text: account.name, attrs: { for: box.id } }),
    ),
  );
}

/**
 * One switch per source control account (ADR-0149). Turning a switch on asks Rust to let the
 * workspace use the account, after a system confirmation; turning it off asks Rust to stop. The
 * window sends the workspace and the account name only, and the switch shows the recorded state
 * again after every change.
 */
export function workspaceAccountsBlock(
  workspace: WorkspaceSettingsView,
  ctx: SectionContext,
): HTMLElement {
  const accounts = ctx.overview.review_hosts;
  return el(
    "div",
    { class: "workspace-profiles workspace-accounts inset" },
    settingInfo("Source control accounts", ACCOUNTS_HELP),
    accounts.length === 0
      ? el("p", { class: "empty", text: ACCOUNTS_EMPTY })
      : el(
          "div",
          { class: "workspace-profile-list" },
          ...accounts.map((account) => accountSwitch(workspace, account, ctx)),
        ),
  );
}
