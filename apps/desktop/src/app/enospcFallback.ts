import { mkdirSync, renameSync, unlinkSync, writeFileSync } from "node:fs";
import { dirname } from "node:path";

const DISK_FULL_CODES: ReadonlySet<string> = new Set(["ENOSPC", "EDQUOT"]);
const LOG_COOLDOWN_MS = 60_000;
let lastLoggedAt = 0;

export function isDiskFullError(error: unknown): boolean {
  if (typeof error !== "object" || error === null) return false;
  const rec = error as { readonly code?: unknown; readonly message?: unknown };
  if (typeof rec.code === "string" && DISK_FULL_CODES.has(rec.code)) return true;
  if (typeof rec.message === "string") {
    return /\b(?:ENOSPC|EDQUOT)\b|no space left on device|disk full/i.test(rec.message);
  }
  return false;
}

export interface GracefulWriteFs {
  mkdirSync(path: string, options: { readonly recursive: true }): unknown;
  writeFileSync(path: string, data: string, encoding: "utf8"): void;
  renameSync(oldPath: string, newPath: string): void;
  unlinkSync(path: string): void;
}

const defaultFs: GracefulWriteFs = { mkdirSync, writeFileSync, renameSync, unlinkSync };

export interface GracefulWriteResult {
  readonly ok: boolean;
  readonly diskFull: boolean;
  readonly error?: unknown;
}

// Return disk-full errors to keep them out of Electron's event loop. Rethrow other failures.
export function writeFileAtomicGraceful(
  filePath: string,
  content: string,
  options?: {
    readonly fs?: GracefulWriteFs;
    readonly pid?: number;
    readonly onDiskFull?: (error: unknown) => void;
    readonly now?: () => number;
  },
): GracefulWriteResult {
  const fs = options?.fs ?? defaultFs;
  const pid = options?.pid ?? process.pid;
  const tempPath = `${filePath}.${String(pid)}.tmp`;
  try {
    fs.mkdirSync(dirname(filePath), { recursive: true });
    fs.writeFileSync(tempPath, content, "utf8");
    fs.renameSync(tempPath, filePath);
    return { ok: true, diskFull: false };
  } catch (error) {
    try {
      fs.unlinkSync(tempPath);
    } catch {
      // Best-effort cleanup so a full disk never leaves stale .tmp files behind.
    }
    if (isDiskFullError(error)) {
      const now = (options?.now ?? Date.now)();
      if (now - lastLoggedAt >= LOG_COOLDOWN_MS) {
        lastLoggedAt = now;
        options?.onDiskFull?.(error);
      }
      return { ok: false, diskFull: true, error };
    }
    throw error;
  }
}
