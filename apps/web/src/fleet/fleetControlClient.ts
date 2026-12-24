// Live host HTTP client for Fleet drain-state hydration/mutations (`/api/fleet/*`) and `/health` control-plane status.
// Gracefully no-ops in fake-host / demo / unit-test environments where `hostHttpBase()` returns null.
import { useEffect, useState } from "react";
import type { FleetMachine, FleetSnapshot, MachineDecommissionOptions, MachineDecommissionRecord } from "@goat2/contracts-rs";
import { visibleInterval } from "../lib/visibleInterval.ts";
import { hostAuthToken, hostHttpBase } from "../host/hostHttpBase.ts";
import {
  parseHostControlPlaneHealth,
  type HostControlPlaneMetadata,
  type HostDrainState,
} from "./fleetControlMeta.ts";
import {
  fetchDecommissions,
  isDecommissionActive,
  requestDecommission,
  type DecommissionAction,
} from "./fleetDecommissionClient.ts";

export interface FleetHostHttpConfig {
  readonly baseUrl: string;
  readonly token: string;
}

export interface FleetDrainStateResponse {
  readonly drainStates: Readonly<Record<string, HostDrainState>>;
  readonly corrupt: boolean;
  readonly corruptReason: string | null;
}

export type FleetDrainMutationAction = "cordon" | "uncordon" | "drain" | "complete-drain";

export interface FleetDrainMutationResult {
  readonly nodeId: string;
  readonly drainState: HostDrainState;
  readonly scope?: "local" | "fleet" | "outbound_only";
  readonly fleetWide?: boolean;
  readonly fallbackReason?: "remote_outdated" | "peer_unreachable" | "unknown_outcome";
  /** The machine itself changed, but this machine could not drop its own earlier exclusion of it (#4438). */
  readonly localExclusionKept?: boolean;
}

type FetchLike = typeof fetch;

/** How often a live host's drain states are re-read while any machine is draining (draining -> drained/active). */
export const FLEET_DRAINING_REFRESH_MS = 5_000;

function parseDrainStateValue(value: unknown): HostDrainState | null {
  if (typeof value !== "string") return null;
  switch (value.trim().toLowerCase()) {
    case "active":
      return "active";
    case "cordoned":
      return "cordoned";
    case "draining":
      return "draining";
    case "drained":
      return "drained";
    default:
      return null;
  }
}

/** Resolves live host HTTP origin + bearer UI token from preload `window.goat2Host` or `?host=&token=`. */
export function resolveHostHttpConfig(
  loc: Location | undefined = typeof window !== "undefined" ? window.location : undefined,
): FleetHostHttpConfig | null {
  const baseUrl = hostHttpBase(loc);
  if (baseUrl === null) return null;
  const token = (hostAuthToken(loc) ?? "").trim();
  return { baseUrl, token };
}

function authHeaders(token: string, jsonBody = false): Record<string, string> {
  const headers: Record<string, string> = {};
  if (token.length > 0) {
    headers.Authorization = `Bearer ${token}`;
  }
  if (jsonBody) {
    headers["Content-Type"] = "application/json";
  }
  return headers;
}

/** Fetches authoritative per-node drain states from `GET /api/fleet/drain-state`. Returns null on network/auth failure. */
export async function fetchFleetDrainStates(
  config: FleetHostHttpConfig,
  fetchImpl: FetchLike = globalThis.fetch,
): Promise<FleetDrainStateResponse | null> {
  if (typeof fetchImpl !== "function") return null;
  try {
    const res = await fetchImpl(`${config.baseUrl}/api/fleet/drain-state`, {
      method: "GET",
      headers: authHeaders(config.token),
    });
    if (!res.ok) return null;
    const body = (await res.json()) as Record<string, unknown>;
    const rawMap =
      body.drainStates !== undefined && body.drainStates !== null && typeof body.drainStates === "object"
        ? (body.drainStates as Record<string, unknown>)
        : {};
    const drainStates: Record<string, HostDrainState> = {};
    for (const [nodeId, rawVal] of Object.entries(rawMap)) {
      const parsed = parseDrainStateValue(rawVal);
      if (parsed !== null && nodeId.trim().length > 0) {
        drainStates[nodeId] = parsed;
      }
    }
    const corrupt = body.corrupt === true;
    const corruptReason =
      typeof body.corruptReason === "string" && body.corruptReason.trim().length > 0
        ? body.corruptReason.trim()
        : null;
    return { drainStates, corrupt, corruptReason };
  } catch {
    return null;
  }
}

