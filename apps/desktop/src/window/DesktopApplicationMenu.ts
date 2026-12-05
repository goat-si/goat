import { desktopText, type DesktopTranslator } from "../i18n/desktopText.ts";
// Lifted from GOAT v1 apps/desktop/src/window/DesktopApplicationMenu.ts (adapted): same template,
// order, labels and accelerators, without the items whose features GOAT 2 does not have yet
// (Check for Updates, Settings..., Paste as Text, "Let GOAT Use a Browser Tab…"). v1's
// "Server recovery..." is "Start Host" (leaves the host's crash-loop pause) and "Restart Host…"
// (asks first, then ends the running host and starts a fresh one) here.
import { Menu, webContents, type MenuItemConstructorOptions } from "electron";

export type MainWindowZoomDirection = "in" | "out" | "reset";
export type MainWindowContentsCommand = "reload" | "forceReload" | "toggleDevTools";

export interface DesktopApplicationMenuActions {
  readonly displayName: string;
  readonly platform: NodeJS.Platform;
  readonly startHost: () => void;
  readonly restartHost: () => void;
  readonly checkForUpdates?: () => void;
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
        { type: "separator" },
        { role: "services" },
        { type: "separator" },
        { role: "hide", label: t("hide", { name: displayName }) },
        { role: "hideOthers" },
        { role: "unhide" },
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
        ...(platform !== "darwin" && actions.checkForUpdates
          ? [{ label: t("checkUpdates"), click: actions.checkForUpdates }]
          : []),
        {
          label: t("closeDevTools"),
          accelerator: "CmdOrCtrl+W",
          visible: false,
          click: () => {
            webContents
              .getAllWebContents()
              .find((contents) => !contents.isDestroyed() && contents.isDevToolsFocused())
              ?.closeDevTools();
          },
        },
        // Cmd/Ctrl+W belongs to the renderer's tab close; it must never close the window.
        platform === "darwin"
          ? { label: t("closeWindow"), click: (_item, window) => window?.close() }
          : { role: "quit" },
      ],
    },
    {
      label: t("edit"),
      submenu: [
        { role: "undo" },
        { role: "redo" },
        { type: "separator" },
        { role: "cut" },
        { role: "copy" },
        { role: "paste" },
        { role: "delete" },
        { type: "separator" },
        { role: "selectAll" },
        ...(platform === "darwin"
          ? [
              { type: "separator" as const },
              {
                label: t("speech"),
                submenu: [{ role: "startSpeaking" as const }, { role: "stopSpeaking" as const }],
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
        ...(platform === "darwin"
          ? [
              {
                label: t("zoomIn"),
                accelerator: "CmdOrCtrl+Shift+=",
                visible: false,
                click: zoomClick("in"),
              },
            ]
          : []),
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
        { role: "togglefullscreen" },
      ],
    },
    {
      // Electron's default Window submenu adds a Ctrl+W close role off macOS.
      role: "windowMenu",
      label: t("windowMenu"),
      submenu: [
        { role: "minimize" },
        { role: "zoom" },
        ...(platform === "darwin" ? [{ type: "separator" as const }, { role: "front" as const }] : []),
      ],
    },
  );
  return template;
}

export function configureApplicationMenu(actions: DesktopApplicationMenuActions): void {
  Menu.setApplicationMenu(Menu.buildFromTemplate(buildApplicationMenuTemplate(actions)));
}
