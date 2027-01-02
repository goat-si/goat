import { BrowserWindow, dialog } from "electron";
import { desktopText } from "../i18n/desktopText.ts";
import { hasLeft, leavePopups, type Popup } from "./leavePopups.ts";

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

/** A popup that closes ends its question, and macOS can answer that with Cancel before the page is gone. */
const CLOSES_MS = 200;

/** On the popup that it is about, which can be hidden or minimized, while everything else goes on. */
async function asksToLeave({ webContents: popup, reveal }: Popup): Promise<boolean> {
  const closed = new AbortController();
  const gone = new Promise<boolean>((resolve) => { popup.once("destroyed", () => { closed.abort(); resolve(true); }); });
  const win = BrowserWindow.fromWebContents(popup), options = { ...question(), signal: closed.signal };
  reveal();
  if (win?.isMinimized()) win.restore();
  win?.setFocusable(true);
  win?.show();
  const answer = (win ? dialog.showMessageBox(win, options) : dialog.showMessageBox(options)).then(({ response }) => response === 0);
  return await Promise.race([answer, gone]) || Promise.race([gone, new Promise<boolean>((stays) => { setTimeout(stays, CLOSES_MS, false); })]);
}

/** Before GOAT goes. An automatic update must not ask. */
export const leavesPopups = (going: Parameters<typeof leavePopups>[0], popups: () => readonly Popup[], mayAsk: boolean) => leavePopups(going, popups, mayAsk ? asksToLeave : undefined);
