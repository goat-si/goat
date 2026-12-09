// Fleet updates over the host wire (`fleet_update_check`, `fleet_update_apply`, `opencodex_sync`, `ssh_host_prepare`):
// wire types, defensive runtime parsers and the stateful fake controller the demo and test hosts answer with. Shared by
// Web and the phone; pure (no DOM, React, Electron or React Native). Moved from apps/web/src/host/fleetUpdateRpc.ts and
// openCodexSyncRpc.ts (Part 3 slice 5C).
import type { CommandError } from "@goat2/contracts-rs";

export type FleetUpdateCommandType =
  | "fleet_update_check"
  | "fleet_update_apply"
  | "opencodex_sync"
  | "ssh_host_prepare";

export type FleetAppOrServerUpdateStatus =
  | "update_available"
  | "needs_prepare"
  | "up_to_date"
  | "error";

export interface FleetAppOrServerUpdateItem {
  readonly id: string;
  readonly kind: "app" | "server";
  readonly hostId: string;
  readonly targetId?: string;
  readonly hostName: string;
  readonly hostSubtitle?: string;
  readonly transport?: "local" | "ssh" | "pen";
  readonly sshHost?: string;
  readonly currentVersion?: string | null;
  readonly targetVersion?: string | null;
  readonly status: FleetAppOrServerUpdateStatus;
  readonly needsPrepare?: boolean;
  readonly error?: string | null;
  readonly isHome?: boolean;
}

export type FleetRuntimeKind =
  | "claude"
  | "codex"
  | "antigravity"
  | "cursor"
  | "opencode"
  | "pi"
  | "opencodex";

export type FleetRuntimeUpdateStatus = "update_available" | "up_to_date" | "error";

export interface FleetRuntimeUpdateItem {
  readonly id: string;
  readonly hostId: string;
  readonly targetId?: string;
  readonly hostName: string;
  readonly hostSubtitle?: string;
  readonly isHome?: boolean;
  /** The machine's OpenCodex role, on the OpenCodex row only; null for a standalone install. */
  readonly openCodexRole?: "home" | "child" | null;
  readonly runtime: FleetRuntimeKind | string;
  readonly runtimeLabel: string;
  readonly currentVersion?: string | null;
  readonly targetVersion?: string | null;
  readonly updateCommand?: string | null;
  readonly status?: FleetRuntimeUpdateStatus;
  readonly error?: string | null;
}

export interface FleetUpdateCheckInput {
  readonly force?: boolean;
  readonly hosts?: ReadonlyArray<string>;
}

export interface FleetUpdateCheckResult {
  readonly checkedAt: string;
  readonly checkingMore: boolean;
  readonly appAndServers: ReadonlyArray<FleetAppOrServerUpdateItem>;
  readonly runtimes: ReadonlyArray<FleetRuntimeUpdateItem>;
  readonly timedOutHosts?: ReadonlyArray<string>;
  readonly errors?: ReadonlyArray<FleetHostError>;
  /** Each machine's automatic updates, keyed like the rows' `hostId` (this machine is `local`). */
  readonly autoUpdate?: ReadonlyArray<FleetMachineAutoUpdate>;
}

export type FleetAutoUpdateOutcome = "off" | "up_to_date" | "waiting" | "updating" | "updated" | "failed";

/** goat2-contracts FleetHostError: one machine's check problem; `reason` (#4264) lets the client word it. */
export interface FleetHostError {
  readonly host: string;
  readonly error: string;
  readonly reason?: string;
}

/** goat2-contracts FleetAutoUpdateState: one machine's switches and last automatic-update result. */
export interface FleetAutoUpdateState {
  readonly runtimes: boolean;
  readonly servers: boolean;
  /** The OpenCodex Home whose switches this Child follows. */
  readonly followsHome?: string;
  readonly outcome: FleetAutoUpdateOutcome;
  readonly detail?: string;
  readonly at?: string;
  readonly nextAttemptAt?: string;
}

export interface FleetMachineAutoUpdate {
  readonly host: string;
  readonly state: FleetAutoUpdateState;
}

