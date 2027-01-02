// What a page is to the tab code of the browser.
import { isAppContents } from "../appPages/appPageContents.ts";

/** A <webview> of this window, or the page of an app, which main itself has put over a window. */
export function isGuestOf(contents: Electron.WebContents, window: Electron.BrowserWindow | undefined): boolean {
  if (isAppContents(contents)) return true;
  if (contents.getType() !== "webview") return false;
  return window === undefined || window.isDestroyed() || contents.hostWebContents === window.webContents;
}

/** A press or a turn of the wheel in a popup, which reports none of its input itself. */
export function popupMouseInput(mouse: Electron.MouseInputEvent, sentAt: number) {
  if (mouse.type === "mouseWheel") return { kind: "wheel", x: mouse.x, y: mouse.y, sentAt };
  if (mouse.type !== "mouseDown") return null;
  return { kind: "pointer", x: mouse.x, y: mouse.y, button: mouse.button === "right" ? 2 : mouse.button === "middle" ? 1 : 0, sentAt };
}
