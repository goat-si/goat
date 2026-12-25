// What macOS says about this app's notifications. UNUserNotificationCenter answers for the process that asks, so the question
// runs in the main process, through a small add-on built with the app (native/notification-status, scripts/build-dev-app.sh).
// It reads and never asks: a person who was never asked stays "never asked".
import { join } from "node:path";

export interface MacNotificationReading {
  /** UNAuthorizationStatus. */
  readonly authorization: number;
  /** UNNotificationSetting of alerts. */
  readonly alert: number;
  /** UNAlertStyle. */
  readonly alertStyle: number;
  /** Whether a Focus is on; null when macOS has not let GOAT read it (GOAT does not ask for that). */
  readonly focused: boolean | null;
}
export type ReadMacNotifications = () => Promise<MacNotificationReading | null>;

export interface MacNotificationReaderDeps {
  readonly isPackaged: boolean;
  readonly resourcesPath: string;
  readonly load?: (path: string) => unknown;
  readonly timeoutMs?: number;
}

const READ_TIMEOUT_MS = 5_000;

function loadAddon(path: string): unknown {
  const target: { exports: unknown } = { exports: {} };
  process.dlopen(target, path);
  return target.exports;
}

function parseReading(raw: unknown): MacNotificationReading | null {
  if (typeof raw !== "object" || raw === null) return null;
  const { read, authorization, alert, alertStyle, focused } = raw as Record<string, unknown>;
  if (read !== true) return null;
  if (typeof authorization !== "number" || typeof alert !== "number" || typeof alertStyle !== "number") return null;
  if (![authorization, alert, alertStyle].every(Number.isInteger)) return null;
  return { authorization, alert, alertStyle, focused: typeof focused === "boolean" ? focused : null };
}

/** Reads through the packaged add-on. null whenever macOS gave no answer: a dev run, a missing or refused add-on, no reply. */
export function createMacNotificationReader(d: MacNotificationReaderDeps): ReadMacNotifications {
  let addon: unknown;
  return async () => {
    if (!d.isPackaged) return null;
    let timer: ReturnType<typeof setTimeout> | undefined;
    try {
      addon ??= (d.load ?? loadAddon)(join(d.resourcesPath, "bin", "goat2-notification-status.node"));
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
