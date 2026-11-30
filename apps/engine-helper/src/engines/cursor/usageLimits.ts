// Cursor dashboard usage limits probe.
// Ported from GOAT v1 packages/provider-cursor/src/server/usageLimits.ts:1-162,
// packages/provider-cursor/src/server/apiKey.ts:1-29, and
// packages/shared/src/usageLimits.ts:57-73 (@916b5ccc1b2).

import { readFile } from "node:fs/promises";
import { homedir } from "node:os";
import { join } from "node:path";
import type { ProviderUsageSnapshot, ProviderUsageWindow } from "@goat2/contracts-rs";

import {
  PRODUCTION_CURSOR_BACKEND,
  cursorBackendIdentity,
  sameCursorBackend,
  validateCursorBackendUrl,
} from "./backend.ts";

export const CURSOR_USAGE_TIMEOUT_MS = 6_000;
const MAX_USAGE_BODY_BYTES = 1 * 1024 * 1024;

export const CURSOR_USAGE_WINDOWS = [
  { id: "totalPercentUsed", label: "Overall" },
  { id: "autoPercentUsed", label: "Cursor Models" },
  { id: "apiPercentUsed", label: "Other Models" },
] as const;

export type CursorUsageOutcome =
  | { readonly kind: "snapshot"; readonly usage: ProviderUsageSnapshot }
  | { readonly kind: "clear" };

export interface CursorUsageResolvedCredential {
  readonly apiKey: string;
  readonly source: "api-key" | "browser" | "keychain";
}

export interface ReadCursorUsageOptions {
  readonly providerInstanceId: string;
  readonly checkedAt: string;
  readonly resolved?: CursorUsageResolvedCredential | undefined;
  readonly allowServerLogins: boolean;
  readonly environment?: NodeJS.ProcessEnv;
  readonly platform?: NodeJS.Platform;
  readonly homeDir?: string;
  readonly fetchFn?: typeof globalThis.fetch;
  readonly readFileFn?: (filePath: string) => Promise<string>;
  readonly timeoutMs?: number;
}

