import { button, el, replaceChildren } from "../dom";
import { settingInfo } from "./parts";

/**
 * The banner for a data folder that grants another account access (ADR-0073, ADR-0128). It is red
 * and stays at the top of the window, because nothing that stores a credential can work until the
 * folder is corrected. Its button only asks Rust to look: Rust lists the accounts itself and asks
 * in a native dialog before it changes anything.
 */
export const STORAGE_BANNER_TITLE = "OMGCode's data folder is not private";
export const STORAGE_BANNER_LEAD =
  "OMGCode cannot keep API keys or sign-in tokens until its data folder allows only your account, SYSTEM, and Administrators.";
export const REPAIR_FOLDER_LABEL = "Correct permissions…";
export const REPAIR_FOLDER_HELP =
  "OMGCode can remove the other accounts from its data folder. It names each one in a system dialog first.";
/** The label of the info button that opens the manual steps. */
export const MANUAL_REPAIR_LABEL = "Correcting the permissions by hand";

/**
 * The data folder's usual place, and the folder that holds it; a launch argument can move it,
 * which the steps say. The steps open the parent so that the `data` folder itself can be
 * right-clicked.
 */
const DATA_FOLDER_PARENT = "%LOCALAPPDATA%\\OMG-Software\\OMGCode";
const POWERSHELL_FOLDER = '"$env:LOCALAPPDATA\\OMG-Software\\OMGCode\\data"';

/** The steps in File Explorer, one per list item. */
export const MANUAL_EXPLORER_STEPS: readonly string[] = [
  `Close OMGCode. Open the folder that contains OMGCode's data folder. By default that is ${DATA_FOLDER_PARENT}: press Win+R, enter it, and press Enter. If you started OMGCode with a data folder of your own, open the folder that contains yours.`,
  "Right-click OMGCode's data folder, which is named data by default, or the folder of your own if you chose one, whatever its name. Choose Properties, then Security, then Advanced. If the owner shown is not you, SYSTEM, or Administrators, choose Change beside Owner and select your own account.",
  "Choose Disable inheritance, then Convert inherited permissions into explicit permissions on this object.",
  "Select every entry except your own account, SYSTEM, and Administrators, and choose Remove. Choose OK in each dialog.",
  "Open OMGCode and try the change again.",
];

/** The same fix in PowerShell: list the entries, copy the inherited ones, then remove one account. */
export const MANUAL_POWERSHELL_COMMANDS = [
  `icacls ${POWERSHELL_FOLDER}`,
  `icacls ${POWERSHELL_FOLDER} /inheritance:d`,
  `icacls ${POWERSHELL_FOLDER} /remove "ACCOUNT"`,
].join("\n");

export const MANUAL_INTRO =
  "OMGCode keeps API keys and sign-in tokens in a protected store under its data folder. It refuses to use the store while another account can open that folder. The folder must be owned by you, SYSTEM, or Administrators, and must allow only those three accounts. This applies to Windows; the repair button is offered only there.";
export const MANUAL_POWERSHELL_NOTE =
  "Or in PowerShell: the first command lists the entries, the second copies the inherited entries so they can be edited, and the third removes one account. The commands name the default data folder. If you chose a folder of your own, replace the quoted path in all three with its full path. Run the third once for each account the first command shows besides your own, SYSTEM, and Administrators, replacing ACCOUNT with its name. Never remove those three.";

function manualSteps(): HTMLElement {
  const explorer = el("ol", { class: "manual-steps" });
  for (const step of MANUAL_EXPLORER_STEPS) {
    explorer.append(el("li", { text: step }));
  }
  return el(
    "div",
    { class: "manual-repair" },
    el("p", { text: MANUAL_INTRO }),
    el("p", { class: "manual-heading", text: "In File Explorer:" }),
    explorer,
    el("p", { text: MANUAL_POWERSHELL_NOTE }),
    el("pre", { class: "manual-commands", text: MANUAL_POWERSHELL_COMMANDS }),
  );
}

export interface StorageBanner {
  readonly element: HTMLElement;
  /** Shows `problem`, after `outcome` when a repair left the folder as it was. */
  show(problem: string, outcome?: string): void;
  hide(): void;
  /** Disables the repair button while another change runs. */
  setDisabled(disabled: boolean): void;
}

/** Builds the banner, hidden. `onRepair` runs when the operator chooses the repair button. */
export function createStorageBanner(onRepair: () => void): StorageBanner {
  const detail = el("p", { class: "storage-banner-detail" });
  const repair = button(REPAIR_FOLDER_LABEL, onRepair, { class: "repair-folder" });
  const element = el(
    "div",
    { class: "storage-banner", attrs: { role: "alert" } },
    el(
      "div",
      { class: "storage-banner-head" },
      el("span", { class: "storage-banner-mark", text: "!", attrs: { "aria-hidden": "true" } }),
      el("strong", { text: STORAGE_BANNER_TITLE }),
    ),
    detail,
    el("p", { text: STORAGE_BANNER_LEAD }),
    el(
      "div",
      { class: "storage-banner-actions" },
      repair,
      el("span", { class: "storage-banner-help", text: REPAIR_FOLDER_HELP }),
    ),
    settingInfo(MANUAL_REPAIR_LABEL, manualSteps()),
  );
  element.hidden = true;
  return {
    element,
    show(problem, outcome) {
      replaceChildren(detail, outcome === undefined ? problem : `${outcome} ${problem}`);
      element.hidden = false;
    },
    hide() {
      element.hidden = true;
    },
    setDisabled(disabled) {
      repair.disabled = disabled;
    },
  };
}
