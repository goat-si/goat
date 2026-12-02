// Shared, read-only parser for additive host-reported Home (quorum), Relay, Drain, and Control-Plane telemetry metadata.
// Strictly never invents bytes, caps, voter counts, drain states, or Home ownership when the host does not report them.
import type { FleetMachine, FleetSnapshot } from "@goat2/contracts-rs";

export type HostDrainState = "active" | "cordoned" | "draining" | "drained";

export type HostControlPlaneState =
  | "healthy"
  | "degraded"
  | "quorum_lost"
  | "no_leader"
  | "superseded"
  | "reconnecting"
  | "failed";

export interface HostControlPlaneMetadata {
  readonly state: HostControlPlaneState;
  readonly hasQuorum: boolean | null;
  readonly leaderNodeId: string | null;
  readonly leaderName: string | null;
  readonly voterCount: number | null;
  readonly voterNodeIds?: ReadonlyArray<string> | undefined;
  readonly raftServiceHealthy: boolean | null;
  readonly superseded: boolean;
  readonly error: string | null;
}

export interface HostHomeMetadata {
  readonly nodeId: string;
  readonly name: string;
  readonly voterCount: number;
  readonly voterNodeIds?: ReadonlyArray<string> | undefined;
  readonly healthy: boolean | null;
}

export interface HostRelayMetadata {
  readonly bytesToday: number;
  readonly capBytes: number | null;
  readonly perMachineBytes: ReadonlyMap<string, number>;
}

interface AdditiveFleetSnapshot {
  readonly home?: {
    readonly nodeId?: unknown;
    readonly name?: unknown;
    readonly voterCount?: unknown;
    readonly voterNodeIds?: unknown;
    readonly healthy?: unknown;
  };
  readonly relay?: {
    readonly bytesToday?: unknown;
    readonly capBytes?: unknown;
    readonly perMachineBytes?: unknown;
  };
  readonly drainStates?: unknown;
  readonly controlPlane?: {
    readonly state?: unknown;
    readonly healthy?: unknown;
    readonly hasQuorum?: unknown;
    readonly leaderNodeId?: unknown;
    readonly leaderName?: unknown;
    readonly voters?: unknown;
    readonly voterCount?: unknown;
    readonly voterNodeIds?: unknown;
    readonly raftServiceHealthy?: unknown;
    readonly superseded?: unknown;
    readonly error?: unknown;
  };
}

interface AdditiveFleetMachine {
  readonly relayBytesToday?: unknown;
  readonly drainState?: unknown;
  readonly status?: {
    readonly drainState?: unknown;
  };
}

function asNonNegativeFinite(value: unknown): number | null {
  return typeof value === "number" && Number.isFinite(value) && value >= 0 ? value : null;
}

function asNonEmptyString(value: unknown): string | null {
  return typeof value === "string" && value.trim().length > 0 ? value.trim() : null;
}

