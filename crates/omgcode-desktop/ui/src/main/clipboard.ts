// The clipboard helpers live in `ui/clipboard`, which the settings window also uses (ADR-0127); the
// settings window may not import main-window code. The main window keeps its old import path.
export {
  COPY_FAILED,
  COPY_FEEDBACK_MS,
  copyPng,
  copyText,
  feedbackButton,
  iconFeedbackButton,
} from "../ui/clipboard";