/** Fetches Raft control-plane health from `GET /health`. Returns null when disabled, unavailable, or unreachable. */
export async function fetchControlPlaneHealth(
  config: FleetHostHttpConfig,
  machines: ReadonlyArray<FleetMachine> = [],
  fetchImpl: FetchLike = globalThis.fetch,
): Promise<HostControlPlaneMetadata | null> {
  if (typeof fetchImpl !== "function") return null;
  try {
    const res = await fetchImpl(`${config.baseUrl}/health`, { method: "GET" });
    if (!res.ok) return null;
    const body = (await res.json()) as Record<string, unknown>;
    return parseHostControlPlaneHealth(body.controlPlane, machines);
  } catch {
    return null;
  }
}

function extractMutationError(body: unknown, status: number): string {
  if (body !== null && typeof body === "object") {
    const obj = body as Record<string, unknown>;
    const err = obj.error;
    if (err !== null && typeof err === "object") {
      const errObj = err as Record<string, unknown>;
      if (typeof errObj.message === "string" && errObj.message.trim().length > 0) {
        return errObj.message.trim();
      }
      if (typeof errObj.reason === "string" && errObj.reason.trim().length > 0) {
        return errObj.reason.trim();
      }
    }
    if (typeof obj.status === "string" && obj.status === "needs_human") {
      return "manual approval required";
    }
  }
  return `HTTP ${status}`;
}

/** What a per-host notice says after a drain change only this machine applied (#4438). */
export type FleetFallbackNotice = "older" | "unreachable" | "local_resume" | "local_kept";

/** The notice for a drain answer: none when the machine itself changed; a hub-local resume says the rest of the fleet may still skip it. */
export function fallbackNoticeOf(result: FleetDrainMutationResult): FleetFallbackNotice | undefined {
  if (result.localExclusionKept === true) return "local_kept";
  if (result.fleetWide !== false) return undefined;
  if (result.drainState === "active") return "local_resume";
  return result.fallbackReason === "remote_outdated" ? "older" : "unreachable";
}

/** Sends a UI-token-authenticated drain-state mutation to `POST /api/fleet/{cordon|uncordon|drain|complete-drain}`. */
export async function mutateFleetDrainState(
  config: FleetHostHttpConfig,
  action: FleetDrainMutationAction,
  nodeId: string,
  fetchImpl: FetchLike = globalThis.fetch,
): Promise<FleetDrainMutationResult> {
  if (typeof fetchImpl !== "function") {
    throw new Error("Host HTTP transport unavailable");
  }
  const res = await fetchImpl(`${config.baseUrl}/api/fleet/${action}`, {
    method: "POST",
    headers: authHeaders(config.token, true),
    body: JSON.stringify({ nodeId }),
  });
  let body: unknown = null;
  try {
    body = await res.json();
  } catch {
    body = null;
  }
  if (!res.ok) {
    throw new Error(extractMutationError(body, res.status));
  }
  if (body !== null && typeof body === "object") {
    const obj = body as Record<string, unknown>;
    if (obj.status === "error" || obj.status === "needs_human") {
      throw new Error(extractMutationError(obj, res.status));
    }
    const payload =
      obj.value !== undefined && obj.value !== null && typeof obj.value === "object"
        ? (obj.value as Record<string, unknown>)
        : obj;
    const drainState =
      parseDrainStateValue(payload.drainState) ??
      (action === "cordon" ? "cordoned" : action === "uncordon" ? "active" : action === "complete-drain" ? "drained" : "draining");
    const resolvedNodeId =
      typeof payload.nodeId === "string" && payload.nodeId.trim().length > 0 ? payload.nodeId.trim() : nodeId;
    const scope = payload.scope === "local" || payload.scope === "fleet" || payload.scope === "outbound_only" ? payload.scope : undefined;
    const fallbackReason = payload.fallbackReason === "remote_outdated" || payload.fallbackReason === "peer_unreachable" || payload.fallbackReason === "unknown_outcome" ? payload.fallbackReason : undefined;
    return { nodeId: resolvedNodeId, drainState, ...(scope !== undefined ? { scope } : {}), ...(typeof payload.fleetWide === "boolean" ? { fleetWide: payload.fleetWide } : {}), ...(fallbackReason !== undefined ? { fallbackReason } : {}), ...(payload.localExclusionKept === true ? { localExclusionKept: true } : {}) };
  }
  return {
    nodeId,
    drainState:
      action === "cordon" ? "cordoned" : action === "uncordon" ? "active" : action === "complete-drain" ? "drained" : "draining",
  };
}

