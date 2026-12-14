import type { BrowserWindow } from "electron";

/** Chromium can add switches on either side of the URI. Unwrap one pair of Windows quotes only. */
export function openLaunchArguments(argv: readonly string[], open: (arg: string) => boolean, all = false): boolean {
  let handled = false;
  for (const arg of argv) {
    const raw = arg.length >= 2 && arg.startsWith('"') && arg.endsWith('"') ? arg.slice(1, -1) : arg;
    if (open(raw)) {
      handled = true;
      if (!all) break;
    }
  }
  return handled;
}

export function revealReturnedWindow(
  win: Pick<BrowserWindow, "isDestroyed" | "isMinimized" | "restore" | "show" | "moveTop" | "focus">,
  platform: NodeJS.Platform,
  focusApp: (options: { steal: boolean }) => void,
): void {
  if (win.isDestroyed()) return;
  if (win.isMinimized()) win.restore();
  if (platform === "darwin") focusApp({ steal: true });
  win.show();
  if (platform === "win32") win.moveTop();
  win.focus();
}
