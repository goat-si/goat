import { desktopText, type DesktopTranslator } from "../i18n/desktopText.ts";
// Lifted from GOAT v1 apps/desktop/src/window/DesktopApplicationMenu.ts (adapted): same template,
// order, labels and accelerators, without the items whose features GOAT 2 does not have yet
// (Check for Updates, Settings..., Paste as Text, "Let GOAT Use a Browser Tab…"). v1's
// "Server recovery..." is "Start Host" (leaves the host's crash-loop pause) and "Restart Host…"
// (asks first, then ends the running host and starts a fresh one) here.
import { BrowserWindow, Menu, type MenuItemConstructorOptions } from "electron";

/** View > Reset Appearance to Default. */
export const RESET_APPEARANCE_ACCELERATOR = "CmdOrCtrl+Alt+Shift+R";

export type MainWindowZoomDirection = "in" | "out" | "reset";
export type MainWindowContentsCommand = "reload" | "forceReload" | "toggleDevTools";

export interface DesktopApplicationMenuActions {
  readonly displayName: string;
  readonly platform: NodeJS.Platform;
  readonly startHost: () => void;
  readonly restartHost: () => void;
  readonly checkForUpdates?: () => void;
  readonly openSettings?: () => void;
  readonly openShortcutsHelp?: () => void;
  /** Appearance recovery (Layer 3): back to the default look, handled by main even when page styles are broken. */
  readonly resetAppearance?: () => void;
  /** Help (#5631): open the logs folder, open the local crash reports folder, copy redacted diagnostics. */
  readonly showLogs?: () => void;
  readonly showCrashReports?: () => void;
  readonly copyDiagnostics?: () => void;
  /** Keeps the thread window in front above other apps (window/keepOnTop.ts, macOS). */
  readonly keepOnTop?: { readonly state: () => { readonly checked: boolean; readonly enabled: boolean }; readonly toggle: () => void };
  readonly zoomMain: (direction: MainWindowZoomDirection) => void;
  readonly runMainContentsCommand: (command: MainWindowContentsCommand) => void;
}

