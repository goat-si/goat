// OpenCode Go legacy usage limits reader (v1 probe + v2 404/405/text/html fallback).
// Ported from GOAT v1 packages/provider-opencode/src/server/usageLimits.ts:1-162 (@916b5ccc1b2).

import { readFile } from "node:fs/promises";
import { homedir } from "node:os";
import { join, resolve } from "node:path";
import { DatabaseSync } from "node:sqlite";
import type { ProviderUsageSnapshot, ProviderUsageWindow } from "@goat2/contracts-rs";

export const OPENCODE_GO_USAGE_URL = "https://opencode.ai/zen/go/v1/usage";
export const OPENCODE_USAGE_TIMEOUT_MS = 5_000;
const MAX_USAGE_BODY_BYTES = 1 * 1024 * 1024;
const CONSOLE_SERVER_URL = "https://opencode.ai/console";

export type OpenCodeUsageOutcome =
  | { readonly kind: "snapshot"; readonly usage: ProviderUsageSnapshot }
  | { readonly kind: "clear" };

export interface ReadOpenCodeGoUsageOptions {
  readonly providerInstanceId: string;
  readonly checkedAt: string;
  readonly enabled?: boolean;
  readonly serverUrl?: string;
  readonly environment?: NodeJS.ProcessEnv;
  readonly homeDir?: string;
  readonly usageUrl?: string;
  readonly fetchFn?: typeof globalThis.fetch;
  readonly readFileFn?: (filePath: string) => Promise<string>;
  readonly timeoutMs?: number;
}

