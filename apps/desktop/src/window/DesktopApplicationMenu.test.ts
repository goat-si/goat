// Unit tests for DesktopApplicationMenu accelerators and DevTools-scoped Cmd/Ctrl+W close.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { describe, it, mock } from "node:test";
import { runInNewContext } from "node:vm";
import ts from "typescript";

interface MenuItemLike {
  readonly label?: string;
  readonly role?: string;
  readonly type?: string;
  readonly visible?: boolean;
  readonly accelerator?: string;
  readonly registerAccelerator?: boolean;
  readonly click?: () => void;
  readonly submenu?: ReadonlyArray<MenuItemLike>;
}

function loadDesktopApplicationMenu(windows: ReadonlyArray<object> = []) {
  const path = new URL("./DesktopApplicationMenu.ts", import.meta.url);
  const source = readFileSync(path, "utf8");
  const js = ts.transpileModule(source, {
    compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
  }).outputText;
  const exports: Record<string, unknown> = {};
  const require = createRequire(import.meta.url);
  const noopText = (id: string) => id;
  runInNewContext(js, {
    exports,
    process,
    require: (id: string) =>
      id === "electron"
        ? {
            Menu: { setApplicationMenu() {}, buildFromTemplate: (t: unknown) => t },
            BrowserWindow: { getAllWindows: () => windows },
            webContents: { getAllWebContents: () => [] },
          }
        : id.includes("desktopText")
          ? { desktopText: noopText }
          : require(id),
  });
  return exports as {
    readonly buildApplicationMenuTemplate: (actions: object) => ReadonlyArray<MenuItemLike>;
    readonly configureApplicationMenu: (actions: object) => void;
    readonly attachDevToolsCloseShortcut: (contents: object, platform?: NodeJS.Platform) => void;
    readonly isDevToolsCloseChord: (input: object, platform: NodeJS.Platform) => boolean;
  };
}

function collectAccelerators(items: ReadonlyArray<MenuItemLike>): string[] {
  const found: string[] = [];
  for (const item of items) {
    if (typeof item.accelerator === "string") found.push(item.accelerator);
    if (Array.isArray(item.submenu)) found.push(...collectAccelerators(item.submenu));
  }
  return found;
}