export function buildApplicationMenuTemplate(
  actions: DesktopApplicationMenuActions,
  t: DesktopTranslator = desktopText,
): MenuItemConstructorOptions[] {
  const { displayName, platform } = actions;
  const zoomClick = (direction: MainWindowZoomDirection) => () => actions.zoomMain(direction);
  const mainContentsClick = (command: MainWindowContentsCommand) => () =>
    actions.runMainContentsCommand(command);
  const template: MenuItemConstructorOptions[] = [];

  if (platform === "darwin") {
    template.push({
      label: displayName,
      submenu: [
        { role: "about", label: t("about", { name: displayName }) },
        ...(actions.checkForUpdates
          ? [{ label: t("checkUpdates"), click: actions.checkForUpdates }]
          : []),
        ...(actions.openSettings
          ? [
              { type: "separator" as const },
              {
                label: t("settings"),
                // Display hint only: keep renderer focus, terminal, overlay, and keybinding-capture guards intact.
                accelerator: "CmdOrCtrl+,",
                registerAccelerator: false,
                click: actions.openSettings,
              },
            ]
          : []),
        { type: "separator" },
        { role: "services", label: t("menuServices") },
        { type: "separator" },
        { role: "hide", label: t("hide", { name: displayName }) },
        { role: "hideOthers", label: t("menuHideOthers") },
        { role: "unhide", label: t("menuShowAll") },
        { type: "separator" },
        { role: "quit", label: t("quitNamed", { name: displayName }) },
      ],
    });
  }

  template.push(
    {
      label: t("file"),
      submenu: [
        { label: t("startHost"), click: actions.startHost },
        { label: t("restartHost"), click: actions.restartHost },
        ...(platform !== "darwin" && (actions.checkForUpdates || actions.openSettings)
          ? [{ type: "separator" as const }]
          : []),
        ...(platform !== "darwin" && actions.checkForUpdates
          ? [{ label: t("checkUpdates"), click: actions.checkForUpdates }]
          : []),
        ...(platform !== "darwin" && actions.openSettings
          ? [
              {
                label: t("settings"),
                accelerator: "CmdOrCtrl+,",
                registerAccelerator: false,
                click: actions.openSettings,
              },
            ]
          : []),
        { type: "separator" as const },
        // Do NOT register an application-menu accelerator for CmdOrCtrl+W: Electron intercepts
        // menu accelerators before the renderer receives keydown, which steals Cmd/Ctrl+W from
        // renderer tab/panel close (`rightPanel.close` / `terminal.close`). DevTools Cmd/Ctrl+W
        // is attached directly on `devtools-opened` via `attachDevToolsCloseShortcut`.
        // Cmd/Ctrl+W belongs to the renderer's tab close; it must never close the window.
        platform === "darwin"
          ? { label: t("closeWindow"), click: (_item, window) => window?.close() }
          : { role: "quit", label: t("quitNamed", { name: displayName }) },
      ],
    },
    {
      label: t("edit"),
      // No Find item: Cmd/Ctrl+F reaches the renderer, which opens the thread and bot find bar (or the preview's own find).
      submenu: [
        { role: "undo", label: t("menuUndo") },
        { role: "redo", label: t("menuRedo") },
        { type: "separator" },
        { role: "cut", label: t("menuCut") },
        { role: "copy", label: t("menuCopy") },
        { role: "paste", label: t("menuPaste") },
        { role: "delete", label: t("menuDelete") },
        { type: "separator" },
        { role: "selectAll", label: t("menuSelectAll") },
        ...(platform === "darwin"
          ? [
              { type: "separator" as const },
              {
                label: t("speech"),
                submenu: [
                  { role: "startSpeaking" as const, label: t("menuStartSpeaking") },
                  { role: "stopSpeaking" as const, label: t("menuStopSpeaking") },
                ],
              },
            ]
          : []),
      ],
    },
    {
      label: t("view"),
      submenu: [
        /* Native reload/DevTools/zoom roles target focused guests; these commands must target the app. */
        { label: t("reload"), accelerator: "CmdOrCtrl+R", click: mainContentsClick("reload") },
        {
          label: t("forceReload"),
          accelerator: "Shift+CmdOrCtrl+R",
          click: mainContentsClick("forceReload"),
        },
        {
          label: t("toggleDevTools"),
          accelerator: platform === "darwin" ? "Alt+Command+I" : "Ctrl+Shift+I",
          click: mainContentsClick("toggleDevTools"),
        },
        { type: "separator" },
        { label: t("actualSize"), accelerator: "CmdOrCtrl+0", click: zoomClick("reset") },
        { label: t("zoomIn"), accelerator: "CmdOrCtrl+=", click: zoomClick("in") },
        {
          label: t("zoomIn"),
          accelerator: "CmdOrCtrl+Plus",
          visible: false,
          click: zoomClick("in"),
        },
        {
          label: t("zoomIn"),
          accelerator: "CmdOrCtrl+Shift+=",
          visible: false,
          click: zoomClick("in"),
        },
        { label: t("zoomOut"), accelerator: "CmdOrCtrl+-", click: zoomClick("out") },
        // Keypad codes do not match number-row accelerators.
        {
          label: t("actualSize"),
          accelerator: "CmdOrCtrl+num0",
          visible: false,
          click: zoomClick("reset"),
        },
        {
          label: t("zoomIn"),
          accelerator: "CmdOrCtrl+numadd",
          visible: false,
          click: zoomClick("in"),
        },
        {
          label: t("zoomOut"),
          accelerator: "CmdOrCtrl+numsub",
          visible: false,
          click: zoomClick("out"),
        },
        { type: "separator" },
        ...(actions.openShortcutsHelp
          ? [
              {
                label: t("keyboardShortcuts"),
                // Display hint only: renderer owns focus, terminal, overlay, and custom rebind resolution.
                accelerator: "Shift+CmdOrCtrl+/",
                registerAccelerator: false,
                click: actions.openShortcutsHelp,
              },
              { type: "separator" as const },
            ]
          : []),
        ...(actions.resetAppearance
          ? [
              {
                label: t("resetAppearance"),
                // A real menu accelerator: main handles it before the renderer, so a theme cannot hide or eat it.
                accelerator: RESET_APPEARANCE_ACCELERATOR,
                click: actions.resetAppearance,
              },
              { type: "separator" as const },
            ]
          : []),
        { role: "togglefullscreen", label: t("menuFullScreen") },
      ],
    },
    {
      // Electron's default Window submenu adds a Ctrl+W close role off macOS; zoom/front are macOS-only roles.
      role: "windowMenu",
      label: t("windowMenu"),
      submenu: [
        { role: "minimize", label: t("menuMinimize") },
        ...(platform === "darwin"
          ? [
              { role: "zoom" as const, label: t("menuZoom") },
              ...(actions.keepOnTop
                ? [{ id: "keep-on-top", label: t("keepOnTop"), type: "checkbox" as const, ...actions.keepOnTop.state(), click: () => actions.keepOnTop?.toggle() }]
                : []),
              { type: "separator" as const },
              { role: "front" as const, label: t("menuBringAllToFront") },
            ]
          : []),
      ],
    },
  );
  // Help last on every platform (#5631): where a person finds what to attach to a bug report after a crash.
  const help: MenuItemConstructorOptions[] = [
    ...(actions.showLogs ? [{ label: t("showLogs"), click: actions.showLogs }] : []),
    ...(actions.showCrashReports ? [{ label: t("showCrashReports"), click: actions.showCrashReports }] : []),
    ...(actions.copyDiagnostics ? [{ label: t("copyDiagnostics"), click: actions.copyDiagnostics }] : []),
  ];
  if (help.length > 0) template.push({ role: "help", label: t("help"), submenu: help });
  return template;
}

