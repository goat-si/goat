export function browserContextMenuPrefix(
  contents: Electron.WebContents,
  isBrowser: boolean,
  reloadLabel: string,
): Electron.MenuItemConstructorOptions[] {
  if (!isBrowser) return [];
  return [
    {
      label: reloadLabel,
      click: () => {
        if (!contents.isDestroyed()) contents.reload();
      },
    },
    { type: "separator" },
  ];
}
