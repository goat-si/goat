// Instance-scoped Cursor OAuth credential store (0700 dir / 0600 atomic file).
// Ported from GOAT v1 packages/provider-cursor/src/server/credentialStore.ts:11-113.

import { randomUUID } from "node:crypto";
import { chmod, mkdir, readFile, rename, unlink, writeFile } from "node:fs/promises";
import { dirname } from "node:path";
import type { SdkCredentialStore, StoredSdkCredentials } from "@cursor/sdk";

import { sameCursorBackend } from "./backend.ts";

export type StoredCursorCredentials = StoredSdkCredentials;

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/** Validate an untrusted parsed JSON value; returns undefined when foreign-shaped or incomplete. */
export function parseStoredCursorCredentials(value: unknown): StoredCursorCredentials | undefined {
  if (!isRecord(value)) return undefined;
  if (value.version !== 1) return undefined;
  if (typeof value.backendUrl !== "string" || !value.backendUrl.trim()) return undefined;
  if (typeof value.apiKey !== "string" || !value.apiKey.trim()) return undefined;
  if (typeof value.createdAtMs !== "number" || !Number.isFinite(value.createdAtMs)) return undefined;
  if (
    value.apiKeyExpiresAtMs !== undefined &&
    (typeof value.apiKeyExpiresAtMs !== "number" || !Number.isFinite(value.apiKeyExpiresAtMs))
  ) {
    return undefined;
  }
  if (value.email !== undefined && typeof value.email !== "string") return undefined;

  return {
    version: 1,
    backendUrl: value.backendUrl,
    apiKey: value.apiKey,
    createdAtMs: value.createdAtMs,
    ...(value.apiKeyExpiresAtMs === undefined ? {} : { apiKeyExpiresAtMs: value.apiKeyExpiresAtMs }),
    ...(value.email === undefined ? {} : { email: value.email }),
  };
}

/** Strip undefined optional fields (v1 credentialStore.ts:71-78) and serialize safely. */
export function encodeStoredCursorCredentials(credentials: StoredCursorCredentials): string {
  const { email, apiKeyExpiresAtMs, ...requiredFields } = credentials;
  const normalized = parseStoredCursorCredentials({
    ...requiredFields,
    ...(email === undefined ? {} : { email }),
    ...(apiKeyExpiresAtMs === undefined ? {} : { apiKeyExpiresAtMs }),
  });
  if (!normalized) {
    throw new Error("Cursor returned an unsupported credential format.");
  }
  return JSON.stringify(normalized);
}

/** In-memory credential store so a cancelled login never persists to disk (v1 auth.ts:238-249). */
export class InMemoryCursorCredentialStore implements SdkCredentialStore {
  private credentials: StoredCursorCredentials | undefined;

  async load(): Promise<StoredCursorCredentials | undefined> {
    return this.credentials;
  }

  async save(credentials: StoredCursorCredentials): Promise<void> {
    const parsed = parseStoredCursorCredentials(credentials);
    if (!parsed) throw new Error("Cursor returned an unsupported credential format.");
    this.credentials = parsed;
  }

  async clear(): Promise<void> {
    this.credentials = undefined;
  }
}

/**
 * Private JSON file store for one provider instance's Cursor OAuth credential.
 * Enforces owner-only permissions (0700 directory, 0600 atomic file write) on POSIX.
 */
export class FileCursorCredentialStore implements SdkCredentialStore {
  readonly path: string;

  constructor(filePath: string) {
    this.path = filePath;
  }

  async load(): Promise<StoredCursorCredentials | undefined> {
    let raw: string;
    try {
      raw = await readFile(this.path, "utf8");
    } catch (error) {
      if (isNodeError(error, "ENOENT")) return undefined;
      return undefined;
    }
    try {
      return parseStoredCursorCredentials(JSON.parse(raw));
    } catch {
      return undefined;
    }
  }

  async save(credentials: StoredCursorCredentials): Promise<void> {
    const encoded = encodeStoredCursorCredentials(credentials);
    const dir = dirname(this.path);
    const tmpPath = `${this.path}.tmp-${process.pid}-${randomUUID()}`;
    try {
      await mkdir(dir, { recursive: true, mode: 0o700 });
      await tightenPermissions(dir, 0o700);
      await writeFile(tmpPath, encoded, { encoding: "utf8", mode: 0o600 });
      await tightenPermissions(tmpPath, 0o600);
      await rename(tmpPath, this.path);
      await tightenPermissions(this.path, 0o600);
    } catch {
      await unlink(tmpPath).catch(() => {});
      throw new Error("Could not save the Cursor sign-in. Try again.");
    }
  }

  async clear(): Promise<void> {
    try {
      await unlink(this.path);
    } catch (error) {
      if (!isNodeError(error, "ENOENT")) {
        throw new Error("Could not clear the Cursor sign-in. Try again.");
      }
    }
  }
}

/**
 * Read a stored credential only if it belongs to `backendUrl` and has not expired
 * (v1 auth.ts:132-139).
 */
export async function readValidStoredCursorCredentials(
  store: SdkCredentialStore,
  backendUrl: string | undefined,
  nowMs: number = Date.now(),
): Promise<StoredCursorCredentials | undefined> {
  const credentials = await store.load();
  if (!credentials) return undefined;
  if (!sameCursorBackend(credentials.backendUrl, backendUrl)) return undefined;
  if (credentials.apiKeyExpiresAtMs !== undefined && credentials.apiKeyExpiresAtMs <= nowMs) {
    return undefined;
  }
  const key = credentials.apiKey.trim();
  if (!key) return undefined;
  return { ...credentials, apiKey: key };
}

function isNodeError(error: unknown, code: string): boolean {
  return typeof error === "object" && error !== null && Reflect.get(error, "code") === code;
}

async function tightenPermissions(target: string, mode: number): Promise<void> {
  if (process.platform === "win32") return;
  try {
    await chmod(target, mode);
  } catch {
    // Best-effort permission tightening on filesystems that support POSIX modes.
  }
}
