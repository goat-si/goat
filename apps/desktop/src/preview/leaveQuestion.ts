import { BrowserWindow, dialog, type WebContents } from "electron";
import { desktopText } from "../i18n/desktopText.ts";
import { hasLeft, leavePopups } from "./leavePopups.ts";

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
export function leavesPage(webContentsId: number, win: BrowserWindow | undefined): boolean {
  if (hasLeft(webContentsId)) return true;
  const parent = parentOf(win);
  return (parent ? dialog.showMessageBoxSync(parent, question()) : dialog.showMessageBoxSync(question())) === 0;
}

/** In front of the popup that it is about, while everything else goes on. */
async function asksToLeave(popup: WebContents): Promise<boolean> {
  const parent = parentOf(BrowserWindow.fromWebContents(popup));
  parent?.focus();
  return (await (parent ? dialog.showMessageBox(parent, question()) : dialog.showMessageBox(question()))).response === 0;
}

/** Before GOAT goes. An automatic update must not ask. */
export const leavesPopups = (popups: Parameters<typeof leavePopups>[0], mayAsk: boolean) => leavePopups(popups, mayAsk ? asksToLeave : undefined);
