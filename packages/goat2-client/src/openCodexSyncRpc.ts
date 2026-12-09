// OpenCodex sync results (`opencodex_sync`), re-exported by fleetUpdateRpc.ts. P1-03.1 adds the Children not synced
// this time (deferredHosts) and those whose answer never came (unknownHosts). Pure; shared by Web and the phone (moved from
// apps/web/src/host/openCodexSyncRpc.ts, Part 3 slice 5C).

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function nonEmptyString(value: unknown): string | undefined {
  if (typeof value !== "string") return undefined;
  const trimmed = value.trim();
  return trimmed.length > 0 ? trimmed : undefined;
}

export interface OpenCodexSyncInput {
  readonly dryRun?: boolean;
  readonly hostIds?: ReadonlyArray<string>;
}

export interface OpenCodexSyncFailure {
  readonly host: string;
  readonly error: string;
  /** Set when the Child refused a sync bound to another link (nothing changed there). */
  readonly linkMismatch?: string;
}

/** A Child not synced this time, nothing changed on it (P1-03.1): busy, not reachable over Pen, too old, ... */
export interface OpenCodexSyncDeferred {
  readonly host: string;
  readonly reason: string;
  readonly busyThreads?: number;
}

/** A Child whose sync was sent and never answered: it may have run. Never retried automatically. */
export interface OpenCodexSyncUnknown {
  readonly host: string;
  readonly cause: string;
}

export interface OpenCodexSyncResult {
  readonly homeHost: string;
  readonly syncedHosts: ReadonlyArray<string>;
  readonly failedHosts: ReadonlyArray<OpenCodexSyncFailure>;
  readonly deferredHosts: ReadonlyArray<OpenCodexSyncDeferred>;
  readonly unknownHosts: ReadonlyArray<OpenCodexSyncUnknown>;
  readonly modelsLoaded: number;
}

function parseOpenCodexSyncFailure(value: unknown): OpenCodexSyncFailure | null {
  if (typeof value === "string") {
    const host = value.trim();
    if (host.length === 0) return null;
    return { host, error: "" };
  }
  if (!isRecord(value)) return null;
  const host = nonEmptyString(value["host"]) ?? nonEmptyString(value["hostId"]);
  if (!host) return null;
  const error = nonEmptyString(value["error"]) ?? nonEmptyString(value["message"]) ?? "";
  const linkMismatch = nonEmptyString(value["linkMismatch"]);
  return linkMismatch ? { host, error, linkMismatch } : { host, error };
}

function parseOpenCodexSyncDeferred(value: unknown): OpenCodexSyncDeferred | null {
  if (!isRecord(value)) return null;
  const host = nonEmptyString(value["host"]);
  const reason = nonEmptyString(value["reason"]);
  if (!host || !reason) return null;
  const busy = value["busyThreads"];
  return typeof busy === "number" && Number.isInteger(busy) && busy >= 0
    ? { host, reason, busyThreads: busy }
    : { host, reason };
}

function parseOpenCodexSyncUnknown(value: unknown): OpenCodexSyncUnknown | null {
  if (!isRecord(value)) return null;
  const host = nonEmptyString(value["host"]);
  const cause = nonEmptyString(value["cause"]);
  return host && cause ? { host, cause } : null;
}

export function parseOpenCodexSyncResult(value: unknown): OpenCodexSyncResult | null {
  if (!isRecord(value)) return null;
  const container =
    typeof value["homeHost"] === "string" ||
    Array.isArray(value["syncedHosts"]) ||
    Array.isArray(value["failedHosts"])
      ? value
      : isRecord(value["opencodexSync"])
        ? // The host's CommandValue field (goat2-contracts CommandValue.opencodex_sync).
          value["opencodexSync"]
        : isRecord(value["openCodexSync"])
        ? value["openCodexSync"]
        : isRecord(value["syncResult"])
          ? value["syncResult"]
          : isRecord(value["result"])
            ? value["result"]
            : null;
  if (!container) return null;
  if (
    typeof container["homeHost"] !== "string" &&
    !Array.isArray(container["syncedHosts"]) &&
    !Array.isArray(container["failedHosts"])
  ) {
    return null;
  }

  const homeHost = typeof container["homeHost"] === "string" ? container["homeHost"] : "";
  const syncedHosts = Array.isArray(container["syncedHosts"])
    ? (container["syncedHosts"] as ReadonlyArray<unknown>)
        .map(nonEmptyString)
        .filter((host): host is string => host !== undefined)
    : [];
  const failedHosts = Array.isArray(container["failedHosts"])
    ? (container["failedHosts"] as ReadonlyArray<unknown>)
        .map(parseOpenCodexSyncFailure)
        .filter((entry): entry is OpenCodexSyncFailure => entry !== null)
    : [];
  const deferredHosts = Array.isArray(container["deferredHosts"])
    ? (container["deferredHosts"] as ReadonlyArray<unknown>)
        .map(parseOpenCodexSyncDeferred)
        .filter((entry): entry is OpenCodexSyncDeferred => entry !== null)
    : [];
  const unknownHosts = Array.isArray(container["unknownHosts"])
    ? (container["unknownHosts"] as ReadonlyArray<unknown>)
        .map(parseOpenCodexSyncUnknown)
        .filter((entry): entry is OpenCodexSyncUnknown => entry !== null)
    : [];
  const rawModelsLoaded = container["modelsLoaded"];
  const modelsLoaded =
    typeof rawModelsLoaded === "number" && Number.isFinite(rawModelsLoaded) && rawModelsLoaded >= 0
      ? rawModelsLoaded
      : 0;

  return {
    homeHost,
    syncedHosts,
    failedHosts,
    deferredHosts,
    unknownHosts,
    modelsLoaded,
  };
}
