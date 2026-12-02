import { button, el } from "../dom";
import type { FolderFlags, GrantedFolderView, WorkspaceSettingsView } from "../ipc/types";
import type { SectionContext } from "./context";
import { settingInfo } from "./parts";

/** The most folders one workspace may be granted (ADR-0118). Core enforces it; the block shows it. */
export const MAX_GRANTED_FOLDERS = 16;

/** The operations a granted folder allows, in the order shown, with their labels. */
export const FOLDER_FLAGS: ReadonlyArray<[keyof FolderFlags, string]> = [
  ["read", "Read"],
  ["write", "Write"],
  ["execute", "Execute"],
];

/** Help for granting a folder and choosing its operations. */
export const GRANTED_FOLDERS_HELP =
  "Folders outside the workspace that the model may use. Read lets it read and list files. " +
  "Write lets it create, change, rename, and delete files, and needs Read too, because every " +
  "write first reads the file. Execute lets the workspace's commands use the folder. Each " +
  "still follows the workspace's Read, Write, and Execute settings above. A system dialog " +
  "asks before a folder is added or an operation is added.";

/** Added to the help where Execute changes the folder's permissions on disk (Windows). */
export const GRANTED_FOLDERS_SANDBOX_HELP =
  "Execute also changes the folder's permissions on disk, for the workspace's sandbox.";

export const GRANTED_FOLDERS_EMPTY = "No folder outside the workspace is granted.";
export const ADD_FOLDER_LABEL = "Choose folder…";
export const FOLDER_FLAGS_LABEL = "Operations for the next folder";
export const NEED_ONE_FLAG = "Tick at least one operation. To stop using a folder, remove it.";
export const FOLDERS_FULL = `This workspace holds ${MAX_GRANTED_FOLDERS} folders, the most allowed. Remove one to add another.`;
export const REMOVE_FOLDER_LABEL = "Remove";
export const APPLY_AGAIN_LABEL = "Apply again";
export const APPLY_AGAIN_HELP =
  "Finish a change to this folder's sandbox permissions that failed, without changing what it allows.";

/** Text the heading shows for the number of folders, such as `3 of 16`. */
export function folderCount(count: number): string {
  return `${count} of ${MAX_GRANTED_FOLDERS}`;
}

/**
 * One tick box. Its identifier is stable across a redraw, so the window's focus restoration finds
 * the replacement control and a keyboard operator keeps their place.
 */
function checkbox(
  id: string,
  label: string,
  accessibleName: string,
  checked: boolean,
  onChange: (checked: boolean) => void,
): { label: HTMLElement; input: HTMLInputElement } {
  const input = el("input", {
    attrs: { type: "checkbox", id, "aria-label": accessibleName },
  });
  input.checked = checked;
  input.addEventListener("change", () => onChange(input.checked));
  return { label: el("label", { class: "folder-flag" }, input, label), input };
}

function flagsOf(folder: GrantedFolderView): FolderFlags {
  return { read: folder.read, write: folder.write, execute: folder.execute };
}

function anyFlag(flags: FolderFlags): boolean {
  return flags.read || flags.write || flags.execute;
}

/**
 * The set a tick leads to. The model's file-write tools read their target first, so Write is of
 * no use to them without Read: ticking Write ticks Read, and clearing Read clears Write unless
 * Execute is ticked, when Write still lets a command change the folder. Clearing Execute with
 * Read off clears Write too, since nothing is left for Write to serve.
 */
function withDependencies(
  flags: FolderFlags,
  changed: keyof FolderFlags,
  on: boolean,
): FolderFlags {
  const next = { ...flags, [changed]: on };
  if (changed === "write" && on) {
    next.read = true;
  }
  if (changed === "read" && !on && !next.execute) {
    next.write = false;
  }
  if (changed === "execute" && !on && !next.read) {
    next.write = false;
  }
  return next;
}

/**
 * One granted folder: its name and display text, a tick box per operation, and Remove. A tick
 * sends the whole new set of operations. Rust asks natively when the set widens, and applies a
 * narrower set at once. A set with nothing ticked is not sent: the row is drawn again as it was.
 */