describe("DesktopApplicationMenu Cmd/Ctrl+W hygiene", () => {
  it("never registers a global CmdOrCtrl+W menu accelerator that hijacks renderer tab close", () => {
    const { buildApplicationMenuTemplate } = loadDesktopApplicationMenu();
    for (const platform of ["darwin", "linux", "win32"] as const) {
      const template = buildApplicationMenuTemplate({
        displayName: "GOAT 2",
        platform,
        startHost() {},
        restartHost() {},
        zoomMain() {},
        runMainContentsCommand() {},
      });
      const accelerators = collectAccelerators(template);
      assert.equal(
        accelerators.some((acc) => /(?:^|\+)W$/i.test(acc)),
        false,
        `platform=${platform} must not register a global W menu accelerator, found: ${accelerators.join(", ")}`,
      );
    }
  });

  it("leaves Cmd/Ctrl+F to the renderer's thread and bot find bar (no menu accelerator claims it)", () => {
    const { buildApplicationMenuTemplate } = loadDesktopApplicationMenu();
    for (const platform of ["darwin", "linux", "win32"] as const) {
      const accelerators = collectAccelerators(
        buildApplicationMenuTemplate({ displayName: "GOAT 2", platform, startHost() {}, restartHost() {}, zoomMain() {}, runMainContentsCommand() {} }),
      );
      assert.equal(
        accelerators.some((acc) => /(?:^|\+)F$/i.test(acc)),
        false,
        `platform=${platform} must not register a global F menu accelerator, found: ${accelerators.join(", ")}`,
      );
    }
  });

  it("leaves the bot chat tab keys to the renderer on every platform (#6310: botTab.* and Alt+R)", () => {
    const { buildApplicationMenuTemplate } = loadDesktopApplicationMenu();
    // An accelerator as modifier set + key: Cmd, Ctrl and CmdOrCtrl all count as the platform's mod here.
    const chord = (accelerator: string) => {
      const parts = accelerator.split("+").map((part) => part.trim().toLowerCase());
      const key = parts.pop() ?? "";
      const mods = parts.map((part) => (/^(cmd|command|ctrl|control|cmdorctrl|commandorcontrol)$/.test(part) ? "mod" : part === "option" ? "alt" : part));
      return [...new Set(mods)].toSorted().concat(key).join("+");
    };
    // Cmd/Ctrl+T, Cmd/Ctrl+Shift+T, Ctrl+Tab, Ctrl+Shift+Tab, Cmd/Ctrl+Shift+[ and ], F2, Alt+R.
    const rendererChords = new Set(["mod+t", "mod+shift+t", "mod+tab", "mod+shift+tab", "mod+shift+[", "mod+shift+]", "f2", "alt+r"]);
    for (const platform of ["darwin", "linux", "win32"] as const) {
      const accelerators = collectAccelerators(
        buildApplicationMenuTemplate({ displayName: "GOAT 2", platform, startHost() {}, restartHost() {}, zoomMain() {}, runMainContentsCommand() {} }),
      );
      const claimed = accelerators.filter((acc) => rendererChords.has(chord(acc)));
      assert.deepEqual(claimed, [], `platform=${platform} must leave the bot chat tab keys to the renderer`);
    }
  });

  it("closes DevTools on Cmd/Ctrl+W only when DevTools itself receives before-input-event", () => {
    const { attachDevToolsCloseShortcut } = loadDesktopApplicationMenu();
    const handlers: {
      opened?: () => void;
      input?: (event: { preventDefault(): void }, input: Record<string, unknown>) => void;
    } = {};
    const closeDevTools = mock.fn();

    const contents = {
      on(event: string, cb: () => void) {
        if (event === "devtools-opened") handlers.opened = cb;
      },
      isDestroyed: () => false,
      closeDevTools,
      devToolsWebContents: {
        on(event: string, cb: (event: { preventDefault(): void }, input: Record<string, unknown>) => void) {
          if (event === "before-input-event") handlers.input = cb;
        },
        isDestroyed: () => false,
      },
    };

    attachDevToolsCloseShortcut(contents, "darwin");
    assert.ok(handlers.opened);
    handlers.opened();
    assert.ok(handlers.input);

    // Unrelated key or wrong modifier does not close DevTools.
    const ignorePrevent = mock.fn();
    handlers.input({ preventDefault: ignorePrevent }, {
      type: "keyDown",
      key: "w",
      code: "KeyW",
      meta: false,
      control: true,
      alt: false,
      shift: false,
    });
    assert.equal(ignorePrevent.mock.callCount(), 0);
    assert.equal(closeDevTools.mock.callCount(), 0);

    // Cmd+W (including Korean IME key="Process" with code="KeyW") closes DevTools and prevents default.
    const prevent = mock.fn();
    handlers.input({ preventDefault: prevent }, {
      type: "keyDown",
      key: "Process",
      code: "KeyW",
      meta: true,
      control: false,
      alt: false,
      shift: false,
    });
    assert.equal(prevent.mock.callCount(), 1);
    assert.equal(closeDevTools.mock.callCount(), 1);
  });

  it("deduplicates DevTools before-input-event listeners across repeated devtools-opened events", () => {
    const { attachDevToolsCloseShortcut } = loadDesktopApplicationMenu();
    let opened: (() => void) | undefined;
    let attachCount = 0;
    const sharedDevTools = {
      isDestroyed: () => false,
      on(event: string) {
        if (event === "before-input-event") attachCount += 1;
      },
    };
    const contents = {
      on(event: string, cb: () => void) {
        if (event === "devtools-opened") opened = cb;
      },
      isDestroyed: () => false,
      closeDevTools() {},
      devToolsWebContents: sharedDevTools,
    };

    attachDevToolsCloseShortcut(contents, "darwin");
    opened?.();
    opened?.();
    assert.equal(attachCount, 1);
  });

  it("exposes Settings and Keyboard Shortcuts menu items with registerAccelerator: false and no F/W accelerators", () => {
    const { buildApplicationMenuTemplate } = loadDesktopApplicationMenu();
    const flatten = (items: ReadonlyArray<MenuItemLike>): MenuItemLike[] =>
      items.flatMap((item) => [item, ...(Array.isArray(item.submenu) ? flatten(item.submenu) : [])]);

    for (const platform of ["darwin", "linux", "win32"] as const) {
      const openSettings = mock.fn();
      const openShortcutsHelp = mock.fn();
      const template = buildApplicationMenuTemplate({
        displayName: "GOAT 2",
        platform,
        startHost() {},
        restartHost() {},
        openSettings,
        openShortcutsHelp,
        zoomMain() {},
        runMainContentsCommand() {},
      });
      const all = flatten(template);
      const settingsItem = all.find((item) => item.label === "settings");
      const shortcutsItem = all.find((item) => item.label === "keyboardShortcuts");
      assert.ok(settingsItem, `platform=${platform} must expose Settings menu item`);
      assert.equal(settingsItem.accelerator, "CmdOrCtrl+,");
      assert.equal(settingsItem.registerAccelerator, false);
      settingsItem.click?.();
      assert.equal(openSettings.mock.callCount(), 1);

      assert.ok(shortcutsItem, `platform=${platform} must expose Keyboard Shortcuts menu item`);
      assert.equal(shortcutsItem.accelerator, "Shift+CmdOrCtrl+/");
      assert.equal(shortcutsItem.registerAccelerator, false);
      shortcutsItem.click?.();
      assert.equal(openShortcutsHelp.mock.callCount(), 1);

      const accelerators = collectAccelerators(template);
      assert.equal(
        accelerators.some((acc) => /(?:^|\+)[FW]$/i.test(acc)),
        false,
        `platform=${platform} must not register global F or W accelerators`,
      );
    }
  });
});

