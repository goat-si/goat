import { desktopText, type DesktopTranslator } from "../i18n/desktopText.ts";
// Right-click menu of browser guests: GOAT v1 apps/desktop/src/window/DesktopWindow.ts:66-79 (parseMailtoAddress)
// and :492-588 (installContextMenu with isBrowserContents = true, did-attach-webview) @ 916b5ccc1b2, adapted to
// plain Electron with cross-OS platform-idiomatic labels/accelerators, safe Open Link / Save Image / Inspect,
// separator normalization, and non-macOS popup menu-bar hiding.
import { clipboard, Menu } from "electron";
import { browserContextMenuPrefix } from "./browserContextMenu.ts";
import { copyContextMenuImage } from "./ContextMenuImage.ts";
import { applyNonMacMenuBarPolicy } from "./linuxChromePolicy.ts";
import {
  getWindowExternalOpener,
  isTrustedMainFrame,
  type WindowOpenFrameLike,
} from "./subframeNavigationPolicy.ts";

const SAFE_LINK_PROTOCOLS = new Set(["http:", "https:"]);
const SAFE_DATA_IMAGE_MIME = new Set([
  "image/png",
  "image/jpeg",
  "image/jpg",
  "image/gif",
  "image/webp",
  "image/avif",
  "image/bmp",
  "image/x-icon",
  "image/vnd.microsoft.icon",
]);
const CONTROL_CHARS = /[\u0000-\u001f\u007f]/u;
const MAX_SAFE_LINK_LENGTH = 8_192;
// Matches preview/Downloads.ts 25 MiB decoded cap (base64 expands by ~4/3).
const MAX_SAFE_DATA_IMAGE_URL_LENGTH = Math.ceil((25 * 1024 * 1024 * 4) / 3) + 256;

function parseSafeLinkUrl(rawUrl: string): string | undefined {
  if (rawUrl.length === 0 || rawUrl.length > MAX_SAFE_LINK_LENGTH || CONTROL_CHARS.test(rawUrl)) return undefined;
  try {
    const url = new URL(rawUrl);
    if (!SAFE_LINK_PROTOCOLS.has(url.protocol) || url.username !== "" || url.password !== "") return undefined;
    return url.href;
  } catch {
    return undefined;
  }
}

function parseSafeImageDownloadUrl(rawUrl: string): string | undefined {
  if (rawUrl.length === 0 || CONTROL_CHARS.test(rawUrl)) return undefined;
  const httpSafe = parseSafeLinkUrl(rawUrl);
  if (httpSafe !== undefined) return httpSafe;
  if (rawUrl.length > MAX_SAFE_DATA_IMAGE_URL_LENGTH) return undefined;
  const match = /^data:([a-z0-9.+-]+\/[a-z0-9.+-]+)(?:;[^,]*)?,/iu.exec(rawUrl);
  if (match === null) return undefined;
  const mime = match[1]?.toLowerCase() ?? "";
  return SAFE_DATA_IMAGE_MIME.has(mime) ? rawUrl : undefined;
}