function asDrainState(value: unknown): HostDrainState | null {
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

function asControlPlaneState(value: unknown): HostControlPlaneState | null {
  if (typeof value !== "string") return null;
  switch (value.trim().toLowerCase()) {
    case "healthy":
    case "ok":
    case "active":
      return "healthy";
    case "degraded":
      return "degraded";
    case "quorum_lost":
    case "quorum-lost":
    case "lost_quorum":
    case "no_quorum":
      return "quorum_lost";
    case "no_leader":
    case "no-leader":
    case "leader_unavailable":
      return "no_leader";
    case "superseded":
      return "superseded";
    case "reconnecting":
      return "reconnecting";
    case "failed":
    case "error":
    case "unhealthy":
      return "failed";
    default:
      return null;
  }
}

function asStringList(value: unknown): ReadonlyArray<string> | undefined {
  if (!Array.isArray(value)) return undefined;
  return value.filter((item): item is string => typeof item === "string" && item.trim().length > 0);
}

/**
 * Reads host-reported Home / quorum metadata if present on the snapshot.
 * Returns null when the host has not reported Home metadata (never fabricates voters or leader).
 */
export function readHostHomeMetadata(snapshot: FleetSnapshot | null): HostHomeMetadata | null {
  if (snapshot === null) return null;
  const additive = snapshot as FleetSnapshot & AdditiveFleetSnapshot;
  const raw = additive.home;
  if (raw === undefined || raw === null || typeof raw !== "object") return null;

  const nodeId = asNonEmptyString(raw.nodeId);
  if (nodeId === null) return null;

  const matchedMachine = snapshot.machines.find((m) => m.status.machine.nodeId === nodeId);
  const name = asNonEmptyString(raw.name) ?? matchedMachine?.status.machine.name ?? nodeId;
  const voterNodeIds = Array.isArray(raw.voterNodeIds)
    ? raw.voterNodeIds.filter((item): item is string => typeof item === "string" && item.trim().length > 0)
    : undefined;
  const rawCount = asNonNegativeFinite(raw.voterCount);
  const voterCount = rawCount !== null ? Math.floor(rawCount) : voterNodeIds !== undefined ? voterNodeIds.length : null;
  if (voterCount === null) return null;

  const healthy = typeof raw.healthy === "boolean" ? raw.healthy : null;
  return {
    nodeId,
    name,
    voterCount,
    ...(voterNodeIds !== undefined ? { voterNodeIds } : {}),
    healthy,
  };
}

/**
 * Reads host-reported relay traffic metadata if present on the snapshot or machine entries.
 * Returns null when no host relay telemetry is present (never fabricates bytes or caps).
 */
export function readHostRelayMetadata(snapshot: FleetSnapshot | null): HostRelayMetadata | null {
  if (snapshot === null) return null;
  const additive = snapshot as FleetSnapshot & AdditiveFleetSnapshot;
  const raw = additive.relay;

  const perMachineBytes = new Map<string, number>();
  let anyMachineReported = false;

  if (raw !== undefined && raw !== null && typeof raw === "object") {
    if (raw.perMachineBytes !== undefined && raw.perMachineBytes !== null && typeof raw.perMachineBytes === "object") {
      for (const [id, val] of Object.entries(raw.perMachineBytes as Record<string, unknown>)) {
        const bytes = asNonNegativeFinite(val);
        if (bytes !== null) {
          perMachineBytes.set(id, bytes);
          anyMachineReported = true;
        }
      }
    }
  }

  for (const machine of snapshot.machines) {
    const id = machine.status.machine.nodeId;
    if (perMachineBytes.has(id)) continue;
    const rawBytes = asNonNegativeFinite((machine as FleetMachine & AdditiveFleetMachine).relayBytesToday);
    if (rawBytes !== null) {
      perMachineBytes.set(id, rawBytes);
      anyMachineReported = true;
    }
  }

  const rawTotal = raw !== undefined && raw !== null && typeof raw === "object"
    ? asNonNegativeFinite(raw.bytesToday)
    : null;
  const rawCap = raw !== undefined && raw !== null && typeof raw === "object"
    ? asNonNegativeFinite(raw.capBytes)
    : null;

  if (rawTotal === null && !anyMachineReported) return null;

  let summed = 0;
  for (const value of perMachineBytes.values()) summed += value;

  return {
    bytesToday: rawTotal ?? summed,
    capBytes: rawCap !== null && rawCap > 0 ? rawCap : null,
    perMachineBytes,
  };
}

/** Usage fraction [0..∞) against host-reported cap, or null when no cap is reported. */
export function relayCapRatio(relay: HostRelayMetadata | null): number | null {
  if (relay === null || relay.capBytes === null || relay.capBytes <= 0) return null;
  return relay.bytesToday / relay.capBytes;
}

/** Relay cap detail stays hidden until usage reaches 80% of the host-reported cap. */
export function shouldShowRelayCap(relay: HostRelayMetadata | null): boolean {
  const ratio = relayCapRatio(relay);
  return ratio !== null && ratio >= 0.8;
}

const KIB = 1024;
const MIB = 1024 ** 2;
const GIB = 1024 ** 3;

export function formatRelayBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  if (bytes < KIB) return `${Math.round(bytes)} B`;
  if (bytes < MIB) return `${Math.round(bytes / KIB)} KB`;
  if (bytes < GIB) {
    const mb = bytes / MIB;
    return `${mb >= 100 ? Math.round(mb) : Math.round(mb * 10) / 10} MB`;
  }
  const gb = bytes / GIB;
  return `${gb >= 10 ? Math.round(gb * 10) / 10 : Math.round(gb * 100) / 100} GB`;
}

/**
 * Reads host-reported drainState per machine from the FleetSnapshot.
 * Checks machine.drainState, machine.status.drainState, and snapshot.drainStates[nodeId].
 * Never fabricates a non-active state when the host does not report one.
 */
