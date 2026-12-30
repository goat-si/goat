// Appearance recovery on Desktop (Layers 3 and 4): the `--safe-mode` launch flag and the crashed-renderer fallback
// both load the app with `?safeAppearance=1`, which theme-boot.js reads before any custom style loads.

export const SAFE_MODE_FLAG = "--safe-mode";
export const SAFE_APPEARANCE_PARAM = "safeAppearance";

export function isSafeModeLaunch(argv: ReadonlyArray<string>): boolean {
  return argv.includes(SAFE_MODE_FLAG);
}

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

// A crashed renderer cannot handle the reset action. Safe mode offers it again after reload.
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
