import { desktopText } from "../i18n/desktopText.ts";
// Right-click menu of browser guests: GOAT v1 apps/desktop/src/window/DesktopWindow.ts:66-79 (parseMailtoAddress)
// and :492-588 (installContextMenu with isBrowserContents = true, did-attach-webview) @ 916b5ccc1b2, adapted to
// plain Electron (no Effect services): ElectronShell.copyText -> clipboard.writeText, ElectronMenu.popupTemplate ->
// Menu.buildFromTemplate(...).popup. "Copy Link" is offered for http(s) links only: GOAT 2 opens no editor links
// (main.ts openExternalIfSafe). v1's skip of its session-stack popout window is gone with that window.
import { clipboard, Menu } from "electron";
import { browserContextMenuPrefix } from "./browserContextMenu.ts";
import { copyContextMenuImage } from "./ContextMenuImage.ts";

const SAFE_LINK_PROTOCOLS = new Set(["http:", "https:"]);

function parseSafeLinkUrl(rawUrl: string): string | undefined {
  try {
    const url = new URL(rawUrl);
    return SAFE_LINK_PROTOCOLS.has(url.protocol) ? url.href : undefined;
  } catch {
    return undefined;
  }
}

function parseMailtoAddress(rawUrl: string): string | undefined {
  let url: URL;
  try {
    url = new URL(rawUrl);
  } catch {
    return undefined;
  }
  if (url.protocol !== "mailto:" || url.pathname === "") return undefined;
  try {
    return decodeURIComponent(url.pathname);
  } catch {
    return url.pathname;
  }
}

const contextMenuContents = new WeakSet<Electron.WebContents>();

export function installGuestContextMenu(
  ownerWindow: Electron.BrowserWindow,
  contents: Electron.WebContents,
  log: (line: string) => void,
): void {
  if (contextMenuContents.has(contents)) return;
  contextMenuContents.add(contents);
  contents.on("context-menu", (event, params) => {
    event.preventDefault();
    if (contents.isDestroyed() || ownerWindow.isDestroyed()) return;
    // Right-clicking a guest may leave native editing roles targeting the host renderer.
    contents.focus();

    const menuTemplate = browserContextMenuPrefix(contents, true);

    if (params.misspelledWord) {
      for (const suggestion of params.dictionarySuggestions.slice(0, 5)) {
        menuTemplate.push({
          label: suggestion,
          click: () => {
            if (!contents.isDestroyed()) contents.replaceMisspelling(suggestion);
          },
        });
      }
      if (params.dictionarySuggestions.length === 0) {
        menuTemplate.push({ label: desktopText("noSuggestions"), enabled: false });
      }
      menuTemplate.push({ type: "separator" });
    }

    if (parseSafeLinkUrl(params.linkURL) !== undefined) {
      menuTemplate.push(
        {
          label: desktopText("copyLink"),
          click: () => {
            clipboard.writeText(params.linkURL);
          },
        },
        { type: "separator" },
      );
    }

    const mailtoAddress = parseMailtoAddress(params.linkURL);
    if (mailtoAddress !== undefined) {
      menuTemplate.push(
        {
          label: desktopText("copyEmail"),
          click: () => {
            clipboard.writeText(mailtoAddress);
          },
        },
        { type: "separator" },
      );
    }

    if (params.mediaType === "image") {
      menuTemplate.push({
        label: desktopText("copyImage"),
        click: () => {
          void copyContextMenuImage(contents, params).catch(() => log("failed to copy context-menu image"));
        },
      });
      menuTemplate.push({ type: "separator" });
    }

    menuTemplate.push(
      { role: "cut", enabled: params.editFlags.canCut },
      { role: "copy", enabled: params.editFlags.canCopy },
      { role: "paste", enabled: params.editFlags.canPaste },
      { role: "selectAll", enabled: params.editFlags.canSelectAll },
    );

    try {
      Menu.buildFromTemplate(menuTemplate).popup({
        window: ownerWindow,
        ...(params.frame ? { frame: params.frame } : {}),
      });
    } catch (error) {
      log(`guest context menu failed: ${String(error)}`);
    }
  });
  contents.on("did-create-window", (popup) => {
    installGuestContextMenu(popup, popup.webContents, log);
  });
}
