import { dialog, type BrowserWindow } from "electron";
import { desktopText } from "../i18n/desktopText.ts";

/** Cancel is the default, to protect unsaved work. */
const question = () => ({
  type: "question" as const,
  buttons: [desktopText("beforeUnloadLeave"), desktopText("cancel")],
  defaultId: 1,
  cancelId: 1,
  noLink: true,
  message: desktopText("beforeUnloadTitle"),
  detail: desktopText("beforeUnloadDetail"),
});

/** In a quit GOAT's windows are out of sight already, and a question on one of them would be too. */
const parentOf = (win: BrowserWindow | null | undefined) => (win && !win.isDestroyed() && win.isVisible() ? win : undefined);

/** Electron needs the answer before will-prevent-unload returns. */
export function leavesPage(win: BrowserWindow | undefined): boolean {
  const parent = parentOf(win);
  return (parent ? dialog.showMessageBoxSync(parent, question()) : dialog.showMessageBoxSync(question())) === 0;
}

/** The same before GOAT closes the page, while everything else goes on. */
export async function asksToLeave(win: BrowserWindow | null): Promise<boolean> {
  const parent = parentOf(win);
  parent?.focus();
  return (await (parent ? dialog.showMessageBox(parent, question()) : dialog.showMessageBox(question()))).response === 0;
}