export function isDevToolsCloseChord(
  input: Pick<Electron.Input, "type" | "key" | "code" | "meta" | "control" | "alt" | "shift">,
  platform: NodeJS.Platform,
): boolean {
  if (input.type !== "keyDown" || input.alt || input.shift) return false;
  const mod = platform === "darwin" ? input.meta && !input.control : input.control && !input.meta;
  if (!mod) return false;
  return input.key.toLowerCase() === "w" || input.code === "KeyW";
}

const boundDevToolsWebContents = new WeakSet<object>();

/** Closes DevTools on Cmd/Ctrl+W only while DevTools itself has focus, keeping renderer Cmd/Ctrl+W intact. */
export function attachDevToolsCloseShortcut(
  contents: {
    on(event: "devtools-opened", listener: () => void): unknown;
    isDestroyed(): boolean;
    closeDevTools(): void;
    readonly devToolsWebContents?: {
      on(event: "before-input-event", listener: (event: Electron.Event, input: Electron.Input) => void): unknown;
      isDestroyed(): boolean;
    } | null;
  },
  platform: NodeJS.Platform = process.platform,
): void {
  contents.on("devtools-opened", () => {
    const devTools = contents.devToolsWebContents;
    if (!devTools || devTools.isDestroyed() || boundDevToolsWebContents.has(devTools)) return;
    boundDevToolsWebContents.add(devTools);
    devTools.on("before-input-event", (event, input) => {
      if (!isDevToolsCloseChord(input, platform)) return;
      event.preventDefault();
      if (!contents.isDestroyed()) contents.closeDevTools();
    });
  });
}

export function configureApplicationMenu(actions: DesktopApplicationMenuActions): void {
  Menu.setApplicationMenu(Menu.buildFromTemplate(buildApplicationMenuTemplate(actions)));
  // Rebuilding the application menu (e.g. on language change) can surface native Win32/GTK menu bars.
  if (actions.platform !== "darwin" && typeof BrowserWindow?.getAllWindows === "function") {
    for (const win of BrowserWindow.getAllWindows()) {
      if (win.isDestroyed()) continue;
      win.setAutoHideMenuBar(true);
      win.setMenuBarVisibility(false);
    }
  }
}