export interface FleetUpdateApplyTarget {
  readonly id: string;
  readonly category: "app_and_servers" | "runtimes";
  readonly kind?: "app" | "server" | "runtime";
  readonly hostId: string;
  readonly runtime?: string;
  readonly targetVersion?: string | null;
}

export interface FleetUpdateApplyInput {
  readonly serverIds: ReadonlyArray<string>;
  readonly runtimeIds: ReadonlyArray<string>;
}

export interface FleetUpdateApplyItemResult {
  readonly id: string;
  readonly hostId?: string;
  readonly ok: boolean;
  readonly status: "succeeded" | "failed" | "skipped";
  readonly previousVersion?: string | null;
  readonly updatedVersion?: string | null;
  readonly error?: string | null;
}

export interface FleetUpdateApplyResult {
  readonly results: ReadonlyArray<FleetUpdateApplyItemResult>;
  readonly openCodexOrderEnforced: boolean;
}

export interface SshHostPrepareInput {
  readonly host: string;
  readonly hostId?: string;
}

export interface SshHostPrepareResult {
  readonly host: string;
  readonly status: "ready" | "prepared" | "installing" | "failed";
  readonly stage: string;
  readonly version: string | null;
  readonly serverHealthy: boolean;
  readonly providersDiagnosed: ReadonlyArray<string>;
  readonly error: string | null;
}

export type FleetUpdateCheckAnswer =
  | { readonly ok: true; readonly value: FleetUpdateCheckResult }
  | { readonly ok: false; readonly unsupported: boolean; readonly error?: CommandError };

export type FleetUpdateApplyAnswer =
  | { readonly ok: true; readonly value: FleetUpdateApplyResult }
  | { readonly ok: false; readonly unsupported: boolean; readonly error?: CommandError };

export type OpenCodexSyncAnswer =
  | { readonly ok: true; readonly value: OpenCodexSyncResult }
  | { readonly ok: false; readonly unsupported: boolean; readonly error?: CommandError };

export type SshHostPrepareAnswer =
  | { readonly ok: true; readonly value: SshHostPrepareResult }
  | { readonly ok: false; readonly unsupported: boolean; readonly error?: CommandError };

function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function nonEmptyString(value: unknown): string | undefined {
  return typeof value === "string" && value.trim().length > 0 ? value.trim() : undefined;
}

function nullableString(value: unknown): string | null | undefined {
  if (value === null) return null;
  if (typeof value === "string") return value;
  return undefined;
}

function parseAppOrServerStatus(
  value: unknown,
  needsPrepare: boolean | undefined,
  error: string | null | undefined,
): FleetAppOrServerUpdateStatus {
  if (
    value === "update_available" ||
    value === "needs_prepare" ||
    value === "up_to_date" ||
    value === "error"
  ) {
    return value;
  }
  if (typeof value === "string" && value.trim().length > 0) return "error";
  if (needsPrepare === true) return "needs_prepare";
  if (typeof error === "string" && error.trim().length > 0) return "error";
  return "error";
}

function parseRuntimeStatus(
  value: unknown,
  error: string | null | undefined,
): FleetRuntimeUpdateStatus {
  if (value === "update_available" || value === "up_to_date" || value === "error") {
    return value;
  }
  if (typeof value === "string" && value.trim().length > 0) return "error";
  if (typeof error === "string" && error.trim().length > 0) return "error";
  return "update_available";
}

function parseTransport(value: unknown): "local" | "ssh" | "pen" | undefined {
  if (value === "local" || value === "ssh" || value === "pen") {
    return value;
  }
  return undefined;
}

function defaultRuntimeLabel(runtime: string): string {
  const lower = runtime.toLowerCase();
  if (lower === "opencodex") return "OpenCodex";
  if (lower === "opencodex-desktop") return "OpenCodex Desktop";
  if (lower === "opencode") return "OpenCode";
  if (lower === "pi") return "Pi";
  if (runtime.length === 0) return runtime;
  return `${runtime.slice(0, 1).toUpperCase()}${runtime.slice(1)}`;
}

