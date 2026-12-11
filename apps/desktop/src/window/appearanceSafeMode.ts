// Appearance recovery on Desktop (Layers 3 and 4): the `--safe-mode` launch flag and the crashed-renderer fallback
// both load the app with `?safeAppearance=1`, which theme-boot.js reads before any custom style loads.

export const SAFE_MODE_FLAG = "--safe-mode";
export const SAFE_APPEARANCE_PARAM = "safeAppearance";

/** True when the app was launched with `--safe-mode`. */
export function isSafeModeLaunch(argv: ReadonlyArray<string>): boolean {
  return argv.includes(SAFE_MODE_FLAG);
}

/** `url` with `safeAppearance=1`; an unparseable url is returned unchanged. */
export function withSafeAppearance(url: string): string {
  try {
    const parsed = new URL(url);
    parsed.searchParams.set(SAFE_APPEARANCE_PARAM, "1");
    return parsed.toString();
  } catch {
    return url;
  }
}

export interface ResetAppearanceContents {
  isDestroyed(): boolean;
  isCrashed(): boolean;
  getURL(): string;
  send(channel: string, action: string): void;
  loadURL(url: string): Promise<unknown>;
}

/**
 * View > Reset Appearance to Default. A live page runs the reset itself (menu action `reset-appearance`); a crashed
 * one is reloaded in safe mode, where it starts with the default look and offers the reset.
 */
export function resetAppearanceFromMenu(
  contents: ResetAppearanceContents | undefined,
  menuActionChannel: string,
  fallbackUrl: string,
): "sent" | "safe-reload" | "no-window" {
  if (!contents || contents.isDestroyed()) return "no-window";
  if (contents.isCrashed()) {
    void contents.loadURL(withSafeAppearance(contents.getURL() || fallbackUrl)).catch(() => undefined);
    return "safe-reload";
  }
  contents.send(menuActionChannel, "reset-appearance");
  return "sent";
}
