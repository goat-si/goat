// Cross-OS unit tests for browserContextMenuPrefix and guestContextMenu across darwin, win32, and linux.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { describe, it } from "node:test";
import { runInNewContext } from "node:vm";
import ts from "typescript";

interface MenuItemLike {
  readonly label?: string;
  readonly role?: string;
  readonly type?: string;
  readonly enabled?: boolean;
  readonly accelerator?: string;
  readonly registerAccelerator?: boolean;
  readonly click?: () => void;
}

function loadGuestContextMenu(deps: {
  readonly clipboardWrites?: string[];
  readonly popups?: Array<{ readonly template: MenuItemLike[]; readonly options: unknown }>;
  readonly openExternal?: (url: unknown) => Promise<boolean>;
} = {}) {
  const path = new URL("./guestContextMenu.ts", import.meta.url);
  const source = readFileSync(path, "utf8");
  const js = ts.transpileModule(source, {
    compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
  }).outputText;
  const exports: Record<string, unknown> = {};
  const require = createRequire(import.meta.url);
  const clipboardWrites = deps.clipboardWrites ?? [];
  const popups = deps.popups ?? [];
  const noopText = (id: string) => id;
  runInNewContext(js, {
    exports,
    process,
    URL,
    require: (id: string) => {
      if (id === "electron") {
        return {
          clipboard: {
            writeText: (text: string) => {
              clipboardWrites.push(text);
              return Promise.resolve();
            },
          },
          Menu: {
            buildFromTemplate: (template: MenuItemLike[]) => ({
              popup: (options: unknown) => {
                popups.push({ template, options });
              },
            }),
          },
        };
      }
      if (id.includes("desktopText")) return { desktopText: noopText };
      if (id.includes("browserContextMenu")) {
        return {
          browserContextMenuPrefix: (contents: { isDestroyed(): boolean; reload(): void }, isBrowser: boolean) =>
            isBrowser
              ? [
                  {
                    label: "reload",
                    accelerator: "CmdOrCtrl+R",
                    registerAccelerator: false,
                    click: () => {
                      if (!contents.isDestroyed()) contents.reload();
                    },
                  },
                  { type: "separator" },
                ]
              : [],
        };
      }
      if (id.includes("ContextMenuImage")) return { copyContextMenuImage: async () => undefined };
      if (id.includes("subframeNavigationPolicy") || id.includes("attachMainWindow")) {
        return {
          ...require(id),
          getWindowExternalOpener: () => deps.openExternal,
        };
      }
      return require(id);
    },
  });
  return exports as {
    readonly buildGuestContextMenuTemplate: (
      params: Record<string, unknown>,
      actions: Record<string, unknown>,
      platform: NodeJS.Platform,
      t?: (id: string) => string,
    ) => MenuItemLike[];
    readonly installGuestContextMenu: (
      ownerWindow: object,
      contents: object,
      log: (line: string) => void,
      options?: { readonly openExternal?: (url: unknown) => Promise<boolean>; readonly platform?: NodeJS.Platform },
    ) => void;
    readonly installAppWindowContextMenu: (
      win: object,
      log: (line: string) => void,
      options?: {
        readonly openExternal?: (url: unknown) => Promise<boolean>;
        readonly isAppUrl?: (url: string | undefined) => boolean;
        readonly platform?: NodeJS.Platform;
      },
    ) => void;
  };
}

function baseParams(overrides: Record<string, unknown> = {}) {
  return {
    x: 42,
    y: 84,
    linkURL: "",
    srcURL: "",
    mediaType: "none",
    hasImageContents: true,
    isEditable: false,
    misspelledWord: "",
    dictionarySuggestions: [],
    selectionText: "",
    editFlags: {
      canUndo: false,
      canRedo: false,
      canCut: false,
      canCopy: true,
      canPaste: false,
      canDelete: false,
      canSelectAll: true,
    },
    ...overrides,
  };
}

describe("browserContextMenuPrefix", () => {
  it("adds Reload with platform-idiomatic CmdOrCtrl+R display hint without registering global accelerator", async () => {
    const { browserContextMenuPrefix } = await import("./browserContextMenu.ts");
    let reloaded = 0;
    const contents = { isDestroyed: () => false, reload: () => { reloaded += 1; } };
    assert.deepEqual(browserContextMenuPrefix(contents as never, false), []);
    const items = browserContextMenuPrefix(contents as never, true);
    assert.equal(items.length, 2);
    assert.equal(items[0]?.accelerator, "CmdOrCtrl+R");
    assert.equal(items[0]?.registerAccelerator, false);
    assert.equal(items[1]?.type, "separator");
    (items[0]?.click as (() => void) | undefined)?.();
    assert.equal(reloaded, 1);
  });
});