function parseAppOrServerItem(value: unknown): FleetAppOrServerUpdateItem | null {
  if (!isRecord(value)) return null;
  const id = nonEmptyString(value["id"]);
  const hostId = nonEmptyString(value["hostId"]) ?? nonEmptyString(value["host"]);
  if (!id || !hostId) return null;
  const hostName = nonEmptyString(value["hostName"]) ?? nonEmptyString(value["machineLabel"]) ?? hostId;
  const kind = value["kind"] === "app" || value["kind"] === "desktop_app" ? "app" : "server";
  const suffix = kind === "app" ? ":desktop" : ":server";
  const targetId = typeof value["updateAvailable"] === "boolean" && id.endsWith(suffix)
    ? id.slice(0, -suffix.length) : undefined;
  const hostSubtitle = nonEmptyString(value["hostSubtitle"]);
  const transport = parseTransport(value["transport"]);
  const sshHost = nonEmptyString(value["sshHost"]);
  const currentVersion = nullableString(value["currentVersion"]);
  const targetVersion = nullableString(value["targetVersion"]) ?? nullableString(value["availableVersion"]);
  const needsPrepare =
    typeof value["needsPrepare"] === "boolean" ? value["needsPrepare"] : undefined;
  const error = nullableString(value["error"]) ?? (value["reason"] === "up_to_date" ? undefined : nullableString(value["reason"]));
  const isHome = typeof value["isHome"] === "boolean" ? value["isHome"] : undefined;
  const status = typeof value["updateAvailable"] === "boolean"
    ? value["reason"] === "up_to_date" ? "up_to_date" : value["selectable"] === false ? "error" : value["updateAvailable"] ? "update_available" : "up_to_date"
    : parseAppOrServerStatus(value["status"], needsPrepare, error);

  return {
    id,
    kind,
    hostId,
    ...(targetId ? { targetId } : {}),
    hostName,
    ...(hostSubtitle !== undefined ? { hostSubtitle } : {}),
    ...(transport !== undefined ? { transport } : {}),
    ...(sshHost !== undefined ? { sshHost } : {}),
    ...(currentVersion !== undefined ? { currentVersion } : {}),
    ...(targetVersion !== undefined ? { targetVersion } : {}),
    status,
    ...(needsPrepare !== undefined ? { needsPrepare } : {}),
    ...(error !== undefined ? { error } : {}),
    ...(isHome !== undefined ? { isHome } : {}),
  };
}

function parseRuntimeItem(value: unknown): FleetRuntimeUpdateItem | null {
  if (!isRecord(value)) return null;
  const id = nonEmptyString(value["id"]);
  const hostId = nonEmptyString(value["hostId"]) ?? nonEmptyString(value["host"]);
  const runtime = nonEmptyString(value["runtime"]);
  if (!id || !hostId || !runtime) return null;
  const suffix = `:${runtime}`;
  const targetId = typeof value["updateAvailable"] === "boolean" && id.endsWith(suffix)
    ? id.slice(0, -suffix.length) : undefined;
  const hostName = nonEmptyString(value["hostName"]) ?? nonEmptyString(value["machineLabel"]) ?? hostId;
  const hostSubtitle = nonEmptyString(value["hostSubtitle"]);
  const isHome = typeof value["isHome"] === "boolean" ? value["isHome"] : value["openCodexRole"] === "home";
  const rawRole = value["openCodexRole"];
  const openCodexRole = rawRole === "home" || rawRole === "child" || rawRole === null ? rawRole : undefined;
  const runtimeLabel = nonEmptyString(value["runtimeLabel"]) ?? defaultRuntimeLabel(runtime);
  const currentVersion = nullableString(value["currentVersion"]);
  const targetVersion = nullableString(value["targetVersion"]) ?? nullableString(value["availableVersion"]);
  const updateCommand = nullableString(value["updateCommand"]);
  const error = nullableString(value["error"]) ?? (value["reason"] === "up_to_date" ? undefined : nullableString(value["reason"]));
  const status = typeof value["updateAvailable"] === "boolean"
    ? value["reason"] === "up_to_date" ? "up_to_date" : value["selectable"] === false ? "error" : value["updateAvailable"] ? "update_available" : "up_to_date"
    : parseRuntimeStatus(value["status"], error);

  return {
    id,
    hostId,
    ...(targetId ? { targetId } : {}),
    hostName,
    ...(hostSubtitle !== undefined ? { hostSubtitle } : {}),
    ...(isHome !== undefined ? { isHome } : {}),
    ...(openCodexRole !== undefined ? { openCodexRole } : {}),
    runtime,
    runtimeLabel,
    ...(currentVersion !== undefined ? { currentVersion } : {}),
    ...(targetVersion !== undefined ? { targetVersion } : {}),
    ...(updateCommand !== undefined ? { updateCommand } : {}),
    ...(status !== undefined ? { status } : {}),
    ...(error !== undefined ? { error } : {}),
  };
}

