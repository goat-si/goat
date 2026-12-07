// Instance-scoped Cursor OAuth credential store (owner-only dir / owner-only atomic file:
// 0700 / 0600 on POSIX, the owner-only ACL on Windows).
// Ported from GOAT v1 packages/provider-cursor/src/server/credentialStore.ts:11-113.

import { randomUUID } from "node:crypto";
import { lstat, mkdir, open, readFile, rename, unlink } from "node:fs/promises";
import { dirname } from "node:path";
import type { SdkCredentialStore, StoredSdkCredentials } from "@cursor/sdk";

import { type OwnerOnlyKind, restrictToOwner } from "../../ownerOnlyAcl.ts";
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
 * Enforces owner-only permissions (0700 directory, 0600 atomic file write) on POSIX and the
 * owner-only ACL on Windows, where a mode secures nothing (R-FP-5). The empty temp file is made
 * owner-only before the credential is written into it; a failure there aborts the save.
 */
export class FileCursorCredentialStore implements SdkCredentialStore {
  readonly path: string;
  private readonly restrict: (target: string, kind: OwnerOnlyKind) => Promise<void>;

  constructor(
    filePath: string,
    restrict: (target: string, kind: OwnerOnlyKind) => Promise<void> = restrictToOwner,
  ) {
    this.path = filePath;
    this.restrict = restrict;
  }

  async load(): Promise<StoredCursorCredentials | undefined> {
    // A credential saved before owner-only ACLs on Windows (R-FP-5) is made this account's alone
    // before it is read; one that cannot be is not used (sign in again).
    try {
      await lstat(this.path);
      await this.restrict(dirname(this.path), "dir");
      await this.restrict(this.path, "file");
    } catch {
      return undefined;
    }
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
      await this.restrict(dir, "dir");
      // The temp is created exclusively and stays open: once the name reads back owner-only and
      // still names this very file, the credential goes through this handle, never a reopen.
      const handle = await open(tmpPath, "wx", 0o600);
      try {
        await this.restrict(tmpPath, "file");
        const [held, named] = await Promise.all([
          handle.stat({ bigint: true }),
          lstat(tmpPath, { bigint: true }),
        ]);
        if (named.isSymbolicLink() || held.ino !== named.ino) {
          throw new Error("The temp credential file changed while it was being secured.");
        }
        await handle.writeFile(encoded, { encoding: "utf8" });
        await handle.sync();
      } finally {
        await handle.close();
      }
      await rename(tmpPath, this.path);
      await this.restrict(this.path, "file");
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
