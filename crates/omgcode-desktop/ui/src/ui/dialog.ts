/**
 * Opens a modal dialog. A webview without `showModal` (and jsdom) gets the `open` attribute, which
 * shows the dialog but is not modal.
 */
export function openDialog(dialog: HTMLDialogElement): void {
  if (typeof dialog.showModal === "function") {
    dialog.showModal();
  } else {
    dialog.setAttribute("open", "");
  }
}

/** Closes a dialog opened by `openDialog`. */
export function closeDialog(dialog: HTMLDialogElement): void {
  if (typeof dialog.close === "function") {
    dialog.close();
  } else {
    dialog.removeAttribute("open");
  }
}