export function parseFleetUpdateCheckResult(value: unknown): FleetUpdateCheckResult | null {
  if (!isRecord(value)) return null;
  const container =
    Array.isArray(value["appAndServers"]) || Array.isArray(value["runtimes"])
      ? value
      : isRecord(value["fleetUpdateCheck"])
        ? value["fleetUpdateCheck"]
        : isRecord(value["fleetUpdates"])
          ? value["fleetUpdates"]
          : isRecord(value["result"])
            ? value["result"]
            : null;
  if (!container) return null;
  const hasAppAndServers = Array.isArray(container["appAndServers"]);
  const hasRuntimes = Array.isArray(container["runtimes"]);
  if (!hasAppAndServers && !hasRuntimes) return null;

  const appAndServers = hasAppAndServers
    ? (container["appAndServers"] as ReadonlyArray<unknown>)
        .map(parseAppOrServerItem)
        .filter((item): item is FleetAppOrServerUpdateItem => item !== null)
    : [];
  const runtimes = hasRuntimes
    ? (container["runtimes"] as ReadonlyArray<unknown>)
        .map(parseRuntimeItem)
        .filter((item): item is FleetRuntimeUpdateItem => item !== null)
    : [];
  const checkedAt = typeof container["checkedAt"] === "string" ? container["checkedAt"] : "";
  const checkingMore = container["checkingMore"] === true;
  const timedOutHosts = Array.isArray(container["timedOutHosts"])
    ? container["timedOutHosts"].filter((host): host is string => typeof host === "string")
    : [];
  const errors = Array.isArray(container["errors"])
    ? container["errors"].flatMap((item: unknown) =>
        isRecord(item) && typeof item["host"] === "string" && typeof item["error"] === "string"
          ? [{ host: item["host"], error: item["error"], ...(typeof item["reason"] === "string" ? { reason: item["reason"] } : {}) }]
          : [],
      )
    : [];

  return {
    checkedAt,
    checkingMore,
    appAndServers,
    runtimes,
    timedOutHosts,
    errors,
    autoUpdate: Array.isArray(container["autoUpdate"])
      ? container["autoUpdate"].flatMap((item: unknown) => {
          const parsed = parseMachineAutoUpdate(item);
          return parsed ? [parsed] : [];
        })
      : [],
  };
}

const AUTO_UPDATE_OUTCOMES: ReadonlySet<string> = new Set([
  "off", "up_to_date", "waiting", "updating", "updated", "failed",
]);

function parseMachineAutoUpdate(value: unknown): FleetMachineAutoUpdate | null {
  if (!isRecord(value)) return null;
  const host = nonEmptyString(value["host"]);
  const state = value["state"];
  if (!host || !isRecord(state)) return null;
  const outcome = state["outcome"];
  if (typeof outcome !== "string" || !AUTO_UPDATE_OUTCOMES.has(outcome)) return null;
  const followsHome = nonEmptyString(state["followsHome"]);
  const detail = nonEmptyString(state["detail"]);
  const at = nonEmptyString(state["at"]);
  const nextAttemptAt = nonEmptyString(state["nextAttemptAt"]);
  return {
    host,
    state: {
      runtimes: state["runtimes"] === true,
      servers: state["servers"] === true,
      outcome: outcome as FleetAutoUpdateOutcome,
      ...(followsHome !== undefined ? { followsHome } : {}),
      ...(detail !== undefined ? { detail } : {}),
      ...(at !== undefined ? { at } : {}),
      ...(nextAttemptAt !== undefined ? { nextAttemptAt } : {}),
    },
  };
}

