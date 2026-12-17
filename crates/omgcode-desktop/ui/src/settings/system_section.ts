import { button, el, neutralise } from "../dom";
import type { SkillSettingView } from "../ipc/types";
import { card, pageHead, tile } from "../ui/cards";
import type { SectionContext, SkillState } from "./context";
import { grantsGroup, packageGroup, toolchainGroup } from "./execution_forms";
import { emptyLine, row } from "./parts";

/**
 * What the System pages share (ADR-0136): Rust opens every dialog, and credentials, package
 * fetches, and runs stay with the trusted CLI. The Toolchains page shows it under its title.
 */
export const SYSTEM_HELP =
  "Rust opens every folder dialog and asks you to confirm in a system dialog before a change that widens access, adds a record, or removes one. Credentials, package fetches, and runs stay with the trusted CLI.";
export const TOOLCHAINS_PAGE_HELP = `A toolchain profile lists the folders a run may read and execute. It grants nothing until you assign it to a workspace. ${SYSTEM_HELP}`;
export const GRANTS_PAGE_HELP =
  "On Windows, each workspace's commands run in its own AppContainer, which starts with no access to your files. Registering a workspace and assigning a toolchain add the grants they need; grant other folders here.";

/** The button that asks Rust to open its system folder dialog for a skill (ADR-0082). */
export const IMPORT_SKILL_LABEL = "Import skill…";
export const SKILLS_HELP =
  "A skill is a folder with a SKILL.md file. Importing copies it, disabled. Enabling a skill lets you select it for a chat turn, which sends its text to the model as an untrusted message; it grants no permission and runs nothing. Update copies a newer version of the same folder over it and keeps its settings. A system dialog asks before a skill is enabled or removed, and before an enabled skill is updated. Review skills have their own page under Reviews.";

/** A skill's application setting: there is no inherit, since nothing is above it. */
export const APPLICATION_OPTIONS: ReadonlyArray<[SkillState, string]> = [
  ["enabled", "Enabled"],
  ["disabled", "Disabled"],
];
const WORKSPACE_OPTIONS: ReadonlyArray<[SkillState, string]> = [
  ["inherit", "Inherit the application setting"],
  ["enabled", "Enabled"],
  ["disabled", "Disabled"],
];

/**
 * A choice among states. `value` is the recorded state; choosing another asks Rust to change it,
 * and Rust confirms in a system dialog before any change that enables the skill. The control
 * shows the recorded state again after every change, so a declined dialog leaves it unchanged.
 */
export function stateSelect(
  label: string,
  options: ReadonlyArray<[SkillState, string]>,
  value: SkillState | null,
  onChoose: (state: SkillState) => void,
): HTMLSelectElement {
  const select = el("select", { attrs: { "aria-label": label } });
  if (value === null) {
    select.append(el("option", { text: "Not set (disabled)", attrs: { value: "" } }));
  }
  for (const [state, text] of options) {
    select.append(el("option", { text, attrs: { value: state } }));
  }
  select.value = value ?? "";
  select.addEventListener("change", () => {
    const chosen = options.find(([state]) => state === select.value);
    if (chosen !== undefined) {
      onChoose(chosen[0]);
    }
  });
  return select;
}

function skillRow(skill: SkillSettingView, ctx: SectionContext): HTMLElement {
  const { submit, actions, overview } = ctx;
  const application: SkillState | null =
    skill.application === null ? null : skill.application ? "enabled" : "disabled";
  const settings = el("dl", { class: "facts" });
  settings.append(
    el("dt", { text: "Application" }),
    el(
      "dd",
      {},
      stateSelect(
        `Application setting of ${skill.name}`,
        APPLICATION_OPTIONS,
        application,
        (state) => submit(actions.setSkillState(skill.name, null, state)),
      ),
    ),
  );
  for (const workspace of overview.workspaces) {
    const override = skill.workspace_overrides.find(
      (entry) => entry.workspace_id === workspace.workspace_id,
    );
    const value: SkillState =
      override === undefined ? "inherit" : override.enabled ? "enabled" : "disabled";
    settings.append(
      el("dt", { text: workspace.folder_display }),
      el(
        "dd",
        {},
        stateSelect(
          `Setting of ${skill.name} in ${workspace.folder_display}`,
          WORKSPACE_OPTIONS,
          value,
          (state) => submit(actions.setSkillState(skill.name, workspace.workspace_id, state)),
        ),
      ),
    );
  }
  // Rust picks the folder and, for an enabled skill, names it in a system Yes/No first.
  const update = button("Update…", () => submit(actions.updateSkill(skill.name)));
  update.setAttribute("aria-label", neutralise(`Update ${skill.name}`));
  // Rust names the skill and says its stored copy is deleted in a system Yes/No first.
  const remove = button("Remove", () => submit(actions.removeSkill(skill.name)));
  remove.setAttribute("aria-label", neutralise(`Remove ${skill.name}`));
  const item = row(skill.name, settings);
  item.prepend(tile("skills"));
  item.append(update, remove);
  return item;
}

/**
 * The Toolchains page (ADR-0136): generated and recorded toolchain profiles, then the
 * package-network profiles, each with its own controls (ADR-0088, ADR-0103).
 */
export function renderToolchains(ctx: SectionContext): HTMLElement[] {
  return [
    pageHead("System", "Toolchains", TOOLCHAINS_PAGE_HELP),
    toolchainGroup(ctx),
    packageGroup(ctx),
  ];
}

/**
 * The Skills page (ADR-0082): the import button beside the title and, for each general skill, its
 * settings and a remove button. Review skills are listed on their own page (ADR-0142).
 */
export function renderSkills(ctx: SectionContext): HTMLElement[] {
  const { overview, submit, actions } = ctx;
  const general = overview.skills.filter((skill) => skill.purpose === "general");
  const importButton = button(IMPORT_SKILL_LABEL, () => submit(actions.importSkill()), {
    class: "primary",
  });
  return [
    pageHead("System", "Skills", SKILLS_HELP, importButton),
    card(
      "Imported skills",
      general.length === 0
        ? emptyLine("No skill is imported.")
        : el("ul", { class: "row-list" }, ...general.map((skill) => skillRow(skill, ctx))),
    ),
  ];
}

/** The Sandbox grants page: the container grants and their form (Windows only). */
export function renderGrants(ctx: SectionContext): HTMLElement[] {
  return [pageHead("System", "Sandbox grants", GRANTS_PAGE_HELP), grantsGroup(ctx)];
}
