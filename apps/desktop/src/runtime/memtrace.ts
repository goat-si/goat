/**
 * Opt-in desktop main-process `GOAT2_MEMTRACE` telemetry.
 *
 * Invariants:
 * - Strict zero overhead when `GOAT2_MEMTRACE` is unset or not `1`/`true`/`on`: no timer, no
 *   `process.memoryUsage()` read, and no file created.
 * - Writes to a distinct file `<dataDir>/memtrace-desktop.ndjson` so it never collides with the
 *   Rust host's `<dataDir>/memtrace.ndjson`.
 * - Symlink/hardlink-safe (`O_NOFOLLOW` where available + `lstat`/`fstat` regular file & `nlink === 1`),
 *   mode `0o600`, 1 MiB rotation, strictly redacted structured labels/details.
 * - Adaptive timer cadence (`5s -> 15s -> 30s -> 60s`) when RSS is quietly below threshold.
 */

import * as fs from "node:fs";
import { join } from "node:path";

export const DESKTOP_MEMTRACE_ENV = "GOAT2_MEMTRACE";
export const DESKTOP_MEMTRACE_FILE = "memtrace-desktop.ndjson";
export const DESKTOP_MEMTRACE_THRESHOLD_BYTES = 1024 * 1024 * 1024;
const DESKTOP_MEMTRACE_MAX_BYTES = 1024 * 1024;
const MAX_FIELD_CHARS = 200;
const POLL_MIN_MS = 5_000;
const POLL_MAX_MS = 60_000;

const SECRET_PATTERNS: readonly RegExp[] = [
  /\bBearer\s+[A-Za-z0-9._~+/-]{8,}\b/gi,
  /\b(?:sk|pk|ghp|gho|ghu|ghs|ghr|xoxb|xoxp|xoxa|xoxr|AIza)[-_A-Za-z0-9]{10,}\b/g,
  /\b(?:token|secret|password|passwd|api[_-]?key|authorization)\s*[:=]\s*[^\s,;]{4,}/gi,
];

export function desktopMemtraceEnabled(env: NodeJS.ProcessEnv = process.env): boolean {
  const raw = env[DESKTOP_MEMTRACE_ENV];
  return raw === "1" || raw === "true" || raw === "on";
}

export function redactMemtraceField(input: string): string {
  let text = input;
  for (const pattern of SECRET_PATTERNS) {
    text = text.replace(pattern, "[REDACTED]");
  }
  const cleaned = text.replace(/[\x00-\x1f\x7f]/g, " ");
  return cleaned.length <= MAX_FIELD_CHARS ? cleaned : cleaned.slice(0, MAX_FIELD_CHARS);
}

export function nextDesktopMemtracePollMs(rssBytes: number, currentMs: number): number {
  const near = Math.floor((DESKTOP_MEMTRACE_THRESHOLD_BYTES * 3) / 4);
  if (rssBytes >= near) return POLL_MIN_MS;
  if (currentMs <= 5_000) return 15_000;
  if (currentMs <= 15_000) return 30_000;
  return POLL_MAX_MS;
}

export interface DesktopMemtraceController {
  readonly enabled: boolean;
  recordEvent(label: string, detail?: string): boolean;
  dispose(): void;
}

export interface DesktopMemtraceOptions {
  readonly enabled: boolean;
  readonly dataDir: string;
  readonly readMemory?: () => { readonly rss: number; readonly heapUsed: number };
  readonly now?: () => number;
  readonly schedule?: boolean;
}

function appendPrivateNdjson(dir: string, line: string): boolean {
  try {
    fs.mkdirSync(dir, { recursive: true });
    const filePath = join(dir, DESKTOP_MEMTRACE_FILE);
    const backupPath = join(dir, `${DESKTOP_MEMTRACE_FILE}.1`);

    try {
      const st = fs.lstatSync(filePath);
      if (st.isSymbolicLink() || !st.isFile() || st.nlink > 1) return false;
      if (st.size >= DESKTOP_MEMTRACE_MAX_BYTES) {
        try {
          const bst = fs.lstatSync(backupPath);
          if (bst.isSymbolicLink() || bst.isDirectory()) return false;
        } catch {
          // backup does not exist yet
        }
        fs.renameSync(filePath, backupPath);
      }
    } catch {
      // file does not exist yet
    }

    const noFollow = typeof fs.constants.O_NOFOLLOW === "number" ? fs.constants.O_NOFOLLOW : 0;
    const nonBlock = typeof fs.constants.O_NONBLOCK === "number" ? fs.constants.O_NONBLOCK : 0;
    const flags = fs.constants.O_CREAT | fs.constants.O_APPEND | fs.constants.O_WRONLY | noFollow | nonBlock;
    const fd = fs.openSync(filePath, flags, 0o600);
    try {
      const fstat = fs.fstatSync(fd);
      if (!fstat.isFile() || fstat.nlink > 1) return false;
      if (process.platform !== "win32") {
        fs.fchmodSync(fd, 0o600);
      }
      fs.writeSync(fd, line, undefined, "utf8");
      return true;
    } finally {
      fs.closeSync(fd);
    }
  } catch {
    return false;
  }
}

export function createDesktopMemtrace(options: DesktopMemtraceOptions): DesktopMemtraceController {
  if (!options.enabled) {
    return {
      enabled: false,
      recordEvent: () => false,
      dispose: () => undefined,
    };
  }

  const readMemory = options.readMemory ?? (() => {
    const m = process.memoryUsage();
    return { rss: m.rss, heapUsed: m.heapUsed };
  });
  const now = options.now ?? (() => Date.now());
  let disposed = false;
  let timer: ReturnType<typeof setTimeout> | null = null;
  let pollMs = POLL_MIN_MS;
  let wasOver = false;
  let lastWriteAt = 0;

  const samplePeriodic = (): void => {
    if (disposed) return;
    const mem = readMemory();
    const ts = now();
    const over = mem.rss >= DESKTOP_MEMTRACE_THRESHOLD_BYTES;
    const shouldWrite = over !== wasOver || (over && ts - lastWriteAt >= 60_000);
    wasOver = over;
    if (shouldWrite) {
      lastWriteAt = ts;
      appendPrivateNdjson(
        options.dataDir,
        `${JSON.stringify({ t: ts, rss: mem.rss, heapUsed: mem.heapUsed })}\n`,
      );
    }
    pollMs = nextDesktopMemtracePollMs(mem.rss, pollMs);
    if (!disposed && options.schedule !== false) {
      timer = setTimeout(samplePeriodic, pollMs);
      if (typeof timer.unref === "function") timer.unref();
    }
  };

  if (options.schedule !== false) {
    timer = setTimeout(samplePeriodic, pollMs);
    if (typeof timer.unref === "function") timer.unref();
  }

  return {
    enabled: true,
    recordEvent(label: string, detail?: string): boolean {
      if (disposed) return false;
      const mem = readMemory();
      const ts = now();
      const entry: Record<string, unknown> = {
        t: ts,
        rss: mem.rss,
        heapUsed: mem.heapUsed,
        event: redactMemtraceField(label),
      };
      if (detail !== undefined) {
        entry.detail = redactMemtraceField(detail);
      }
      return appendPrivateNdjson(options.dataDir, `${JSON.stringify(entry)}\n`);
    },
    dispose() {
      disposed = true;
      if (timer !== null) {
        clearTimeout(timer);
        timer = null;
      }
    },
  };
}