function parseApplyItemResult(value: unknown): FleetUpdateApplyItemResult | null {
  if (!isRecord(value)) return null;
  const id = nonEmptyString(value["id"]);
  if (!id) return null;
  const hostId = nonEmptyString(value["hostId"]);
  const rawStatus = value["status"];
  const rawOk = typeof value["ok"] === "boolean" ? value["ok"] : undefined;
  const hostError = nullableString(value["error"]);
  const status: "succeeded" | "failed" | "skipped" =
    rawStatus === "succeeded" || rawStatus === "failed" || rawStatus === "skipped"
      ? rawStatus === "skipped" && hostError && rawOk === undefined
        ? "failed"
        : rawStatus
      : rawStatus === "updated"
        ? "succeeded"
        : rawStatus === "already_current"
          ? "skipped"
          : rawOk === true
            ? "succeeded"
            : "failed";
  const ok = rawOk !== undefined ? rawOk : status !== "failed";
  const previousVersion = nullableString(value["previousVersion"] ?? value["fromVersion"]);
  const updatedVersion = nullableString(value["updatedVersion"] ?? value["toVersion"]);
  const error = hostError;

  return {
    id,
    ...(hostId !== undefined ? { hostId } : {}),
    ok,
    status,
    ...(previousVersion !== undefined ? { previousVersion } : {}),
    ...(updatedVersion !== undefined ? { updatedVersion } : {}),
    ...(error !== undefined ? { error } : {}),
  };
}

export function parseFleetUpdateApplyResult(value: unknown): FleetUpdateApplyResult | null {
  if (!isRecord(value)) return null;
  const container = Array.isArray(value["results"]) || Array.isArray(value["servers"])
    ? value
    : isRecord(value["fleetUpdateApply"])
      ? value["fleetUpdateApply"]
      : isRecord(value["applyResult"])
        ? value["applyResult"]
        : isRecord(value["result"])
          ? value["result"]
          : null;
  if (!container) return null;

  const entries = Array.isArray(container["results"])
    ? container["results"]
    : Array.isArray(container["servers"]) && Array.isArray(container["runtimes"])
      ? [...container["servers"], ...container["runtimes"]]
      : null;
  if (!entries) return null;

  const results = (entries as ReadonlyArray<unknown>)
    .map(parseApplyItemResult)
    .filter((item): item is FleetUpdateApplyItemResult => item !== null);
  const openCodexOrderEnforced = container["openCodexOrderEnforced"] === true;

  return {
    results,
    openCodexOrderEnforced,
  };
}


function parseProvidersDiagnosed(value: unknown): ReadonlyArray<string> {
  if (Array.isArray(value)) {
    return value
      .map(nonEmptyString)
      .filter((provider): provider is string => provider !== undefined);
  }
  return [];
}

export function parseSshHostPrepareResult(value: unknown): SshHostPrepareResult | null {
  if (!isRecord(value)) return null;
  const container =
    nonEmptyString(value["host"]) !== undefined || typeof value["status"] === "string"
      ? value
      : isRecord(value["sshHostPrepare"])
        ? value["sshHostPrepare"]
        : isRecord(value["prepareResult"])
          ? value["prepareResult"]
          : isRecord(value["result"])
            ? value["result"]
            : null;
  if (!container) return null;

  const host = nonEmptyString(container["host"]) ?? nonEmptyString(container["hostId"]);
  if (!host) return null;

  const rawStatus = container["status"];
  const hasStructuredField =
    typeof rawStatus === "string" ||
    typeof container["stage"] === "string" ||
    typeof container["serverHealthy"] === "boolean";
  if (!hasStructuredField) return null;

  const rawError = container["error"];
  const explicitError = typeof rawError === "string" && rawError.trim().length > 0 ? rawError : null;
  const rawHealthy =
    typeof container["serverHealthy"] === "boolean" ? container["serverHealthy"] : undefined;

  const isKnownStatus =
    rawStatus === "ready" ||
    rawStatus === "prepared" ||
    rawStatus === "installing" ||
    rawStatus === "failed";
  const unknownStatusString =
    !isKnownStatus && typeof rawStatus === "string" && rawStatus.trim().length > 0
      ? rawStatus.trim()
      : null;

  const status: "ready" | "prepared" | "installing" | "failed" = isKnownStatus
    ? rawStatus
    : unknownStatusString !== null
      ? "failed"
      : rawHealthy === true && explicitError === null
        ? "ready"
        : "failed";

  const error = explicitError ?? (unknownStatusString !== null ? unknownStatusString : null);
  const stage = nonEmptyString(container["stage"]) ?? unknownStatusString ?? status;
  const version =
    typeof container["version"] === "string" && container["version"].trim().length > 0
      ? container["version"].trim()
      : null;
  const serverHealthy =
    status === "failed" || status === "installing"
      ? false
      : rawHealthy !== undefined
        ? rawHealthy
        : status === "ready" || status === "prepared";
  const providersDiagnosed = parseProvidersDiagnosed(container["providersDiagnosed"]);

  return {
    host,
    status,
    stage,
    version,
    serverHealthy,
    providersDiagnosed,
    error,
  };
}