function clampPercent(value: number): number {
  return Number.isFinite(value) ? Math.max(0, Math.min(100, value)) : 0;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function parseIsoTime(value: unknown): string | undefined {
  if (typeof value !== "string") return undefined;
  const ms = Date.parse(value);
  return Number.isFinite(ms) ? new Date(ms).toISOString() : undefined;
}

function unavailableSnapshot(providerInstanceId: string, checkedAt: string): OpenCodeUsageOutcome {
  return {
    kind: "snapshot",
    usage: {
      providerInstanceId,
      checkedAt,
      windows: [],
      status: "unavailable",
    },
  };
}

/**
 * Read active API key from OpenCode 2's SQLite credential table.
 * Ported from GOAT v1 `readStoredApiKey` (usageLimits.ts:44-69).
 */
export function readStoredOpenCodeApiKey(
  databasePath: string,
  integrationId: "opencode" | "opencode-go",
): string | undefined {
  let database: DatabaseSync | undefined;
  try {
    database = new DatabaseSync(databasePath, { readOnly: true });
    database.exec("PRAGMA busy_timeout = 100");
    const row = database
      .prepare(
        `SELECT value FROM credential
         WHERE integration_id = ? AND active IS NOT 0
         ORDER BY active DESC, time_created DESC, id DESC LIMIT 1`,
      )
      .get(integrationId) as { value?: unknown } | undefined;
    if (typeof row?.value !== "string") return undefined;
    const parsed: unknown = JSON.parse(row.value);
    if (!isRecord(parsed) || parsed.type !== "key" || typeof parsed.key !== "string") {
      return undefined;
    }
    const metadata = parsed.metadata;
    if (isRecord(metadata) && typeof metadata.server === "string") {
      const url = new URL(metadata.server);
      const normalized = `${url.origin}${url.pathname.replace(/\/+$/, "")}`;
      if (normalized !== CONSOLE_SERVER_URL) return undefined;
    }
    const trimmed = parsed.key.trim();
    return trimmed || undefined;
  } catch {
    return undefined;
  } finally {
    try {
      database?.close();
    } catch {
      // ignore close errors on read-only handle
    }
  }
}

function parseUsageWindow(raw: unknown): { percent: number; resetsAt: string } | undefined {
  if (!isRecord(raw)) return undefined;
  if (typeof raw.percent !== "number" || !Number.isFinite(raw.percent)) return undefined;
  const resetsAt = parseIsoTime(raw.resetsAt);
  if (resetsAt === undefined) return undefined;
  return { percent: raw.percent, resetsAt };
}

/**
 * Read OpenCode Go usage limits from local credentials.
 * External OpenCode servers own their credentials; never read the host's account for them.
 */
export async function readOpenCodeGoUsageLimits(
  options: ReadOpenCodeGoUsageOptions,
): Promise<OpenCodeUsageOutcome> {
  const env = options.environment ?? process.env;
  const enabled = options.enabled ?? true;
  const serverUrl = (options.serverUrl ?? env.OPENCODE_SERVER_URL ?? "").trim();
  if (!enabled || serverUrl) {
    return { kind: "clear" };
  }

  const fetchFn = options.fetchFn ?? globalThis.fetch;
  const readFileFn = options.readFileFn ?? ((p) => readFile(p, "utf8"));
  const usageUrl = options.usageUrl ?? OPENCODE_GO_USAGE_URL;
  const timeoutMs = Math.min(options.timeoutMs ?? OPENCODE_USAGE_TIMEOUT_MS, OPENCODE_USAGE_TIMEOUT_MS);
  const deadline = Date.now() + timeoutMs;

  const remainingSignal = () => {
    const remaining = deadline - Date.now();
    if (remaining <= 0) throw new Error("OpenCode Go usage request timed out.");
    return AbortSignal.timeout(remaining);
  };

  try {
    const dataHome =
      env.XDG_DATA_HOME ||
      join(env.HOME || env.USERPROFILE || options.homeDir || homedir(), ".local", "share");
    const authPath = join(dataHome, "opencode", "auth.json");
    let contents = env.OPENCODE_AUTH_CONTENT;
    if (!contents) {
      try {
        contents = await readFileFn(authPath);
      } catch (error) {
        if ((error as NodeJS.ErrnoException)?.code === "ENOENT") {
          contents = "{}";
        } else {
          throw error;
        }
      }
    }
    const auth: unknown = JSON.parse(contents);
    if (!isRecord(auth)) {
      throw new Error("Invalid OpenCode auth file.");
    }
    const rawGoAuth = auth["opencode-go"];
    const apiAuth =
      isRecord(rawGoAuth) && rawGoAuth.type === "api" && typeof rawGoAuth.key === "string"
        ? rawGoAuth.key
        : undefined;
    // OpenCode overlays stored API credentials after environment credentials.
    const goKey = (apiAuth ?? env.OPENCODE_API_KEY)?.trim();

    const databaseFile = env.OPENCODE_DB ?? "opencode.db";
    const databasePath = resolve(dataHome, "opencode", databaseFile);
    const storedKeys =
      env.OPENCODE_AUTH_CONTENT || databaseFile === ":memory:"
        ? []
        : [
            readStoredOpenCodeApiKey(databasePath, "opencode"),
            readStoredOpenCodeApiKey(databasePath, "opencode-go"),
          ];

    const keys = [...new Set([...storedKeys, goKey].filter((key): key is string => Boolean(key)))];
    const firstKey = keys[0];
    if (!firstKey) {
      return { kind: "clear" };
    }

    const readUsage = (key: string) =>
      fetchFn(usageUrl, {
        method: "GET",
        headers: { Authorization: `Bearer ${key}` },
        redirect: "manual",
        signal: remainingSignal(),
      });

    let response = await readUsage(firstKey);
    for (const key of keys.slice(1)) {
      if (response.status !== 401 && response.status !== 403) break;
      await response.body?.cancel().catch(() => {});
      response = await readUsage(key);
    }

    // A valid Zen key can exist without a Go subscription.
    if (response.status === 403) {
      await response.body?.cancel().catch(() => {});
      return { kind: "clear" };
    }
    if (response.status < 200 || response.status >= 300) {
      await response.body?.cancel().catch(() => {});
      return unavailableSnapshot(options.providerInstanceId, options.checkedAt);
    }

    const length = Number(response.headers.get("content-length") ?? 0);
    if (Number.isFinite(length) && length > MAX_USAGE_BODY_BYTES) {
      return unavailableSnapshot(options.providerInstanceId, options.checkedAt);
    }
    const rawBody = await response.text();
    if (Buffer.byteLength(rawBody) > MAX_USAGE_BODY_BYTES) {
      return unavailableSnapshot(options.providerInstanceId, options.checkedAt);
    }
    const body: unknown = JSON.parse(rawBody);
    if (!isRecord(body) || !isRecord(body.usage)) {
      return unavailableSnapshot(options.providerInstanceId, options.checkedAt);
    }

    const rolling = parseUsageWindow(body.usage.rolling);
    const weekly = parseUsageWindow(body.usage.weekly);
    const monthly = parseUsageWindow(body.usage.monthly);
    if (!rolling || !weekly || !monthly) {
      return unavailableSnapshot(options.providerInstanceId, options.checkedAt);
    }

    const windows: ProviderUsageWindow[] = [
      {
        id: "go_rolling",
        kind: "session",
        label: "Go · Session",
        windowDurationMins: 5 * 60,
        usedPercent: clampPercent(rolling.percent),
        resetsAt: rolling.resetsAt,
      },
      {
        id: "go_weekly",
        kind: "weekly",
        label: "Go · Weekly",
        windowDurationMins: 7 * 24 * 60,
        usedPercent: clampPercent(weekly.percent),
        resetsAt: weekly.resetsAt,
      },
      {
        id: "go_monthly",
        kind: "monthly",
        label: "Go · Monthly",
        usedPercent: clampPercent(monthly.percent),
        resetsAt: monthly.resetsAt,
      },
    ];

    return {
      kind: "snapshot",
      usage: {
        providerInstanceId: options.providerInstanceId,
        checkedAt: options.checkedAt,
        windows,
      },
    };
  } catch {
    return unavailableSnapshot(options.providerInstanceId, options.checkedAt);
  }
}
