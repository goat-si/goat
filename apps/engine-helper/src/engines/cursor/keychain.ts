// macOS Keychain fallback for Cursor access token with caching, in-flight deduplication and timeout.
// Ported from GOAT v1 packages/provider-cursor/src/server/CursorKeychain.ts:1-102.

import { execFile } from "node:child_process";
import * as NodeModule from "node:module";

export const CURSOR_KEYCHAIN_CACHE_MS = 5 * 60_000;
export const CURSOR_KEYCHAIN_TIMEOUT_MS = 30_000;
const KEYCHAIN_SERVICE = "cursor-access-token";
const KEYCHAIN_ACCOUNT = "cursor-user";

const requireForKeyring = NodeModule.createRequire(import.meta.url);

export class CursorKeychainTimeoutError extends Error {
  constructor() {
    super("Timed out waiting for Keychain access.");
    this.name = "CursorKeychainTimeoutError";
  }
}

export class CursorKeychainReadError extends Error {
  constructor() {
    super("Cursor Keychain credentials could not be read.");
    this.name = "CursorKeychainReadError";
  }
}

export interface CursorKeychain {
  accessToken(): Promise<string | null>;
  clearCache(): void;
}

export interface CursorKeychainOptions {
  readonly read?: () => Promise<string | null>;
  readonly timeoutMs?: number;
  readonly cacheMs?: number;
  readonly timeoutCooldownMs?: number;
  readonly now?: () => number;
}

export type SecurityExecFile = (
  file: string,
  args: ReadonlyArray<string>,
  options: { encoding: "utf8"; maxBuffer: number; timeout: number; killSignal: NodeJS.Signals },
  callback: (error: Error | null, stdout: string) => void,
) => unknown;

/**
 * Invoke `/usr/bin/security find-generic-password` with a bounded timeout and SIGTERM cleanup so
 * a blocked macOS Keychain prompt never leaves a lingering `security` child process.
 */
export function readSecurityCliKeychain(
  timeoutMs: number = CURSOR_KEYCHAIN_TIMEOUT_MS,
  runExecFile: SecurityExecFile = (file, args, options, cb) =>
    execFile(file, args, options, (error, stdout) => cb(error, stdout)),
): Promise<string | null> {
  return new Promise<string | null>((resolve, reject) => {
    runExecFile(
      "/usr/bin/security",
      ["find-generic-password", "-s", KEYCHAIN_SERVICE, "-a", KEYCHAIN_ACCOUNT, "-w"],
      { encoding: "utf8", maxBuffer: 64 * 1024, timeout: timeoutMs, killSignal: "SIGTERM" },
      (error, stdout) => {
        if (error) {
          if (Reflect.get(error, "killed") === true) {
            reject(new CursorKeychainTimeoutError());
            return;
          }
          // errSecItemNotFound (44): no Cursor Keychain entry exists on this machine.
          const exitCode = Reflect.get(error, "code");
          if (exitCode === 44 || exitCode === "44") {
            resolve(null);
            return;
          }
          reject(new CursorKeychainReadError());
          return;
        }
        const trimmed = stdout.trim();
        resolve(trimmed ? trimmed : null);
      },
    );
  });
}

/**
 * Reads `cursor-access-token` / `cursor-user` from macOS Keychain.
 * Tries `@napi-rs/keyring` when available (v1 CursorKeychain.ts:48-56), then falls back to
 * `/usr/bin/security find-generic-password`. Never includes token bytes or stderr in errors.
 */
export async function readMacOsCursorKeychain(
  timeoutMs: number = CURSOR_KEYCHAIN_TIMEOUT_MS,
): Promise<string | null> {
  if (process.platform !== "darwin") return null;

  try {
    const keyring = requireForKeyring("@napi-rs/keyring") as {
      AsyncEntry: new (service: string, account: string) => { getPassword(): Promise<string | null | undefined> };
    };
    const password = await new keyring.AsyncEntry(KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT).getPassword();
    const trimmed = password?.trim();
    return trimmed ? trimmed : null;
  } catch (error) {
    const code = typeof error === "object" && error !== null ? Reflect.get(error, "code") : undefined;
    if (code !== "MODULE_NOT_FOUND" && code !== "ERR_MODULE_NOT_FOUND") {
      throw new CursorKeychainReadError();
    }
  }

  return readSecurityCliKeychain(timeoutMs);
}

/**
 * Cached, deduplicated Keychain reader (v1 CursorKeychain.ts:58-100).
 * Remote clients cannot answer macOS prompts, so reads time out while retaining the in-flight
 * promise for reuse instead of piling up overlapping prompts.
 */
export function createCursorKeychain(options: CursorKeychainOptions = {}): CursorKeychain {
  const timeoutMs = options.timeoutMs ?? CURSOR_KEYCHAIN_TIMEOUT_MS;
  const read = options.read ?? (() => readMacOsCursorKeychain(timeoutMs));
  const cacheMs = options.cacheMs ?? CURSOR_KEYCHAIN_CACHE_MS;
  const timeoutCooldownMs = options.timeoutCooldownMs ?? CURSOR_KEYCHAIN_CACHE_MS;
  const now = options.now ?? (() => Date.now());

  let cached: { readonly token: string; readonly untilMs: number } | null = null;
  let timedOutUntilMs = 0;
  let pending: Promise<string | null> | null = null;

  const startRead = (): Promise<string | null> => {
    if (pending !== null) return pending;
    let rawRead: Promise<string | null>;
    try {
      rawRead = Promise.resolve(read());
    } catch (error) {
      rawRead = Promise.reject(error);
    }
    const inflight = rawRead
      .then(
        (raw) => {
          timedOutUntilMs = 0;
          const token = raw?.trim() || null;
          cached = token ? { token, untilMs: now() + cacheMs } : null;
          return token;
        },
        (error) => {
          if (error instanceof CursorKeychainTimeoutError) {
            timedOutUntilMs = now() + timeoutCooldownMs;
            throw error;
          }
          if (error instanceof CursorKeychainReadError) {
            throw error;
          }
          throw new CursorKeychainReadError();
        },
      )
      .finally(() => {
        if (pending === inflight) pending = null;
      });
    // Prevent an unhandled rejection if the caller timed out before inflight settled.
    inflight.catch(() => {});
    pending = inflight;
    return inflight;
  };

  return {
    async accessToken(): Promise<string | null> {
      const nowMs = now();
      if (cached !== null && cached.untilMs > nowMs) return cached.token;
      if (pending === null && timedOutUntilMs > nowMs) {
        throw new CursorKeychainTimeoutError();
      }
      const inflight = startRead();
      let timer: NodeJS.Timeout | undefined;
      try {
        return await Promise.race([
          inflight,
          new Promise<never>((_, reject) => {
            timer = setTimeout(() => reject(new CursorKeychainTimeoutError()), timeoutMs);
            timer.unref();
          }),
        ]);
      } finally {
        if (timer !== undefined) clearTimeout(timer);
      }
    },
    clearCache(): void {
      cached = null;
      timedOutUntilMs = 0;
    },
  };
}