export function createDefaultFakeFleetUpdateSnapshot(
  nowIso = "2026-12-02T12:00:00.000Z",
): FleetUpdateCheckResult {
  return {
    checkedAt: nowIso,
    checkingMore: false,
    appAndServers: [
      {
        id: "app:local",
        kind: "app",
        hostId: "local",
        hostName: "MacBook Pro",
        transport: "local",
        currentVersion: "0.24.0",
        targetVersion: "0.25.0",
        status: "update_available",
        needsPrepare: false,
        error: null,
        isHome: true,
      },
      {
        id: "server:studio-mac",
        kind: "server",
        hostId: "studio-mac",
        hostName: "studio-mac",
        transport: "pen",
        currentVersion: "0.24.0",
        targetVersion: "0.25.0",
        status: "update_available",
        needsPrepare: false,
        error: null,
        isHome: false,
      },
      {
        id: "server:cc-07",
        kind: "server",
        hostId: "cc-07",
        hostName: "cc-07",
        hostSubtitle: "Cursor Cloud",
        transport: "ssh",
        sshHost: "cc-07",
        currentVersion: null,
        targetVersion: "0.25.0",
        status: "needs_prepare",
        needsPrepare: true,
        error: null,
        isHome: false,
      },
    ],
    runtimes: [
      {
        id: "runtime:local:opencodex",
        hostId: "local",
        hostName: "MacBook Pro",
        isHome: true,
        runtime: "opencodex",
        runtimeLabel: "OpenCodex",
        currentVersion: "0.11.0",
        targetVersion: "0.12.0",
        updateCommand: "opencodex update",
        status: "update_available",
        error: null,
      },
      {
        id: "runtime:cc-04:opencodex",
        hostId: "cc-04",
        hostName: "cc-04",
        hostSubtitle: "Cursor Cloud",
        isHome: false,
        runtime: "opencodex",
        runtimeLabel: "OpenCodex",
        currentVersion: "0.11.0",
        targetVersion: "0.12.0",
        updateCommand: "opencodex update",
        status: "update_available",
        error: null,
      },
      {
        id: "runtime:cc-04:codex",
        hostId: "cc-04",
        hostName: "cc-04",
        hostSubtitle: "Cursor Cloud",
        isHome: false,
        runtime: "codex",
        runtimeLabel: "Codex",
        currentVersion: "0.42.0",
        targetVersion: "0.43.1",
        updateCommand: "npm install -g @openai/codex@latest",
        status: "update_available",
        error: null,
      },
      {
        id: "runtime:local:claude",
        hostId: "local",
        hostName: "MacBook Pro",
        isHome: true,
        runtime: "claude",
        runtimeLabel: "Claude",
        currentVersion: "2.1.0",
        targetVersion: "2.2.0",
        updateCommand: "claude update",
        status: "update_available",
        error: null,
      },
      {
        id: "runtime:studio-mac:antigravity",
        hostId: "studio-mac",
        hostName: "studio-mac",
        isHome: false,
        runtime: "antigravity",
        runtimeLabel: "Antigravity",
        currentVersion: "1.8.0",
        targetVersion: "1.9.0",
        updateCommand: "antigravity update",
        status: "update_available",
        error: null,
      },
    ],
  };
}

