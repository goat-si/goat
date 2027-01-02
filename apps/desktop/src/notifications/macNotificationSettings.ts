// UNUserNotificationCenter reports the calling process's settings. Read them in main without prompting.
import { nativeAddon, type NativeAddonDeps } from "../app/nativeAddon.ts";

export interface MacNotificationReading {
  readonly authorization: number;
  readonly alert: number;
  readonly alertStyle: number;
  /** Whether a Focus is on; null when macOS has not let GOAT read it (GOAT does not ask for that). */
  readonly focused: boolean | null;
}
export type ReadMacNotifications = () => Promise<MacNotificationReading | null>;

export interface MacNotificationReaderDeps extends NativeAddonDeps {
  readonly timeoutMs?: number;
}

const READ_TIMEOUT_MS = 5_000;

function parseReading(raw: unknown): MacNotificationReading | null {
  if (typeof raw !== "object" || raw === null) return null;
  const { read, authorization, alert, alertStyle, focused } = raw as Record<string, unknown>;
  if (read !== true) return null;
  if (typeof authorization !== "number" || typeof alert !== "number" || typeof alertStyle !== "number") return null;
  if (![authorization, alert, alertStyle].every(Number.isInteger)) return null;
  return { authorization, alert, alertStyle, focused: typeof focused === "boolean" ? focused : null };
}

export function createMacNotificationReader(d: MacNotificationReaderDeps): ReadMacNotifications {
  let addon: unknown;
  return async () => {
    if (!d.isPackaged) return null;
    let timer: ReturnType<typeof setTimeout> | undefined;
    try {
      addon ??= nativeAddon(d, "notification-status");
      const { read } = addon as { read?: unknown };
      if (typeof read !== "function") return null;
      const late = new Promise<null>((resolve) => {
        timer = setTimeout(() => resolve(null), d.timeoutMs ?? READ_TIMEOUT_MS);
      });
      return parseReading(await Promise.race([read() as Promise<unknown>, late]));
    } catch {
      return null;
    } finally {
      clearTimeout(timer);
    }
  };
}
