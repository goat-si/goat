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
