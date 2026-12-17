import { button, el, neutralise } from "../dom";
import type { SkillSettingView } from "../ipc/types";
import { card, pageHead, tile } from "../ui/cards";
import type { SectionContext, SkillState } from "./context";
import { emptyLine, row } from "./parts";
import { APPLICATION_OPTIONS, stateSelect } from "./system_section";

/** The button that asks Rust to open its system folder dialog for a review skill (ADR-0142). */
export const IMPORT_REVIEW_SKILL_LABEL = "Import review skill…";
export const REVIEW_SKILLS_HELP =
  "A review skill is a folder with a SKILL.md file that tells the model how to review a pull request. Importing copies it, disabled. It is never offered for a chat turn. Once it is enabled, it can be chosen when a review is created, and its text is then sent to the model in every turn of that review as an untrusted message; it grants no permission and runs nothing. It has only an application setting. Update copies a newer version of the same folder over it and keeps its setting. A system dialog asks before a review skill is enabled or removed, and before an enabled one is updated. A review is started from New Review in the main window.";

/**
 * One review skill: its application setting and a remove button. It has no workspace override,
 * so no workspace is listed (ADR-0142).
 */
function reviewSkillRow(skill: SkillSettingView, ctx: SectionContext): HTMLElement {
  const { submit, actions } = ctx;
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
  // Rust names the skill and says a review that bound it can no longer run, in a system Yes/No.
  const remove = button("Remove", () => submit(actions.removeSkill(skill.name)));
  remove.setAttribute("aria-label", neutralise(`Remove ${skill.name}`));
  // Rust picks the folder and, for an enabled review skill, names it in a system Yes/No first.
  const update = button("Update…", () => submit(actions.updateSkill(skill.name)));
  update.setAttribute("aria-label", neutralise(`Update ${skill.name}`));
  const item = row(skill.name, settings);
  item.prepend(tile("eye"));
  item.append(update, remove);
  return item;
}

/**
 * The Review skills page (ADR-0142): the import button beside the title and, for each review
 * skill, its application setting and a remove button. General skills stay on the Skills page.
 */
export function renderReviewSkills(ctx: SectionContext): HTMLElement[] {
  const { overview, submit, actions } = ctx;
  const review = overview.skills.filter((skill) => skill.purpose === "review");
  const importButton = button(
    IMPORT_REVIEW_SKILL_LABEL,
    () => submit(actions.importReviewSkill()),
    {
      class: "primary",
    },
  );
  return [
    pageHead("Reviews", "Review skills", REVIEW_SKILLS_HELP, importButton),
    card(
      "Imported review skills",
      review.length === 0
        ? emptyLine("No review skill is imported.")
        : el("ul", { class: "row-list" }, ...review.map((skill) => reviewSkillRow(skill, ctx))),
    ),
  ];
}
