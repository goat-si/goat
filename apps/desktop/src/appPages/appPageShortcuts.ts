// The shortcuts of GOAT that a person presses in the page of an app. What is a browser tab's alone stays with the app.
import { IPC_CHANNELS } from "../ipcChannels.ts";
import type { PreviewForwardedShortcut } from "../preview/previewContracts.ts";
import { isPreviewHardReloadShortcut } from "../preview/previewHardReload.ts";
import { forwardPreviewCommand } from "../preview/workspaceFocus.ts";
import type { MainWindowZoomDirection } from "../window/DesktopApplicationMenu.ts";
import { isAppContents } from "./appPageContents.ts";

/** An app has the zoom of GOAT's window. Linux does not show the menu a key that was pressed in a view of its own. */
const ZOOM: ReadonlyMap<string, MainWindowZoomDirection> = new Map([["preview.zoomIn", "in"], ["preview.zoomOut", "out"], ["preview.resetZoom", "reset"]]);

/** An app has no address bar and no search of GOAT. */
export const shortcutsOf = (contents: Electron.WebContents, all: ReadonlyArray<PreviewForwardedShortcut>): ReadonlyArray<PreviewForwardedShortcut> =>
  isAppContents(contents) ? all.filter(({ command }) => ZOOM.has(command) || !command.startsWith("preview.")) : all;

export function forwardCommand(host: Electron.WebContents, contents: Electron.WebContents, command: string): void {
  const zoom = isAppContents(contents) ? ZOOM.get(command) : undefined;
  if (zoom === undefined) forwardPreviewCommand(host, command);
  else host.send(IPC_CHANNELS.ZOOM_REQUEST, zoom);
}

/** A reload would cost the person what is open, and the menu of macOS has one. The page does not get the key at all: it could
    answer late, and the menu looks at the key after that. What the person set for the key themselves still happens. */
export function stopReload(event: Electron.Event, input: Electron.Input, contents: Electron.WebContents, platform: NodeJS.Platform): void {
  if (isAppContents(contents) && isPreviewHardReloadShortcut({ ...input, shift: true }, platform)) event.preventDefault();
}