describe("Reset Appearance to Default (appearance recovery, Layer 3)", () => {
  it("is a View item with a registered CmdOrCtrl+Alt+Shift+R accelerator on every platform, unique in the menu", () => {
    const { buildApplicationMenuTemplate } = loadDesktopApplicationMenu();
    const flatten = (items: ReadonlyArray<MenuItemLike>): MenuItemLike[] =>
      items.flatMap((item) => [item, ...(Array.isArray(item.submenu) ? flatten(item.submenu) : [])]);
    for (const platform of ["darwin", "linux", "win32"] as const) {
      const resetAppearance = mock.fn();
      const template = buildApplicationMenuTemplate({
        displayName: "GOAT 2",
        platform,
        startHost() {},
        restartHost() {},
        resetAppearance,
        zoomMain() {},
        runMainContentsCommand() {},
      });
      const view = template.find((item: MenuItemLike) => item.label === "view") as MenuItemLike;
      const item = (view.submenu ?? []).find((entry) => entry.label === "resetAppearance");
      assert.ok(item, `platform=${platform} must expose View > Reset Appearance to Default`);
      assert.equal(item.accelerator, "CmdOrCtrl+Alt+Shift+R");
      // Main handles it before the page: never a display-only hint.
      assert.notEqual(item.registerAccelerator, false);
      item.click?.();
      assert.equal(resetAppearance.mock.callCount(), 1);
      const same = collectAccelerators(template).filter((acc) => acc === "CmdOrCtrl+Alt+Shift+R");
      assert.equal(same.length, 1);
      assert.equal(flatten(template).filter((entry) => entry.label === "resetAppearance").length, 1);
    }
  });
});

describe("Help menu: logs, crash reports and diagnostics (#5631)", () => {
  const { buildApplicationMenuTemplate } = loadDesktopApplicationMenu();
  for (const platform of ["darwin", "win32", "linux"] as const) {
    it("is the last menu on " + platform + " and runs each action", () => {
      const ran: string[] = [];
      const template = buildApplicationMenuTemplate({
        displayName: "GOAT 2", platform, startHost() {}, restartHost() {}, zoomMain() {}, runMainContentsCommand() {},
        showLogs: () => void ran.push("logs"),
        showCrashReports: () => void ran.push("crashes"),
        copyDiagnostics: () => void ran.push("diagnostics"),
      }) as ReadonlyArray<MenuItemLike & { readonly role?: string }>;
      const help = template.at(-1)!;
      assert.equal(help.role, "help");
      assert.equal(help.label, "help");
      assert.deepEqual(Array.from(help.submenu ?? [], (item) => item.label), ["showLogs", "showCrashReports", "copyDiagnostics"]);
      for (const item of help.submenu ?? []) item.click?.();
      assert.deepEqual(ran, ["logs", "crashes", "diagnostics"]);
    });
  }
});

