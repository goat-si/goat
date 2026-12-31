// Copies a password for 30 seconds. Clipboard histories are asked to skip it, and the clipboard is emptied only while it
// still holds that password.
import { createHash } from "node:crypto";
import { electronOsClipboardMime, MACOS_STEALTH_PASTEBOARD_MARKERS } from "../voice/stealthPasteboard.ts";

const CLEAR_AFTER_MS = 30_000;
const ANSWER_WITHIN_MS = 5_000;
const LATE = Symbol("late");
/** What clipboard histories of each system look for: nspasteboard.org, Windows clipboard history and KDE Klipper. */
const HISTORY_MARKERS: Readonly<Record<string, readonly string[]>> = {
  darwin: MACOS_STEALTH_PASTEBOARD_MARKERS,
  win32: ["ExcludeClipboardContentFromMonitorProcessing"],
  linux: ["x-kde-passwordManagerHint"],
};

export interface SensitiveClipboardPorts {
  readonly platform: string;
  readonly clipboard: Pick<Electron.Clipboard, "write" | "readText" | "clear">;
  readonly createItem: (items: Record<string, string | Blob>) => Electron.ClipboardItem;
  readonly setTimeout: (callback: () => void, delayMs: number) => unknown;
  readonly clearTimeout: (handle: unknown) => void;
}

const digestOf = (value: string | Buffer): string => createHash("sha256").update(value).digest("hex");

export const createSensitiveClipboard = (ports: SensitiveClipboardPorts) => {
  interface Copied { readonly digest: string; readonly timer: unknown }
  let copied: Copied | null = null;
  let last: Promise<unknown> = Promise.resolve();
  /** One at a time, so a quit clears a copy that is still being written and a clear never takes a newer copy. */
  const inOrder = <A>(run: () => Promise<A>): Promise<A> => {
    const done = last.then(run);
    last = done.catch(() => undefined);
    return done;
  };
  /** A system call that hangs must not hold back the clear that follows. */
  const inTime = <A>(call: Promise<A>): Promise<A | typeof LATE> => new Promise((resolve, reject) => {
    const timer = ports.setTimeout(() => resolve(LATE), ANSWER_WITHIN_MS);
    void call.finally(() => ports.clearTimeout(timer)).then(resolve, reject);
  });
  const clearIfHolds = async (digest: string): Promise<void> => {
    // Unreadable counts as unchanged: leaving the password there is the worse mistake.
    const current = await inTime(ports.clipboard.readText()).catch(() => LATE);
    if (typeof current !== "string" || digestOf(current) === digest) ports.clipboard.clear();
  };
  const clearNow = async (): Promise<void> => {
    const due = copied;
    if (!due) return;
    copied = null;
    ports.clearTimeout(due.timer);
    await clearIfHolds(due.digest);
  };
  return {
    clear: () => inOrder(clearNow),
    copy: (password: Buffer): Promise<boolean> => inOrder(async () => {
      const marker = new Blob(["secret"], { type: "application/octet-stream" });
      const markers = (HISTORY_MARKERS[ports.platform] ?? []).map((name) => [electronOsClipboardMime(name), marker] as const);
      const digest = digestOf(password);
      let written: unknown;
      try {
        const write = ports.clipboard.write([ports.createItem({ "text/plain": password.toString("utf8"), ...Object.fromEntries(markers) })]);
        written = await inTime(write);
        // It may land after its clear, or over a newer copy. Then nothing else would clear it.
        if (written === LATE) void write.then(() => inOrder(async () => { if (copied?.digest !== digest) await clearIfHolds(digest); })).catch(() => undefined);
      } catch {
        return false;
      }
      if (copied) ports.clearTimeout(copied.timer);
      const now: Copied = { digest, timer: ports.setTimeout(() => void inOrder(async () => { if (copied === now) await clearNow(); }), CLEAR_AFTER_MS) };
      copied = now;
      return written !== LATE;
    }),
  };
};