export async function mutateFleetVisibility(config: FleetHostHttpConfig, nodeId: string, hidden: boolean, fetchImpl: FetchLike = globalThis.fetch): Promise<void> {
  const res = await fetchImpl(`${config.baseUrl}/api/fleet/${hidden ? "hide" : "unhide"}`, {
    method: "POST", headers: authHeaders(config.token, true), body: JSON.stringify({ nodeId }),
  });
  const body: unknown = await res.json();
  if (!res.ok || (body !== null && typeof body === "object" && ["error", "needs_human"].includes(String((body as Record<string, unknown>).status)))) {
    throw new Error(extractMutationError(body, res.status));
  }
}

export interface FleetHubMutationOptions {
  readonly confirmSwitch?: boolean;
  readonly confirmTakeover?: boolean;
}

export interface FleetHubMutationResult {
  readonly homeNodeId: string;
  readonly previousHomeNodeId?: string;
  readonly alreadyHome: boolean;
  readonly leaderTransferRequested: boolean;
  readonly handoverPending: boolean;
}

function parseHubMutationResult(body: unknown, fallbackNodeId: string): FleetHubMutationResult {
  const obj = body !== null && typeof body === "object" ? (body as Record<string, unknown>) : {};
  const payload =
    obj.value !== undefined && obj.value !== null && typeof obj.value === "object"
      ? (obj.value as Record<string, unknown>)
      : obj;
  const homeNodeId =
    typeof payload.homeNodeId === "string" && payload.homeNodeId.trim().length > 0
      ? payload.homeNodeId.trim()
      : fallbackNodeId;
  const previousHomeNodeId =
    typeof payload.previousHomeNodeId === "string" && payload.previousHomeNodeId.trim().length > 0
      ? payload.previousHomeNodeId.trim()
      : undefined;
  return {
    homeNodeId,
    ...(previousHomeNodeId !== undefined ? { previousHomeNodeId } : {}),
    alreadyHome: payload.alreadyHome === true,
    leaderTransferRequested: payload.leaderTransferRequested === true,
    handoverPending: payload.handoverPending === true,
  };
}

/** Promotes a voting machine to Hub (Home) via `POST /api/fleet/home`. */
export async function mutateFleetHome(
  config: FleetHostHttpConfig,
  nodeId: string,
  options: FleetHubMutationOptions = {},
  fetchImpl: FetchLike = globalThis.fetch,
): Promise<FleetHubMutationResult> {
  if (typeof fetchImpl !== "function") {
    throw new Error("Host HTTP transport unavailable");
  }
  const res = await fetchImpl(`${config.baseUrl}/api/fleet/home`, {
    method: "POST",
    headers: authHeaders(config.token, true),
    body: JSON.stringify({
      nodeId,
      ...(options.confirmSwitch ? { confirmSwitch: true } : {}),
      ...(options.confirmTakeover ? { confirmTakeover: true } : {}),
    }),
  });
  let body: unknown = null;
  try {
    body = await res.json();
  } catch {
    body = null;
  }
  if (!res.ok || (body !== null && typeof body === "object" && ["error", "needs_human"].includes(String((body as Record<string, unknown>).status)))) {
    throw new Error(extractMutationError(body, res.status));
  }
  return parseHubMutationResult(body, nodeId);
}