function parseStringFilterList(value: unknown): ReadonlySet<string> | null {
  if (!Array.isArray(value)) return null;
  const out = new Set<string>();
  for (const entry of value) {
    const str = nonEmptyString(entry);
    if (str) out.add(str);
  }
  return out.size > 0 ? out : null;
}

export class FakeFleetUpdateController {
  private checkedAt: string;
  private checkingMore: boolean;
  private appAndServers: FleetAppOrServerUpdateItem[];
  private runtimes: FleetRuntimeUpdateItem[];

  constructor(initial?: FleetUpdateCheckResult) {
    const snapshot = initial ?? createDefaultFakeFleetUpdateSnapshot();
    this.checkedAt = snapshot.checkedAt;
    this.checkingMore = snapshot.checkingMore;
    this.appAndServers = snapshot.appAndServers.map((item) => ({ ...item }));
    this.runtimes = snapshot.runtimes.map((item) => ({ ...item }));
  }

  check(raw: Record<string, unknown>, nowIso: string): FleetUpdateCheckResult {
    this.checkedAt = nowIso;
    const hostFilter = parseStringFilterList(raw["hosts"]);
    const appAndServers = (
      hostFilter
        ? this.appAndServers.filter(
            (item) =>
              hostFilter.has(item.hostId) ||
              hostFilter.has(item.hostName) ||
              (item.sshHost !== undefined && hostFilter.has(item.sshHost)),
          )
        : this.appAndServers
    ).map((item) => ({ ...item }));
    const runtimes = (
      hostFilter
        ? this.runtimes.filter(
            (item) => hostFilter.has(item.hostId) || hostFilter.has(item.hostName),
          )
        : this.runtimes
    ).map((item) => ({ ...item }));

    return {
      checkedAt: this.checkedAt,
      checkingMore: this.checkingMore,
      appAndServers,
      runtimes,
    };
  }

  apply(raw: Record<string, unknown>): FleetUpdateApplyResult {
    const requestedIds: string[] = [];
    const seen = new Set<string>();

    const pushId = (candidate: unknown) => {
      const id = nonEmptyString(candidate);
      if (!id || seen.has(id)) return;
      seen.add(id);
      requestedIds.push(id);
    };

    if (Array.isArray(raw["serverIds"])) for (const id of raw["serverIds"]) pushId(id);
    if (Array.isArray(raw["runtimeIds"])) for (const id of raw["runtimeIds"]) pushId(id);

    const appIndexById = new Map<string, number>();
    for (let i = 0; i < this.appAndServers.length; i += 1) {
      const item = this.appAndServers[i];
      if (item) appIndexById.set(item.id, i);
    }
    const runtimeIndexById = new Map<string, number>();
    for (let i = 0; i < this.runtimes.length; i += 1) {
      const item = this.runtimes[i];
      if (item) runtimeIndexById.set(item.id, i);
    }

    const applyRank = (id: string): number => {
      if (appIndexById.has(id)) return 0;
      const runtimeIdx = runtimeIndexById.get(id);
      if (runtimeIdx !== undefined) {
        const runtimeItem = this.runtimes[runtimeIdx];
        if (runtimeItem && runtimeItem.runtime.toLowerCase() === "opencodex") {
          return runtimeItem.isHome === true ? 1 : 2;
        }
        return 3;
      }
      return 4;
    };

    const orderedIds = requestedIds
      .map((id, index) => ({ id, index, rank: applyRank(id) }))
      .sort((a, b) => a.rank - b.rank || a.index - b.index)
      .map((entry) => entry.id);

    const results: FleetUpdateApplyItemResult[] = [];
    for (const id of orderedIds) {
      const appIdx = appIndexById.get(id);
      if (appIdx !== undefined) {
        const item = this.appAndServers[appIdx];
        if (!item) continue;
        if (item.needsPrepare === true || item.status === "needs_prepare") {
          results.push({
            id: item.id,
            hostId: item.hostId,
            ok: false,
            status: "skipped",
            previousVersion: item.currentVersion ?? null,
            updatedVersion: item.currentVersion ?? null,
            error: "Host must be prepared before updating.",
          });
          continue;
        }
        if (item.status === "up_to_date") {
          results.push({
            id: item.id,
            hostId: item.hostId,
            ok: true,
            status: "skipped",
            previousVersion: item.currentVersion ?? null,
            updatedVersion: item.currentVersion ?? null,
            error: null,
          });
          continue;
        }
        const previousVersion = item.currentVersion ?? null;
        const updatedVersion = item.targetVersion ?? item.currentVersion ?? null;
        this.appAndServers[appIdx] = {
          ...item,
          currentVersion: updatedVersion,
          status: "up_to_date",
          needsPrepare: false,
          error: null,
        };
        results.push({
          id: item.id,
          hostId: item.hostId,
          ok: true,
          status: "succeeded",
          previousVersion,
          updatedVersion,
          error: null,
        });
        continue;
      }

      const runtimeIdx = runtimeIndexById.get(id);
      if (runtimeIdx !== undefined) {
        const item = this.runtimes[runtimeIdx];
        if (!item) continue;
        if (item.status === "up_to_date") {
          results.push({
            id: item.id,
            hostId: item.hostId,
            ok: true,
            status: "skipped",
            previousVersion: item.currentVersion ?? null,
            updatedVersion: item.currentVersion ?? null,
            error: null,
          });
          continue;
        }
        const previousVersion = item.currentVersion ?? null;
        const updatedVersion = item.targetVersion ?? item.currentVersion ?? null;
        this.runtimes[runtimeIdx] = {
          ...item,
          currentVersion: updatedVersion,
          status: "up_to_date",
          error: null,
        };
        results.push({
          id: item.id,
          hostId: item.hostId,
          ok: true,
          status: "succeeded",
          previousVersion,
          updatedVersion,
          error: null,
        });
        continue;
      }

      results.push({
        id,
        ok: false,
        status: "failed",
        error: "Update item not found.",
      });
    }

    return {
      results,
      openCodexOrderEnforced: true,
    };
  }

