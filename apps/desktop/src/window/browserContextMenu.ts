import * as Option from "effect/Option";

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

export function parseMailtoAddress(rawUrl: string): Option.Option<string> {
  let url: URL;
  try {
    url = new URL(rawUrl);
  } catch {
    return Option.none();
  }
  if (url.protocol !== "mailto:" || url.pathname === "") return Option.none();
  try {
    return Option.some(decodeURIComponent(url.pathname));
  } catch {
    return Option.some(url.pathname);
  }
}
