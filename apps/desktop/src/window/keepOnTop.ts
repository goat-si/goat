// "Keep on Top" for a thread window, so a conversation can float beside the app the person works in. Off for every new window,
// for the one window the person chose, and never saved. macOS has it in the Window menu; Windows and Linux hide the menu bar,
// so there it is in the thread window's own context menu (window/threadPopouts.ts). Wayland gives an app no way to do this.

/** The Window menu item's id (window/DesktopApplicationMenu.ts). */
export const KEEP_ON_TOP_MENU_ID = "keep-on-top";

export interface KeepOnTopState {
  readonly checked: boolean;
  readonly enabled: boolean;
}

export interface KeepOnTopWindow {
  isDestroyed(): boolean;
  isAlwaysOnTop(): boolean;
  setAlwaysOnTop(flag: boolean, level?: "floating"): void;
  on(event: "focus" | "blur" | "closed", listener: () => void): unknown;
}

export function createKeepOnTop<W extends KeepOnTopWindow>(deps: {
  /** The thread window in front; undefined while the main window or another app is. */
  readonly frontPopout: () => W | undefined;
  /** The item of the application menu in use now, which a language change builds again. */
  readonly menuItem: () => { checked: boolean; enabled: boolean } | null;
}) {
  const state = (): KeepOnTopState => {
    const win = deps.frontPopout();
    return win === undefined || win.isDestroyed() ? { checked: false, enabled: false } : { checked: win.isAlwaysOnTop(), enabled: true };
  };
  const refresh = (): void => {
    const item = deps.menuItem();
    if (item !== null) Object.assign(item, state());
  };
  return {
    state,
    toggle(win: W | undefined = deps.frontPopout()): void {
      if (win !== undefined && !win.isDestroyed()) win.setAlwaysOnTop(!win.isAlwaysOnTop(), "floating");
      refresh();
    },
    watch(win: W): void {
      win.on("focus", refresh);
      win.on("blur", refresh);
      win.on("closed", refresh);
    },
  };
}