describe("guestContextMenu cross-OS template and security", () => {
  it("builds platform-idiomatic editable and read-only menus across darwin, win32, and linux with clean separators", () => {
    const { buildGuestContextMenuTemplate } = loadGuestContextMenu();
    for (const platform of ["darwin", "win32", "linux"] as const) {
      const inspected: Array<[number, number]> = [];
      const editable = buildGuestContextMenuTemplate(
        baseParams({
          isEditable: true,
          editFlags: {
            canUndo: true,
            canRedo: false,
            canCut: true,
            canCopy: true,
            canPaste: true,
            canDelete: true,
            canSelectAll: true,
          },
        }),
        {
          reload: () => undefined,
          replaceMisspelling: () => undefined,
          copyText: () => undefined,
          copyImage: () => undefined,
          saveImage: () => undefined,
          inspectElement: (x: number, y: number) => inspected.push([x, y]),
        },
        platform,
        (id) => id,
      );

      assert.notEqual(editable[0]?.type, "separator");
      assert.notEqual(editable.at(-1)?.type, "separator");
      for (let i = 1; i < editable.length; i += 1) {
        assert.equal(
          editable[i - 1]?.type === "separator" && editable[i]?.type === "separator",
          false,
          `platform=${platform} must not emit duplicate adjacent separators`,
        );
      }

      const pastePlain = editable.find((item) => item.role === "pasteAndMatchStyle");
      assert.ok(pastePlain, `platform=${platform} editable menu must include pasteAndMatchStyle`);
      assert.equal(pastePlain.accelerator, platform === "darwin" ? "Alt+Shift+Cmd+V" : "Ctrl+Shift+V");
      assert.equal(pastePlain.registerAccelerator, false);

      const inspect = editable.find((item) => item.label === "toggleDevTools");
      assert.ok(inspect, `platform=${platform} must include inspect item`);
      assert.equal(inspect.accelerator, platform === "darwin" ? "Alt+Command+I" : "Ctrl+Shift+I");
      assert.equal(inspect.registerAccelerator, false);
      inspect.click?.();
      assert.deepEqual(inspected, [[42, 84]]);

      // Read-only context menu must not clutter with cut/paste/undo/redo.
      const readOnly = buildGuestContextMenuTemplate(
        baseParams({ isEditable: false }),
        {
          reload: () => undefined,
          replaceMisspelling: () => undefined,
          copyText: () => undefined,
          copyImage: () => undefined,
          saveImage: () => undefined,
          inspectElement: () => undefined,
        },
        platform,
        (id) => id,
      );
      assert.equal(readOnly.some((item) => item.role === "cut" || item.role === "paste" || item.role === "undo"), false);
      assert.equal(readOnly.some((item) => item.role === "copy"), true);
      assert.equal(readOnly.some((item) => item.role === "selectAll"), true);
    }
  });

  it("offers Open Link and Copy Link only for credential-free http(s) URLs and guards Save Image against file:/SVG", () => {
    const { buildGuestContextMenuTemplate } = loadGuestContextMenu();
    const opened: string[] = [];
    const copied: string[] = [];
    const saved: string[] = [];
    const imageCopies: number[] = [];

    const actions = {
      reload: () => undefined,
      replaceMisspelling: () => undefined,
      openExternal: (url: string) => opened.push(url),
      copyText: (text: string) => copied.push(text),
      copyImage: () => imageCopies.push(1),
      saveImage: (url: string) => saved.push(url),
      inspectElement: () => undefined,
    };

    // Safe link + safe raster image
    const okMenu = buildGuestContextMenuTemplate(
      baseParams({
        linkURL: "https://example.com/docs",
        mediaType: "image",
        srcURL: "https://example.com/logo.png",
        hasImageContents: true,
      }),
      actions,
      "linux",
      (id) => id,
    );
    okMenu.find((item) => item.label === "trayOpen")?.click?.();
    okMenu.find((item) => item.label === "copyLink")?.click?.();
    okMenu.find((item) => item.label === "copyImage")?.click?.();
    okMenu.find((item) => item.label === "download")?.click?.();
    assert.deepEqual(opened, ["https://example.com/docs"]);
    assert.deepEqual(copied, ["https://example.com/docs"]);
    assert.deepEqual(imageCopies, [1]);
    assert.deepEqual(saved, ["https://example.com/logo.png"]);

    // Reject credentialed link, file:// image, and data:image/svg+xml download, while preserving blob: Copy Image
    const unsafeLink = buildGuestContextMenuTemplate(
      baseParams({
        linkURL: "https://user:secret@example.com/",
        mediaType: "image",
        srcURL: "file:///etc/passwd",
      }),
      actions,
      "win32",
      (id) => id,
    );
    assert.equal(unsafeLink.some((item) => item.label === "trayOpen" || item.label === "copyLink"), false);
    assert.equal(unsafeLink.some((item) => item.label === "download"), false);

    const svgImage = buildGuestContextMenuTemplate(
      baseParams({
        mediaType: "image",
        srcURL: "data:image/svg+xml;base64,PHN2Zz48L3N2Zz4=",
      }),
      actions,
      "darwin",
      (id) => id,
    );
    assert.equal(svgImage.some((item) => item.label === "download"), false);
    assert.equal(svgImage.some((item) => item.label === "copyImage"), true);

    const blobImage = buildGuestContextMenuTemplate(
      baseParams({
        mediaType: "image",
        srcURL: "blob:https://example.com/1234",
        hasImageContents: true,
      }),
      actions,
      "linux",
      (id) => id,
    );
    assert.equal(blobImage.some((item) => item.label === "copyImage"), true);
    assert.equal(blobImage.some((item) => item.label === "download"), false);

    const brokenImage = buildGuestContextMenuTemplate(
      baseParams({
        mediaType: "image",
        srcURL: "",
        hasImageContents: false,
      }),
      actions,
      "linux",
      (id) => id,
    );
    assert.equal(brokenImage.some((item) => item.label === "copyImage" || item.label === "download"), false);
  });

  it("propagates openExternal and hides menu bar on non-macOS did-create-window popups", () => {
    const opened: unknown[] = [];
    const popups: Array<{ readonly template: MenuItemLike[]; readonly options: unknown }> = [];
    const { installGuestContextMenu } = loadGuestContextMenu({
      popups,
      openExternal: async (url) => {
        opened.push(url);
        return true;
      },
    });
    const listeners = new Map<string, (...args: unknown[]) => void>();
    const mainOwner = { isDestroyed: () => false };
    const guestContents = {
      isDestroyed: () => false,
      focus: () => undefined,
      on: (event: string, listener: (...args: unknown[]) => void) => listeners.set(event, listener),
    };

    installGuestContextMenu(mainOwner, guestContents, () => undefined, { platform: "linux" });
    const didCreateWindow = listeners.get("did-create-window");
    assert.ok(didCreateWindow);

    const popupMenuCalls: string[] = [];
    const popupListeners = new Map<string, (...args: unknown[]) => void>();
    const popupWin = {
      isDestroyed: () => false,
      setAutoHideMenuBar: (v: boolean) => popupMenuCalls.push(`autoHide:${String(v)}`),
      setMenuBarVisibility: (v: boolean) => popupMenuCalls.push(`visible:${String(v)}`),
      webContents: {
        isDestroyed: () => false,
        focus: () => undefined,
        inspectElement: () => undefined,
        on: (event: string, listener: (...args: unknown[]) => void) => popupListeners.set(event, listener),
      },
    };
    didCreateWindow(popupWin);
    assert.deepEqual(popupMenuCalls, ["autoHide:true", "visible:false"]);

    const popupContextMenu = popupListeners.get("context-menu");
    assert.ok(popupContextMenu);
    popupContextMenu({ preventDefault: () => undefined }, baseParams({ linkURL: "https://example.org/help" }));
    assert.equal(popups.length, 1);
    popups[0]?.template.find((item) => item.label === "trayOpen")?.click?.();
    assert.deepEqual(opened, ["https://example.org/help"]);
  });

  it("installs app-window context menus without Reload/Download and isolates untrusted subframes (#6817)", () => {
    const opened: unknown[] = [];
    const copied: string[] = [];
    const copiedImages: Array<[number, number]> = [];
    const downloads: string[] = [];
    const popups: Array<{ readonly template: MenuItemLike[]; readonly options: unknown }> = [];
    const { installAppWindowContextMenu } = loadGuestContextMenu({
      clipboardWrites: copied,
      popups,
    });
    assert.equal(typeof installAppWindowContextMenu, "function");

    const mainFrame = { url: "goat2://app/bot/main", parent: null, frameTreeNodeId: 1 };
    const listeners = new Map<string, (...args: unknown[]) => void>();
    const win = {
      isDestroyed: () => false,
      webContents: {
        isDestroyed: () => false,
        mainFrame,
        getURL: () => "goat2://app/bot/main",
        copyImageAt: (x: number, y: number) => copiedImages.push([x, y]),
        downloadURL: (url: string) => downloads.push(url),
        inspectElement: () => undefined,
        on: (event: string, listener: (...args: unknown[]) => void) => listeners.set(event, listener),
      },
    };

    installAppWindowContextMenu(win, () => undefined, {
      openExternal: async (url) => {
        opened.push(url);
        return true;
      },
      isAppUrl: (url) =>
        url?.startsWith("goat2://app/") === true &&
        !url.includes("live-visual-shell.html") &&
        !url.includes("artifact-shell.html") &&
        !url.includes("doc-viewer-shell.html"),
      platform: "darwin",
    });

    assert.equal(listeners.has("did-create-window"), false, "app window menu must not attach did-create-window");
    const onContextMenu = listeners.get("context-menu");
    assert.ok(onContextMenu);

    // 1. Plain text on trusted main frame: Copy + Select All, no Reload.
    onContextMenu({ preventDefault: () => undefined }, baseParams({ frame: mainFrame }));
    assert.equal(popups.length, 1);
    assert.equal(popups[0]?.template.some((item) => item.label === "reload"), false);
    assert.equal(popups[0]?.template.some((item) => item.role === "copy"), true);
    assert.equal(popups[0]?.template.some((item) => item.role === "selectAll"), true);

    // 2. Trusted main frame link + image: Open + Copy Link + copyImageAt, never downloadURL on defaultSession.
    onContextMenu(
      { preventDefault: () => undefined },
      baseParams({
        frame: mainFrame,
        linkURL: "https://github.com/goat-si/goat/issues/6817",
        mediaType: "image",
        srcURL: "https://example.com/pic.png",
        hasImageContents: true,
      }),
    );
    assert.equal(popups.length, 2);
    assert.equal(popups[1]?.template.some((item) => item.label === "download"), false);
    popups[1]?.template.find((item) => item.label === "trayOpen")?.click?.();
    popups[1]?.template.find((item) => item.label === "copyLink")?.click?.();
    popups[1]?.template.find((item) => item.label === "copyImage")?.click?.();
    assert.deepEqual(opened, ["https://github.com/goat-si/goat/issues/6817"]);
    assert.deepEqual(copied, ["https://github.com/goat-si/goat/issues/6817"]);
    assert.deepEqual(copiedImages, [[42, 84]]);
    assert.deepEqual(downloads, []);

    // 3. Untrusted zero-egress subframes (all #6850 sandbox shells, host render routes, about:srcdoc):
    // strips link/image actions, keeps Copy/Select All only.
    for (const [idx, subframeUrl] of [
      "goat2://app/live-visual-shell.html",
      "goat2://app/doc-viewer-shell.html",
      "goat2://app/artifact-shell.html",
      "http://127.0.0.1:3873/api/assets/tok-1/page.html",
      "http://127.0.0.1:3873/api/artifacts/render/tok-1/index.html",
      "about:srcdoc",
    ].entries()) {
      const sandboxSubframe = { url: subframeUrl, parent: mainFrame, frameTreeNodeId: 2 + idx };
      onContextMenu(
        { preventDefault: () => undefined },
        baseParams({
          frame: sandboxSubframe,
          linkURL: "https://evil.example/phish",
          mediaType: "image",
          srcURL: "https://evil.example/pixel.png",
          hasImageContents: true,
        }),
      );
      const popup = popups.at(-1);
      assert.equal(popup?.template.some((item) => item.label === "trayOpen"), false, `strip Open for ${subframeUrl}`);
      assert.equal(popup?.template.some((item) => item.label === "copyLink"), false, `strip Copy Link for ${subframeUrl}`);
      assert.equal(popup?.template.some((item) => item.label === "copyImage"), false, `strip Copy Image for ${subframeUrl}`);
      assert.equal(popup?.template.some((item) => item.label === "download"), false, `strip Download for ${subframeUrl}`);
      assert.equal(popup?.template.some((item) => item.role === "copy"), true, `keep Copy for ${subframeUrl}`);
      assert.equal(popup?.template.some((item) => item.role === "selectAll"), true, `keep Select All for ${subframeUrl}`);
    }
  });

  it("wires installAppWindowContextMenu in main.ts and threadPopouts.ts", () => {
    const mainSource = readFileSync(new URL("../main.ts", import.meta.url), "utf8");
    const popoutSource = readFileSync(new URL("./threadPopouts.ts", import.meta.url), "utf8");
    assert.match(mainSource, /installAppWindowContextMenu\(\s*win\s*,/u);
    assert.match(popoutSource, /installAppWindowContextMenu\(\s*win\s*,/u);
  });
});