describe("Cross-OS application menu hierarchy and non-macOS menu bar policy", () => {
  it("gates macOS-only Window zoom/front roles to darwin and keeps Windows/Linux Window menu clean", () => {
    const { buildApplicationMenuTemplate } = loadDesktopApplicationMenu();
    const darwinTemplate = buildApplicationMenuTemplate({
      displayName: "GOAT 2", platform: "darwin", startHost() {}, restartHost() {}, zoomMain() {}, runMainContentsCommand() {},
    });
    const darwinWindow = darwinTemplate.find((item) => item.role === "windowMenu");
    assert.ok(darwinWindow?.submenu?.some((item) => item.role === "zoom"));
    assert.ok(darwinWindow?.submenu?.some((item) => item.role === "front"));

    for (const platform of ["win32", "linux"] as const) {
      const template = buildApplicationMenuTemplate({
        displayName: "GOAT 2", platform, startHost() {}, restartHost() {}, zoomMain() {}, runMainContentsCommand() {},
      });
      const winMenu = template.find((item) => item.role === "windowMenu");
      assert.ok(winMenu, `platform=${platform} must have Window menu`);
      assert.deepEqual(
        Array.from(winMenu.submenu ?? [], (item) => item.role),
        ["minimize"],
        `platform=${platform} must not include macOS-only zoom/front roles`,
      );
    }
  });

  it("offers Keep on Top in the macOS Window menu with the state of the window in front, and only when wired", () => {
    const { buildApplicationMenuTemplate } = loadDesktopApplicationMenu();
    let toggles = 0;
    const build = (platform: NodeJS.Platform, checked: boolean) =>
      buildApplicationMenuTemplate({
        displayName: "GOAT 2", platform, startHost() {}, restartHost() {}, zoomMain() {}, runMainContentsCommand() {},
        keepOnTop: { state: () => ({ checked, enabled: checked }), toggle: () => { toggles += 1; } },
      }).find((item) => item.role === "windowMenu")?.submenu?.find((item) => (item as { id?: string }).id === "keep-on-top") as
        | { type?: string; label?: string; checked?: boolean; enabled?: boolean; click?: () => void } | undefined;
    const on = build("darwin", true);
    assert.deepEqual([on?.type, on?.label, on?.checked, on?.enabled], ["checkbox", "keepOnTop", true, true]);
    const off = build("darwin", false);
    assert.deepEqual([off?.checked, off?.enabled], [false, false]);
    on?.click?.();
    assert.equal(toggles, 1);
    for (const platform of ["win32", "linux"] as const) assert.equal(build(platform, true), undefined, "the menu bar is hidden there: the window's own menu has it");
  });

  it("groups File menu with separators, localizes Quit on Windows/Linux, and enables CmdOrCtrl+Shift+= zoom across all OSes", () => {
    const { buildApplicationMenuTemplate } = loadDesktopApplicationMenu();
    for (const platform of ["darwin", "win32", "linux"] as const) {
      const template = buildApplicationMenuTemplate({
        displayName: "GOAT 2",
        platform,
        startHost() {},
        restartHost() {},
        checkForUpdates() {},
        openSettings() {},
        zoomMain() {},
        runMainContentsCommand() {},
      });
      const fileMenu = template.find((item) => item.label === "file");
      assert.ok(fileMenu?.submenu);
      const sepCount = fileMenu.submenu.filter((item) => item.type === "separator").length;
      assert.ok(sepCount >= (platform === "darwin" ? 1 : 2), `platform=${platform} File menu must separate groups`);
      if (platform !== "darwin") {
        const quitItem = fileMenu.submenu.at(-1);
        assert.equal(quitItem?.role, "quit");
        assert.equal(quitItem?.label, "quitNamed");
      }
      const viewMenu = template.find((item) => item.label === "view");
      const shiftEq = (viewMenu?.submenu ?? []).find((item) => item.accelerator === "CmdOrCtrl+Shift+=");
      assert.ok(shiftEq, `platform=${platform} must register hidden CmdOrCtrl+Shift+= zoom-in`);
      assert.equal(shiftEq.visible, false);
    }
  });

  it("enforces autoHideMenuBar and hidden menu bar visibility on win32/linux when configureApplicationMenu runs", () => {
    const calls: string[] = [];
    const fakeWin = {
      isDestroyed: () => false,
      setAutoHideMenuBar: (value: boolean) => calls.push(`autoHide:${String(value)}`),
      setMenuBarVisibility: (value: boolean) => calls.push(`visible:${String(value)}`),
    };
    const { configureApplicationMenu } = loadDesktopApplicationMenu([fakeWin]);
    configureApplicationMenu({
      displayName: "GOAT 2", platform: "darwin", startHost() {}, restartHost() {}, zoomMain() {}, runMainContentsCommand() {},
    });
    assert.deepEqual(calls, []);

    configureApplicationMenu({
      displayName: "GOAT 2", platform: "win32", startHost() {}, restartHost() {}, zoomMain() {}, runMainContentsCommand() {},
    });
    configureApplicationMenu({
      displayName: "GOAT 2", platform: "linux", startHost() {}, restartHost() {}, zoomMain() {}, runMainContentsCommand() {},
    });
    assert.deepEqual(calls, ["autoHide:true", "visible:false", "autoHide:true", "visible:false"]);
  });
});
