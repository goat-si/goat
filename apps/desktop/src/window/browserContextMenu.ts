import { desktopText, type DesktopTranslator } from "../i18n/desktopText.ts";
// Lifted from GOAT v1 apps/desktop/src/window/browserContextMenu.ts:1-15 @ 916b5ccc1b2, adapted with
// platform-idiomatic Reload shortcut hint (display-only: registerAccelerator: false).
export function browserContextMenuPrefix(
  contents: Electron.WebContents,
  isBrowser: boolean,
  t: DesktopTranslator = desktopText,
): Electron.MenuItemConstructorOptions[] {
  if (!isBrowser) return [];
  return [
    {
      label: t("reload"),
      accelerator: "CmdOrCtrl+R",
      registerAccelerator: false,
      click: () => {
        if (!contents.isDestroyed()) contents.reload();
      },
    },
    { type: "separator" },
  ];
}
