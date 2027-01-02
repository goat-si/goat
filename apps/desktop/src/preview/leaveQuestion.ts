import { dialog, type BrowserWindow } from "electron";
import { desktopText } from "../i18n/desktopText.ts";

/** Electron needs the answer before will-prevent-unload returns. Cancel is the default, to protect unsaved work. */
export function leavesPage(win: BrowserWindow | undefined): boolean {
  const question = {
    type: "question" as const,
    buttons: [desktopText("beforeUnloadLeave"), desktopText("cancel")],
    defaultId: 1,
    cancelId: 1,
    noLink: true,
    message: desktopText("beforeUnloadTitle"),
    detail: desktopText("beforeUnloadDetail"),
  };
  // In a quit GOAT's windows are out of sight already, and a question on one of them would be too.
  const parent = win && !win.isDestroyed() && win.isVisible() ? win : undefined;
  return (parent ? dialog.showMessageBoxSync(parent, question) : dialog.showMessageBoxSync(question)) === 0;
}
