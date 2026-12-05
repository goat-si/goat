import { desktopText } from "../i18n/desktopText.ts";
// Lifted from GOAT v1 apps/desktop/src/window/browserContextMenu.ts:1-15 @ 916b5ccc1b2 (verbatim).
export function browserContextMenuPrefix(
  contents: Electron.WebContents,
  isBrowser: boolean,
): Electron.MenuItemConstructorOptions[] {
  if (!isBrowser) return [];
  return [
    {
      label: desktopText("reload"),
      click: () => {
        if (!contents.isDestroyed()) contents.reload();
      },
    },
    { type: "separator" },
  ];
}