/** Steps down leadership on the current Hub leader via `POST /api/fleet/home/step-down`. */
export async function stepDownFleetHome(
  config: FleetHostHttpConfig,
  targetNodeId?: string,
  fetchImpl: FetchLike = globalThis.fetch,
): Promise<FleetHubMutationResult> {
  if (typeof fetchImpl !== "function") {
    throw new Error("Host HTTP transport unavailable");
  }
  const res = await fetchImpl(`${config.baseUrl}/api/fleet/home/step-down`, {
    method: "POST",
    headers: authHeaders(config.token, true),
    body: JSON.stringify(targetNodeId ? { targetNodeId } : {}),
  });
  let body: unknown = null;
  try {
    body = await res.json();
  } catch {
    body = null;
  }
  if (!res.ok || (body !== null && typeof body === "object" && ["error", "needs_human"].includes(String((body as Record<string, unknown>).status)))) {
    throw new Error(extractMutationError(body, res.status));
  }
  return parseHubMutationResult(body, targetNodeId ?? "");
}

export interface FleetVoterMutationOptions {
  readonly confirmShrink?: boolean;
}

export interface FleetVoterMutationResult {
  readonly voterNodeIds: ReadonlyArray<string>;
  readonly learnerNodeIds: ReadonlyArray<string>;
  readonly previousVoterNodeIds: ReadonlyArray<string>;
  readonly changed: boolean;
}

function parseVoterMutationResult(body: unknown, fallbackVoterIds: ReadonlyArray<string>): FleetVoterMutationResult {
  const obj = body !== null && typeof body === "object" ? (body as Record<string, unknown>) : {};
  const payload =
    obj.value !== undefined && obj.value !== null && typeof obj.value === "object"
      ? (obj.value as Record<string, unknown>)
      : obj;
  const readIds = (raw: unknown): ReadonlyArray<string> =>
    Array.isArray(raw) ? raw.filter((x): x is string => typeof x === "string" && x.trim().length > 0) : [];
  const voterNodeIds = readIds(payload.voterNodeIds);
  return {
    voterNodeIds: voterNodeIds.length > 0 ? voterNodeIds : fallbackVoterIds,
    learnerNodeIds: readIds(payload.learnerNodeIds),
    previousVoterNodeIds: readIds(payload.previousVoterNodeIds),
    changed: payload.changed === true,
  };
}

/** Updates the Raft voter set (`1`, `3`, or `5` machines) via `POST /api/fleet/voters`. */
export async function mutateFleetVoters(
  config: FleetHostHttpConfig,
  voterNodeIds: ReadonlyArray<string>,
  options: FleetVoterMutationOptions = {},
  fetchImpl: FetchLike = globalThis.fetch,
): Promise<FleetVoterMutationResult> {
  if (typeof fetchImpl !== "function") {
    throw new Error("Host HTTP transport unavailable");
  }
  const res = await fetchImpl(`${config.baseUrl}/api/fleet/voters`, {
    method: "POST",
    headers: authHeaders(config.token, true),
    body: JSON.stringify({
      voterNodeIds,
      ...(options.confirmShrink ? { confirmShrink: true } : {}),
    }),
  });
  let body: unknown = null;
  try {
    body = await res.json();
  } catch {
    body = null;
  }
  if (!res.ok || (body !== null && typeof body === "object" && ["error", "needs_human"].includes(String((body as Record<string, unknown>).status)))) {
    throw new Error(extractMutationError(body, res.status));
  }
  return parseVoterMutationResult(body, voterNodeIds);
}

export interface LiveFleetHubCallbacks {
  readonly onSetHome: (machine: FleetMachine, options?: FleetHubMutationOptions) => Promise<FleetHubMutationResult>;
  readonly onStepDown: (targetNodeId?: string) => Promise<FleetHubMutationResult>;
  readonly onSetVoters: (
    voterNodeIds: ReadonlyArray<string>,
    options?: FleetVoterMutationOptions,
  ) => Promise<FleetVoterMutationResult>;
}

/**
 * Returns live host Hub mutation callbacks when connected to a real host (`resolveHostHttpConfig() !== null`),
 * or `null` in fake-host / unit-test mode so transfer buttons stay honestly disabled without a host.
 */