function folderRow(folder: GrantedFolderView, ctx: SectionContext): HTMLElement {
  const { submit, actions, rerender } = ctx;
  const flags = FOLDER_FLAGS.map(([key, label]) =>
    checkbox(
      `folder-${folder.id}-${key}`,
      label,
      `${label} ${folder.name}`,
      folder[key],
      (checked) => {
        const wanted = withDependencies(flagsOf(folder), key, checked);
        if (anyFlag(wanted)) {
          submit(actions.setGrantedFolderAccess(folder.id, wanted));
        } else {
          rerender();
        }
      },
    ),
  );
  return el(
    "li",
    { class: "row granted-folder" },
    el(
      "div",
      { class: "row-body" },
      el("div", { class: "row-head" }, el("span", { class: "row-title", text: folder.name })),
      el("div", { class: "row-meta root", text: folder.folder_display }),
      el("div", { class: "folder-flags" }, ...flags.map((flag) => flag.label)),
    ),
    el(
      "div",
      { class: "row-actions" },
      // Where the sandbox has permissions to set, a change that failed halfway leaves the record
      // showing the new set, so ticking again would clear it. This sends the recorded set as it
      // is, and Rust finishes the change without a dialog, since nothing widens.
      ...(ctx.overview.container_grants_supported && folder.execute
        ? [
            button(
              APPLY_AGAIN_LABEL,
              () => submit(actions.setGrantedFolderAccess(folder.id, flagsOf(folder))),
              {
                attrs: {
                  "aria-label": `Apply ${folder.name} again`,
                  title: APPLY_AGAIN_HELP,
                },
              },
            ),
          ]
        : []),
      button(REMOVE_FOLDER_LABEL, () => submit(actions.removeGrantedFolder(folder.id)), {
        attrs: { "aria-label": `Remove folder ${folder.name}` },
      }),
    ),
  );
}

/** The operations ticked for the next folder; Read is ticked until the operator changes it. */
function draftOf(workspace: WorkspaceSettingsView, ctx: SectionContext): FolderFlags {
  const known = ctx.view.folderDrafts.get(workspace.workspace_id);
  if (known !== undefined) {
    return known;
  }
  const fresh: FolderFlags = { read: true, write: false, execute: false };
  ctx.view.folderDrafts.set(workspace.workspace_id, fresh);
  return fresh;
}

/**
 * The add control: a tick box per operation and Choose folder…. The button is disabled while
 * nothing is ticked. It sends the three flags only; Rust opens the folder dialog and a native
 * confirmation, and the window never sees a path.
 */
function addControl(workspace: WorkspaceSettingsView, ctx: SectionContext): HTMLElement {
  const { submit, actions } = ctx;
  const draft = draftOf(workspace, ctx);
  const full = workspace.granted_folders.length >= MAX_GRANTED_FOLDERS;
  const choose = button(ADD_FOLDER_LABEL, () => {
    submit(actions.addGrantedFolder(workspace.workspace_id, { ...draft }));
  });
  const note = el("span", { class: "muted", text: NEED_ONE_FLAG });
  const sync = (): void => {
    choose.disabled = full || !anyFlag(draft);
    note.hidden = anyFlag(draft);
  };
  const inputs = new Map<keyof FolderFlags, HTMLInputElement>();
  const flags = FOLDER_FLAGS.map(([key, label]) => {
    const made = checkbox(
      `folder-add-${workspace.workspace_id}-${key}`,
      label,
      `${label}, ${FOLDER_FLAGS_LABEL}`,
      draft[key],
      (checked) => {
        Object.assign(draft, withDependencies(draft, key, checked));
        for (const [other, input] of inputs) {
          input.checked = draft[other];
        }
        sync();
      },
    );
    inputs.set(key, made.input);
    return made;
  });
  sync();
  return el(
    "div",
    { class: "row-actions folder-add", attrs: { role: "group", "aria-label": FOLDER_FLAGS_LABEL } },
    ...flags.map((flag) => flag.label),
    choose,
    note,
  );
}

/**
 * The folders granted to a workspace from outside it (ADR-0118): the list with its tick boxes and
 * Remove buttons, and the add control. Rust opens the folder dialog, names the folder and the
 * operations in a native confirmation, and applies the change with the revision this window
 * read. Nothing here holds or sends a path or a name.
 */
export function grantedFoldersBlock(
  workspace: WorkspaceSettingsView,
  ctx: SectionContext,
): HTMLElement {
  const folders = workspace.granted_folders;
  return el(
    "div",
    { class: "granted-folders" },
    el(
      "div",
      { class: "setting-summary" },
      settingInfo(
        "Granted folders",
        ctx.overview.container_grants_supported
          ? `${GRANTED_FOLDERS_HELP} ${GRANTED_FOLDERS_SANDBOX_HELP}`
          : GRANTED_FOLDERS_HELP,
        // The heading of its card on the workspace page (ADR-0136).
        el("h3", { text: "Granted folders" }),
      ),
      el("span", { class: "muted granted-folder-count", text: folderCount(folders.length) }),
    ),
    folders.length === 0
      ? el("p", { class: "empty", text: GRANTED_FOLDERS_EMPTY })
      : el(
          "ul",
          { class: "row-list granted-folder-list" },
          ...folders.map((folder) => folderRow(folder, ctx)),
        ),
    addControl(workspace, ctx),
    folders.length >= MAX_GRANTED_FOLDERS ? el("p", { class: "notice", text: FOLDERS_FULL }) : null,
  );
}