  syncOpenCodex(raw: Record<string, unknown>): OpenCodexSyncResult {
    const hostFilter = parseStringFilterList(raw["hostIds"]);
    const homeRuntime = this.runtimes.find(
      (item) => item.runtime.toLowerCase() === "opencodex" && item.isHome === true,
    );
    const homeApp = this.appAndServers.find((item) => item.isHome === true);
    const homeHost = homeRuntime?.hostName ?? homeApp?.hostName ?? "MacBook Pro";

    const childHosts = this.runtimes
      .filter((item) => item.runtime.toLowerCase() === "opencodex" && item.isHome !== true)
      .filter(
        (item) => !hostFilter || hostFilter.has(item.hostId) || hostFilter.has(item.hostName),
      )
      .map((item) => item.hostName);

    const syncedHosts =
      childHosts.length > 0
        ? [...new Set(childHosts)]
        : hostFilter
          ? [...hostFilter]
          : [];

    return {
      homeHost,
      syncedHosts,
      failedHosts: [],
      deferredHosts: [],
      unknownHosts: [],
      modelsLoaded: 14,
    };
  }

  prepareSshHost(raw: Record<string, unknown>): SshHostPrepareResult {
    const rawHost = nonEmptyString(raw["host"]);
    const rawHostId = nonEmptyString(raw["hostId"]);
    const targetKey = rawHost ?? rawHostId ?? "";

    const idx = this.appAndServers.findIndex(
      (item) =>
        (rawHost !== undefined &&
          (item.sshHost === rawHost || item.hostId === rawHost || item.hostName === rawHost)) ||
        (rawHostId !== undefined && item.hostId === rawHostId),
    );

    const matched = idx >= 0 ? this.appAndServers[idx] : undefined;
    const version = matched?.targetVersion ?? matched?.currentVersion ?? "0.25.0";

    if (matched && idx >= 0) {
      this.appAndServers[idx] = {
        ...matched,
        status: "up_to_date",
        needsPrepare: false,
        currentVersion: version,
        error: null,
      };
    }

    return {
      host: targetKey || matched?.sshHost || matched?.hostName || "unknown",
      status: "ready",
      stage: "verified",
      version,
      serverHealthy: true,
      providersDiagnosed: ["codex", "claude"],
      error: null,
    };
  }
}

// OpenCodex sync results (`opencodex_sync`). P1-03.1 adds the Children not synced this time (deferredHosts) and
// those whose answer never came (unknownHosts).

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