export function resolveLiveFleetHubCallbacks(): LiveFleetHubCallbacks | null {
  const httpConfig = resolveHostHttpConfig();
  if (httpConfig === null) return null;
  return {
    onSetHome: (machine, options) => mutateFleetHome(httpConfig, machine.status.machine.nodeId, options),
    onStepDown: (targetNodeId) => stepDownFleetHome(httpConfig, targetNodeId),
    onSetVoters: (voterNodeIds, options) => mutateFleetVoters(httpConfig, voterNodeIds, options),
  };
}

const mergedSnapshotCache = new WeakMap<
  FleetSnapshot,
  {
    readonly drainStates: Readonly<Record<string, HostDrainState>>;
    readonly merged: FleetSnapshot;
  }
>();

/** Merges authoritative `/api/fleet/drain-state` entries into a FleetSnapshot additively without mutating the input. */
export function mergeSnapshotDrainStates(
  snapshot: FleetSnapshot | null,
  drainStates: Readonly<Record<string, HostDrainState>> | null,
): FleetSnapshot | null {
  if (snapshot === null || drainStates === null) return snapshot;
  const cached = mergedSnapshotCache.get(snapshot);
  if (cached !== undefined && cached.drainStates === drainStates) {
    return cached.merged;
  }
  const merged = {
    ...snapshot,
    drainStates,
  } as FleetSnapshot;
  mergedSnapshotCache.set(snapshot, { drainStates, merged });
  return merged;
}

export interface FleetControlSyncResult {
  readonly snapshot: FleetSnapshot | null;
  /** The host answered GET /api/fleet/drain-state at least once: a machine missing from it is active, not unknown. */
  readonly drainStatesKnown: boolean;
  readonly controlPlane: HostControlPlaneMetadata | null | undefined;
  readonly onCordonMachine: ((machineId: string, cordoned: boolean) => Promise<void>) | undefined;
  readonly onDrainMachine: ((machineId: string, draining: boolean) => Promise<void>) | undefined;
  readonly onHideMachine: ((machineId: string, hidden: boolean) => Promise<void>) | undefined;
  readonly fallbackNotices: Readonly<Record<string, FleetFallbackNotice | undefined>>;
  /** Finishes a draining machine (`POST /api/fleet/complete-drain`); rejects with the host's reason when refused. */
  readonly onCompleteDrain: ((machineId: string) => Promise<void>) | undefined;
  readonly onRetryControlPlane: (() => void) | undefined;
  /** The host's machine decommissions by device id (#4437). */
  readonly decommissions: Readonly<Record<string, MachineDecommissionRecord>>;
  /** Previews, runs or aborts a machine's decommission; resolves with its record. */
  readonly onDecommission:
    | ((machineId: string, options: MachineDecommissionOptions, action: DecommissionAction) => Promise<MachineDecommissionRecord>)
    | undefined;
}

/**
 * Synchronizes live host `/api/fleet/drain-state` and `/health` control-plane status for `FleetMode`.
 * Safely no-ops when connected to the in-page fake host (`resolveHostHttpConfig() === null`).
 */