function parseMailtoAddress(rawUrl: string): string | undefined {
  if (rawUrl.length === 0 || rawUrl.length > MAX_SAFE_LINK_LENGTH || CONTROL_CHARS.test(rawUrl)) return undefined;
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

function normalizeSeparators(
  items: readonly Electron.MenuItemConstructorOptions[],
): Electron.MenuItemConstructorOptions[] {
  const out: Electron.MenuItemConstructorOptions[] = [];
  for (const item of items) {
    if (item.type === "separator") {
      if (out.length === 0 || out.at(-1)?.type === "separator") continue;
    }
    out.push(item);
  }
  while (out.at(-1)?.type === "separator") out.pop();
  return out;
}

export interface GuestContextMenuActions {
  readonly prefix?: readonly Electron.MenuItemConstructorOptions[];
  readonly reload: () => void;
  readonly replaceMisspelling: (suggestion: string) => void;
  readonly openExternal?: ((url: string) => void) | undefined;
  readonly copyText: (text: string) => void;
  readonly copyImage: () => void;
  readonly saveImage?: ((url: string) => void) | undefined;
  readonly inspectElement: (x: number, y: number) => void;
}

export interface GuestContextMenuParamsLike {
  readonly x: number;
  readonly y: number;
  readonly linkURL: string;
  readonly srcURL: string;
  readonly mediaType: string;
  readonly hasImageContents?: boolean;
  readonly isEditable: boolean;
  readonly misspelledWord: string;
  readonly dictionarySuggestions: readonly string[];
  readonly editFlags: {
    readonly canUndo: boolean;
    readonly canRedo: boolean;
    readonly canCut: boolean;
    readonly canCopy: boolean;
    readonly canPaste: boolean;
    readonly canDelete: boolean;
    readonly canSelectAll: boolean;
  };
}

export function buildGuestContextMenuTemplate(
  params: GuestContextMenuParamsLike,
  actions: GuestContextMenuActions,
  platform: NodeJS.Platform,
  t: DesktopTranslator = desktopText,
): Electron.MenuItemConstructorOptions[] {
  const menuTemplate: Electron.MenuItemConstructorOptions[] = actions.prefix
    ? [...actions.prefix]
    : [
        {
          label: t("reload"),
          accelerator: "CmdOrCtrl+R",
          registerAccelerator: false,
          click: actions.reload,
        },
        { type: "separator" },
      ];

  if (params.misspelledWord) {
    for (const suggestion of params.dictionarySuggestions.slice(0, 5)) {
      menuTemplate.push({
        label: suggestion,
        click: () => actions.replaceMisspelling(suggestion),
      });
    }
    if (params.dictionarySuggestions.length === 0) {
      menuTemplate.push({ label: t("noSuggestions"), enabled: false });
    }
    menuTemplate.push({ type: "separator" });
  }

  const safeLinkUrl = parseSafeLinkUrl(params.linkURL);
  if (safeLinkUrl !== undefined) {
    if (actions.openExternal) {
      const openExternal = actions.openExternal;
      menuTemplate.push({
        label: t("trayOpen"),
        click: () => openExternal(safeLinkUrl),
      });
    }
    menuTemplate.push(
      {
        label: t("copyLink"),
        click: () => actions.copyText(safeLinkUrl),
      },
      { type: "separator" },
    );
  }

  const mailtoAddress = parseMailtoAddress(params.linkURL);
  if (mailtoAddress !== undefined) {
    menuTemplate.push(
      {
        label: t("copyEmail"),
        click: () => actions.copyText(mailtoAddress),
      },
      { type: "separator" },
    );
  }

  if (params.mediaType === "image") {
    const canCopyImage = params.hasImageContents !== false;
    const safeImageDownloadUrl = parseSafeImageDownloadUrl(params.srcURL);
    if (canCopyImage) {
      menuTemplate.push({
        label: t("copyImage"),
        click: actions.copyImage,
      });
    }
    if (safeImageDownloadUrl !== undefined && actions.saveImage) {
      const saveImage = actions.saveImage;
      menuTemplate.push({
        label: t("download"),
        click: () => saveImage(safeImageDownloadUrl),
      });
    }
    if (canCopyImage || (safeImageDownloadUrl !== undefined && actions.saveImage !== undefined)) {
      menuTemplate.push({ type: "separator" });
    }
  }

  if (params.isEditable) {
    menuTemplate.push(
      { role: "undo", enabled: params.editFlags.canUndo },
      { role: "redo", enabled: params.editFlags.canRedo },
      { type: "separator" },
      { role: "cut", enabled: params.editFlags.canCut },
      { role: "copy", enabled: params.editFlags.canCopy },
      { role: "paste", enabled: params.editFlags.canPaste },
      {
        role: "pasteAndMatchStyle",
        accelerator: platform === "darwin" ? "Alt+Shift+Cmd+V" : "Ctrl+Shift+V",
        registerAccelerator: false,
        enabled: params.editFlags.canPaste,
      },
      { role: "delete", enabled: params.editFlags.canDelete },
      { type: "separator" },
      { role: "selectAll", enabled: params.editFlags.canSelectAll },
    );
  } else {
    menuTemplate.push(
      { role: "copy", enabled: params.editFlags.canCopy },
      { role: "selectAll", enabled: params.editFlags.canSelectAll },
    );
  }

  menuTemplate.push(
    { type: "separator" },
    {
      label: t("toggleDevTools"),
      accelerator: platform === "darwin" ? "Alt+Command+I" : "Ctrl+Shift+I",
      registerAccelerator: false,
      click: () => actions.inspectElement(params.x, params.y),
    },
  );

  return normalizeSeparators(menuTemplate);
}

const contextMenuContents = new WeakSet<Electron.WebContents>();

export interface InstallGuestContextMenuOptions {
  readonly openExternal?: ((url: unknown) => Promise<boolean>) | undefined;
  readonly platform?: NodeJS.Platform | undefined;
}

export function installGuestContextMenu(
  ownerWindow: Electron.BrowserWindow,
  contents: Electron.WebContents,
  log: (line: string) => void,
  options?: InstallGuestContextMenuOptions,
): void {
  if (contextMenuContents.has(contents)) return;
  contextMenuContents.add(contents);
  const platform = options?.platform ?? process.platform;
  const resolveOpenExternal = () => options?.openExternal ?? getWindowExternalOpener(ownerWindow);
  const copyText = (text: string) => {
    void Promise.resolve(clipboard.writeText(text)).catch(() => log("failed to copy context-menu text"));
  };

  contents.on("context-menu", (event, params) => {
    event.preventDefault();
    if (contents.isDestroyed() || ownerWindow.isDestroyed()) return;
    // Right-clicking a guest may leave native editing roles targeting the host renderer.
    contents.focus();

    const openExternal = resolveOpenExternal();
    const menuTemplate = buildGuestContextMenuTemplate(
      params,
      {
        prefix: browserContextMenuPrefix(contents, true),
        reload: () => {
          if (!contents.isDestroyed()) contents.reload();
        },
        replaceMisspelling: (suggestion) => {
          if (!contents.isDestroyed()) contents.replaceMisspelling(suggestion);
        },
        ...(openExternal
          ? {
              openExternal: (safeUrl: string) => {
                void openExternal(safeUrl);
              },
            }
          : {}),
        copyText,
        copyImage: () => {
          void copyContextMenuImage(contents, params).catch(() => log("failed to copy context-menu image"));
        },
        saveImage: (safeImageUrl) => {
          if (!contents.isDestroyed()) contents.downloadURL(safeImageUrl);
        },
        inspectElement: (x, y) => {
          if (!contents.isDestroyed()) contents.inspectElement(x, y);
        },
      },
      platform,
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
    applyNonMacMenuBarPolicy(popup, platform);
    installGuestContextMenu(popup, popup.webContents, log, {
      openExternal: resolveOpenExternal(),
      platform,
    });
  });
}

export interface InstallAppWindowContextMenuOptions {
  readonly openExternal?: ((url: unknown) => Promise<boolean>) | undefined;
  readonly isAppUrl: (url: string | undefined) => boolean;
  readonly platform?: NodeJS.Platform | undefined;
  /** Items about the window itself, below the page's own. */
  readonly windowItems?: () => Electron.MenuItemConstructorOptions[];
}

/**
 * Installs a native context menu on the app's own BrowserWindow (main window or thread popout).
 * Never shows Reload or Download (defaultSession has no download policy) and strips link/image actions
 * for untrusted/sandboxed subframes (e.g. /live-visual-shell.html, /doc-viewer-shell.html, /artifact-shell.html,
 * host /api/assets/... & /api/artifacts/render/..., about:srcdoc) to preserve zero-egress isolation and link
 * confirmation dialogs.
 */
export function installAppWindowContextMenu(
  win: Electron.BrowserWindow,
  log: (line: string) => void,
  options: InstallAppWindowContextMenuOptions,
): void {
  const contents = win.webContents;
  if (contextMenuContents.has(contents)) return;
  contextMenuContents.add(contents);
  const platform = options.platform ?? process.platform;
  const resolveOpenExternal = () => options.openExternal ?? getWindowExternalOpener(win);
  const copyText = (text: string) => {
    void Promise.resolve(clipboard.writeText(text)).catch(() => log("failed to copy context-menu text"));
  };

  contents.on("context-menu", (event, params) => {
    event.preventDefault();
    if (contents.isDestroyed() || win.isDestroyed()) return;

    const frame = params.frame as WindowOpenFrameLike | null | undefined;
    const trustedMainFrame =
      frame !== undefined
        ? isTrustedMainFrame(contents as never, frame, options.isAppUrl)
        : options.isAppUrl(contents.getURL());

    const sanitizedParams: GuestContextMenuParamsLike = trustedMainFrame
      ? params
      : {
          ...params,
          linkURL: "",
          srcURL: "",
          mediaType: "none",
          hasImageContents: false,
        };

    const openExternal = trustedMainFrame ? resolveOpenExternal() : undefined;
    const menuTemplate = buildGuestContextMenuTemplate(
      sanitizedParams,
      {
        prefix: [],
        reload: () => undefined,
        replaceMisspelling: (suggestion) => {
          if (!contents.isDestroyed()) contents.replaceMisspelling(suggestion);
        },
        ...(openExternal
          ? {
              openExternal: (safeUrl: string) => {
                void openExternal(safeUrl);
              },
            }
          : {}),
        copyText,
        copyImage: () => {
          if (trustedMainFrame && !contents.isDestroyed()) contents.copyImageAt(params.x, params.y);
        },
        inspectElement: (x, y) => {
          if (!contents.isDestroyed()) contents.inspectElement(x, y);
        },
      },
      platform,
    );

    try {
      const windowItems = options.windowItems?.() ?? [];
      const items = windowItems.length > 0 ? normalizeSeparators([...menuTemplate, { type: "separator" }, ...windowItems]) : menuTemplate;
      Menu.buildFromTemplate(items).popup({
        window: win,
        ...(params.frame ? { frame: params.frame } : {}),
      });
    } catch (error) {
      log(`app context menu failed: ${String(error)}`);
    }
  });
}