export function clampPercent(value: number): number {
  return Number.isFinite(value) ? Math.max(0, Math.min(100, value)) : 0;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function parseEpochMillis(value: unknown): number | undefined {
  if (typeof value !== "string" && typeof value !== "number") return undefined;
  const num = Number(value);
  return Number.isFinite(num) && num > 0 ? num : undefined;
}

/**
 * Map Cursor `GetCurrentPeriodUsage` response to `ProviderUsageSnapshot` monthly windows.
 * Ported from GOAT v1 `cursorUsageResponseToLimits` (usageLimits.ts:36-65).
 */
export function cursorUsageResponseToSnapshot(
  response: unknown,
  providerInstanceId: string,
  checkedAt: string,
): CursorUsageOutcome {
  if (!isRecord(response)) {
    return { kind: "clear" };
  }
  const endMs = parseEpochMillis(response.billingCycleEnd);
  let resetsAt: string | undefined;
  if (endMs !== undefined) {
    const endDate = new Date(endMs);
    if (!Number.isNaN(endDate.getTime())) {
      resetsAt = endDate.toISOString();
    }
  }
  const startMs = parseEpochMillis(response.billingCycleStart);
  const windowDurationMins =
    resetsAt !== undefined && startMs !== undefined && endMs !== undefined
      ? Math.round((endMs - startMs) / 60_000)
      : 0;

  const planUsage = isRecord(response.planUsage) ? response.planUsage : undefined;
  const windows: ProviderUsageWindow[] = [];
  if (planUsage) {
    for (const { id, label } of CURSOR_USAGE_WINDOWS) {
      const usedPercent = planUsage[id];
      if (typeof usedPercent !== "number" || !Number.isFinite(usedPercent)) continue;
      windows.push({
        id,
        kind: "monthly",
        label,
        usedPercent: clampPercent(usedPercent),
        ...(resetsAt !== undefined ? { resetsAt } : {}),
        ...(windowDurationMins > 0 ? { windowDurationMins } : {}),
      });
    }
  }
  return windows.length > 0
    ? {
        kind: "snapshot",
        usage: {
          providerInstanceId,
          checkedAt,
          windows,
        },
      }
    : { kind: "clear" };
}

function unavailableSnapshot(providerInstanceId: string, checkedAt: string): CursorUsageOutcome {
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

async function readBoundedJson(response: Response): Promise<unknown> {
  const length = Number(response.headers.get("content-length") ?? 0);
  if (Number.isFinite(length) && length > MAX_USAGE_BODY_BYTES) {
    throw new Error("Cursor usage response exceeded size limit.");
  }
  const body = await response.text();
  if (Buffer.byteLength(body) > MAX_USAGE_BODY_BYTES) {
    throw new Error("Cursor usage response exceeded size limit.");
  }
  return JSON.parse(body) as unknown;
}

/**
 * Exchange a Cursor user API key for an access token accepted by DashboardService RPCs.
 * Uses `redirect: "manual"` so Bearer tokens never follow cross-origin redirects.
 * Ported from GOAT v1 `exchangeCursorApiKey` (apiKey.ts:14-29).
 */
async function exchangeCursorApiKey(
  endpoint: string,
  apiKey: string,
  signal: AbortSignal,
  fetchFn: typeof globalThis.fetch,
): Promise<string> {
  const response = await fetchFn(`${endpoint}/auth/exchange_user_api_key`, {
    method: "POST",
    headers: {
      Authorization: `Bearer ${apiKey}`,
      "content-type": "application/json",
    },
    body: "{}",
    redirect: "manual",
    signal,
  });
  if (response.status < 200 || response.status >= 300) {
    throw new Error(`Cursor API key exchange failed (${response.status}).`);
  }
  const body = await readBoundedJson(response);
  if (!isRecord(body) || typeof body.accessToken !== "string" || !body.accessToken.trim()) {
    throw new Error("Cursor API key exchange returned an invalid access token.");
  }
  return body.accessToken.trim();
}

async function readCursorAuthJsonToken(
  environment: NodeJS.ProcessEnv,
  platform: NodeJS.Platform,
  homeDirectory: string,
  readFileFn: (filePath: string) => Promise<string>,
): Promise<string | undefined> {
  const home =
    (platform === "win32" ? environment.USERPROFILE : environment.HOME) || homeDirectory;
  const directory =
    platform === "win32"
      ? join(environment.APPDATA || join(home, "AppData", "Roaming"), "Cursor")
      : platform === "darwin"
        ? join(home, ".cursor")
        : join(environment.XDG_CONFIG_HOME || join(home, ".config"), "cursor");
  try {
    const raw = await readFileFn(join(directory, "auth.json"));
    const parsed: unknown = JSON.parse(raw);
    if (isRecord(parsed) && typeof parsed.accessToken === "string") {
      const trimmed = parsed.accessToken.trim();
      return trimmed || undefined;
    }
  } catch {
    // Missing or unreadable auth.json simply yields no fallback token.
  }
  return undefined;
}

/**
 * Read current-period Cursor usage limits for an authenticated probe.
 * Bounded to `timeoutMs` (default 6s) so optional usage reads never exhaust the 30s host probe deadline.
 */
export async function readCursorUsageLimits(
  options: ReadCursorUsageOptions,
): Promise<CursorUsageOutcome> {
  const environment = options.environment ?? process.env;
  const platform = options.platform ?? process.platform;
  const fetchFn = options.fetchFn ?? globalThis.fetch;
  const readFileFn = options.readFileFn ?? ((p) => readFile(p, "utf8"));
  const timeoutMs = Math.min(options.timeoutMs ?? CURSOR_USAGE_TIMEOUT_MS, CURSOR_USAGE_TIMEOUT_MS);
  const deadline = Date.now() + timeoutMs;

  let endpoint: string;
  try {
    endpoint = validateCursorBackendUrl(
      environment.CURSOR_API_ENDPOINT?.trim() || PRODUCTION_CURSOR_BACKEND,
    );
  } catch {
    return { kind: "clear" };
  }

  const atCursorEndpoint = cursorBackendIdentity(endpoint) === PRODUCTION_CURSOR_BACKEND;
  const backendAtCursor =
    cursorBackendIdentity(environment.CURSOR_BACKEND_URL) === PRODUCTION_CURSOR_BACKEND;

  // Cursor's usage service serves Cursor's backend; another backend's credentials stay with it.
  if (atCursorEndpoint && !backendAtCursor) {
    return { kind: "clear" };
  }

  const remainingSignal = () => {
    const remaining = deadline - Date.now();
    if (remaining <= 0) {
      throw new Error("Cursor usage request timed out.");
    }
    return AbortSignal.timeout(remaining);
  };

  try {
    let token = environment.CURSOR_AUTH_TOKEN?.trim();
    const credentialStore = environment.AGENT_CLI_CREDENTIAL_STORE;

    if (!token && (options.resolved?.source === "api-key" || options.resolved?.source === "browser")) {
      if (!sameCursorBackend(endpoint, environment.CURSOR_BACKEND_URL)) {
        return { kind: "clear" };
      }
      token = await exchangeCursorApiKey(
        endpoint,
        options.resolved.apiKey,
        remainingSignal(),
        fetchFn,
      );
    } else if (!token && !options.allowServerLogins) {
      return { kind: "clear" };
    } else if (!token && credentialStore === "memory") {
      return { kind: "clear" };
    } else if (!token && platform === "darwin" && credentialStore !== "file" && options.resolved?.source === "keychain") {
      if (!atCursorEndpoint) {
        return { kind: "clear" };
      }
      token = options.resolved.apiKey.trim();
    } else if (!token) {
      token = await readCursorAuthJsonToken(
        environment,
        platform,
        options.homeDir ?? homedir(),
        readFileFn,
      );
    }

    if (!token) {
      return { kind: "clear" };
    }

    const response = await fetchFn(
      `${endpoint}/aiserver.v1.DashboardService/GetCurrentPeriodUsage`,
      {
        method: "POST",
        headers: {
          Authorization: `Bearer ${token}`,
          "content-type": "application/json",
          "connect-protocol-version": "1",
          "x-cursor-client-type": "cli",
        },
        body: "{}",
        redirect: "manual",
        signal: remainingSignal(),
      },
    );

    if (response.status < 200 || response.status >= 300) {
      return unavailableSnapshot(options.providerInstanceId, options.checkedAt);
    }

    const body = await readBoundedJson(response);
    return cursorUsageResponseToSnapshot(body, options.providerInstanceId, options.checkedAt);
  } catch {
    return unavailableSnapshot(options.providerInstanceId, options.checkedAt);
  }
}