export function useFleetControlSync(
  snapshot: FleetSnapshot | null,
  live: boolean,
): FleetControlSyncResult {
  const httpConfig = resolveHostHttpConfig();
  const baseUrl = httpConfig?.baseUrl ?? null;
  const token = httpConfig?.token ?? "";
  const [drainStates, setDrainStates] = useState<Readonly<Record<string, HostDrainState>> | null>(null);
  const [controlPlane, setControlPlane] = useState<HostControlPlaneMetadata | null>(null);
  const [refreshTick, setRefreshTick] = useState(0);
  const [fallbackNotices, setFallbackNotices] = useState<Readonly<Record<string, FleetFallbackNotice | undefined>>>({});
  const [decommissions, setDecommissions] = useState<Readonly<Record<string, MachineDecommissionRecord>>>({});

  const machineIdsKey = snapshot?.machines.map((m) => m.status.machine.nodeId).join("\0") ?? "";
  const anyDecommissioning = Object.values(decommissions).some((r) => isDecommissionActive(r.state));
  const anyDraining = (drainStates !== null && Object.values(drainStates).includes("draining")) || anyDecommissioning;

  // oxlint-disable-next-line goat/react-effect-budget -- syncs live host /api/fleet/drain-state and /health control-plane status when FleetMode connects, machine membership changes, or user refreshes
  useEffect(() => {
    if (baseUrl === null || !live) return;
    let cancelled = false;
    const config: FleetHostHttpConfig = { baseUrl, token };
    const machines = snapshot?.machines ?? [];

    void Promise.all([
      fetchFleetDrainStates(config),
      fetchControlPlaneHealth(config, machines),
      fetchDecommissions(config),
    ]).then(([drainRes, cpRes, decRes]) => {
      if (cancelled) return;
      if (drainRes !== null) {
        setDrainStates(drainRes.drainStates);
      }
      if (decRes !== null) setDecommissions(decRes);
      setControlPlane(cpRes);
    });

    return () => {
      cancelled = true;
    };
  }, [baseUrl, token, live, machineIdsKey, refreshTick]);

  // oxlint-disable-next-line goat/react-effect-budget -- polls live host /api/fleet/drain-state (and decommissions) on a fixed interval only while a machine is draining or decommissioning, cleared when none is or on unmount
  useEffect(() => {
    if (baseUrl === null || !live || !anyDraining) return;
    let cancelled = false;
    const config: FleetHostHttpConfig = { baseUrl, token };
    const stopPolling = visibleInterval(() => {
      void fetchFleetDrainStates(config).then((drainRes) => {
        if (cancelled || drainRes === null) return;
        setDrainStates(drainRes.drainStates);
      });
      void fetchDecommissions(config).then((decRes) => {
        if (cancelled || decRes === null) return;
        setDecommissions(decRes);
      });
    }, FLEET_DRAINING_REFRESH_MS);
    return () => {
      cancelled = true;
      stopPolling();
    };
  }, [baseUrl, token, live, anyDraining]);

  if (httpConfig === null) {
    return {
      snapshot,
      drainStatesKnown: false,
      controlPlane: undefined,
      onCordonMachine: undefined,
      onDrainMachine: undefined,
      onHideMachine: undefined,
      fallbackNotices,
      onCompleteDrain: undefined,
      onRetryControlPlane: undefined,
      decommissions,
      onDecommission: undefined,
    };
  }

  const applyMutation = async (action: FleetDrainMutationAction, machineId: string): Promise<void> => {
    const result = await mutateFleetDrainState(httpConfig, action, machineId);
    setFallbackNotices((current) => ({ ...current, [machineId]: fallbackNoticeOf(result) }));
    setDrainStates((current) => {
      const next: Record<string, HostDrainState> = { ...(current ?? {}) };
      if (result.drainState === "active") {
        delete next[machineId];
      } else {
        next[machineId] = result.drainState;
      }
      return next;
    });
    setRefreshTick((n) => n + 1);
  };

  const onCordonMachine = (machineId: string, cordoned: boolean): Promise<void> =>
    applyMutation(cordoned ? "cordon" : "uncordon", machineId);

  const onDrainMachine = (machineId: string, draining: boolean): Promise<void> =>
    applyMutation(draining ? "drain" : "uncordon", machineId);

  const onCompleteDrain = (machineId: string): Promise<void> => applyMutation("complete-drain", machineId);

  const onRetryControlPlane = () => {
    setRefreshTick((n) => n + 1);
  };

  return {
    snapshot: mergeSnapshotDrainStates(snapshot, drainStates),
    drainStatesKnown: drainStates !== null,
    controlPlane,
    onCordonMachine,
    onDrainMachine,
    onHideMachine: (machineId, hidden) => mutateFleetVisibility(httpConfig, machineId, hidden),
    fallbackNotices,
    onCompleteDrain,
    onRetryControlPlane,
    decommissions,
    onDecommission: async (machineId, options, action) => {
      const record = await requestDecommission(httpConfig, machineId, options, action);
      if (!record.dryRun) {
        setDecommissions((current) => ({ ...current, [machineId]: record }));
        setRefreshTick((n) => n + 1);
      }
      return record;
    },
  };
}
