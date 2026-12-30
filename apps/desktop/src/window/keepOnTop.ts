// Keep on Top is per window and never saved. Wayland does not support it.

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
