// Lifted from GOAT v1 apps/desktop/src/preview/workspaceFocus.ts:1-11 @ 916b5ccc1b2 (verbatim; MENU_ACTION_CHANNEL now from ./channels.ts).
import { MENU_ACTION_CHANNEL } from "./channels.ts";

export function forwardPreviewCommand(host: Electron.WebContents, command: string) {
  if (
    command === "workspace.focusNext" ||
    command === "workspace.focusPrevious" ||
    command === "preview.focusUrl" ||
    command === "preview.find"
  )
    host.focus();
  host.send(MENU_ACTION_CHANNEL, command);
}