export function readHostDrainStates(snapshot: FleetSnapshot | null): ReadonlyMap<string, HostDrainState> {
  const result = new Map<string, HostDrainState>();
  if (snapshot === null) return result;
  const additive = snapshot as FleetSnapshot & AdditiveFleetSnapshot;
  const rawMap =
    additive.drainStates !== undefined &&
    additive.drainStates !== null &&
    typeof additive.drainStates === "object"
      ? (additive.drainStates as Record<string, unknown>)
      : null;

  if (rawMap !== null) {
    for (const [nodeId, val] of Object.entries(rawMap)) {
      const parsed = asDrainState(val);
      if (parsed !== null && nodeId.trim().length > 0) {
        result.set(nodeId, parsed);
      }
    }
  }

  for (const machine of snapshot.machines) {
    const id = machine.status.machine.nodeId;
    const ext = machine as FleetMachine & AdditiveFleetMachine;
    const machineLevel = asDrainState(ext.drainState);
    const statusLevel = asDrainState(ext.status?.drainState);
    const resolved = machineLevel ?? statusLevel;
    if (resolved !== null) {
      result.set(id, resolved);
    }
  }

  return result;
}

/**
 * Reads additive host-reported Raft/control-plane health from the FleetSnapshot.
 * Checks snapshot.controlPlane first, falling back to snapshot.home.healthy when present.
 * Returns null when the host does not report control-plane health (never fabricates degradation).
 */
export function readHostControlPlaneMetadata(
  snapshot: FleetSnapshot | null,
): HostControlPlaneMetadata | null {
  if (snapshot === null) return null;
  const additive = snapshot as FleetSnapshot & AdditiveFleetSnapshot;
  const raw = additive.controlPlane;

  if (raw !== undefined && raw !== null && typeof raw === "object") {
    const hasQuorum = typeof raw.hasQuorum === "boolean" ? raw.hasQuorum : null;
    const raftServiceHealthy =
      typeof raw.raftServiceHealthy === "boolean" ? raw.raftServiceHealthy : null;
    const superseded = raw.superseded === true;
    const error = asNonEmptyString(raw.error);
    const leaderNodeId = asNonEmptyString(raw.leaderNodeId);
    const matchedLeader =
      leaderNodeId === null
        ? undefined
        : snapshot.machines.find((m) => m.status.machine.nodeId === leaderNodeId);
    const leaderName =
      asNonEmptyString(raw.leaderName) ?? matchedLeader?.status.machine.name ?? leaderNodeId;
    const voterNodeIds = asStringList(raw.voterNodeIds) ?? asStringList(raw.voters);
    const rawCount =
      asNonNegativeFinite(raw.voterCount) ??
      (typeof raw.voters === "number" ? asNonNegativeFinite(raw.voters) : null);
    const voterCount =
      rawCount !== null
        ? Math.floor(rawCount)
        : voterNodeIds !== undefined
          ? voterNodeIds.length
          : null;

    const explicitState = asControlPlaneState(raw.state);
    let state: HostControlPlaneState;
    if (explicitState !== null) {
      state = explicitState;
    } else if (superseded) {
      state = "superseded";
    } else if (hasQuorum === false) {
      state = "quorum_lost";
    } else if (raftServiceHealthy === false) {
      state = "reconnecting";
    } else if (error !== null) {
      state = "failed";
    } else if (raw.healthy === false) {
      state = "degraded";
    } else if (leaderNodeId === null && voterCount !== null && voterCount > 0 && hasQuorum !== true) {
      state = "no_leader";
    } else {
      state = "healthy";
    }

    return {
      state,
      hasQuorum,
      leaderNodeId,
      leaderName,
      voterCount,
      ...(voterNodeIds !== undefined ? { voterNodeIds } : {}),
      raftServiceHealthy,
      superseded: superseded || state === "superseded",
      error,
    };
  }

  const home = readHostHomeMetadata(snapshot);
  if (home === null || home.healthy === null) return null;

  return {
    state: home.healthy ? "healthy" : "degraded",
    hasQuorum: home.healthy,
    leaderNodeId: home.nodeId,
    leaderName: home.name,
    voterCount: home.voterCount,
    ...(home.voterNodeIds !== undefined ? { voterNodeIds: home.voterNodeIds } : {}),
    raftServiceHealthy: home.healthy,
    superseded: false,
    error: null,
  };
}

/** True when host-reported control-plane metadata indicates quorum loss, error, or degradation. */
export function isControlPlaneDegraded(cp: HostControlPlaneMetadata | null): boolean {
  if (cp === null) return false;
  return (
    cp.state !== "healthy" ||
    cp.hasQuorum === false ||
    cp.raftServiceHealthy === false ||
    cp.superseded ||
    cp.error !== null
  );
}
