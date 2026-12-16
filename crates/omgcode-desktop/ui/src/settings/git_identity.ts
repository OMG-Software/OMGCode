import { button, el, replaceChildren } from "../dom";
import type { SectionContext } from "./context";

/** What the Git identity block says about where its values apply (ADR-0134). */
export const GIT_IDENTITY_HELP =
  "The name and email the model Git tool commits with, as author and committer. Git's own configuration is never read for them. Saving grants nothing: a workspace's Git setting still decides whether the model may commit.";

const NAME_MAX = 128;
const EMAIL_MIN = 3;
const EMAIL_MAX = 254;

/** Characters outside the C0 and C1 control ranges that Rust's `char::is_control` refuses. */
// biome-ignore lint/suspicious/noControlCharactersInRegex: matching control characters is the point.
const CONTROL = /[\u0000-\u001f\u007f-\u009f]/u;

/**
 * Why a name and email cannot be saved, or `null`. It mirrors core's rule so a mistake shows at
 * once; core checks again and its refusal is shown too. Nothing is trimmed.
 */
export function identityProblem(name: string, email: string): string | null {
  const length = (text: string): number => [...text].length;
  if (length(name) < 1 || length(name) > NAME_MAX) {
    return `The name must have 1 to ${NAME_MAX} characters.`;
  }
  if (length(email) < EMAIL_MIN || length(email) > EMAIL_MAX) {
    return `The email must have ${EMAIL_MIN} to ${EMAIL_MAX} characters.`;
  }
  for (const text of [name, email]) {
    if (/[<>]/u.test(text) || CONTROL.test(text)) {
      return "The name and email must not contain <, >, or a control character.";
    }
    if (/^\s|\s$/u.test(text)) {
      return "The name and email must not start or end with a space.";
    }
  }
  return null;
}

function labelled(label: string, id: string, control: HTMLElement): HTMLElement {
  return el("div", { class: "field" }, el("label", { text: label, attrs: { for: id } }), control);
}

/**
 * The application's Git commit identity, on the Source control page and in the setup guide's source
 * control step. What the operator types stays in view state until a save or clear succeeds, so a
 * redraw keeps it.
 */
export function gitIdentityBlock({ overview, view, submit, actions }: SectionContext): HTMLElement {
  const saved = overview.git_identity;
  const draft = view.gitIdentityDraft ?? {
    name: saved?.name ?? "",
    email: saved?.email ?? "",
  };
  const remember = (): void => {
    view.gitIdentityDraft = { ...draft };
  };
  const problem = el("p", { class: "error", attrs: { role: "alert" } });
  problem.hidden = true;
  const name = el("input", {
    attrs: {
      id: "git-identity-name",
      type: "text",
      // `maxlength` counts UTF-16 code units, and a character can take two;
      // identityProblem enforces the character limit itself.
      maxlength: String(NAME_MAX * 2),
      spellcheck: "false",
    },
  });
  name.value = draft.name;
  name.addEventListener("input", () => {
    draft.name = name.value;
    remember();
  });
  const email = el("input", {
    attrs: {
      id: "git-identity-email",
      type: "text",
      maxlength: String(EMAIL_MAX * 2),
      spellcheck: "false",
      autocomplete: "off",
    },
  });
  email.value = draft.email;
  email.addEventListener("input", () => {
    draft.email = email.value;
    remember();
  });
  const save = button("Save Git identity", () => {
    const refused = identityProblem(draft.name, draft.email);
    if (refused !== null) {
      replaceChildren(problem, refused);
      problem.hidden = false;
      return;
    }
    const change = actions.setGitIdentity(draft.name, draft.email);
    submit(async (revision) => {
      const done = await change(revision);
      // Reached only when Rust saved it; a refusal keeps the draft.
      view.gitIdentityDraft = null;
      return done;
    });
  });
  save.classList.add("primary");
  const clear = button("Clear", () => {
    const change = actions.clearGitIdentity();
    submit(async (revision) => {
      const done = await change(revision);
      view.gitIdentityDraft = null;
      return done;
    });
  });
  clear.disabled = saved === null;
  return el(
    "section",
    { class: "block git-identity" },
    el("h3", { text: "Git commit identity" }),
    el("p", { class: "muted", text: GIT_IDENTITY_HELP }),
    el(
      "div",
      { class: "form" },
      labelled("Commit name", "git-identity-name", name),
      labelled("Commit email", "git-identity-email", email),
      problem,
      el("div", { class: "row-actions" }, save, clear),
    ),
  );
}
