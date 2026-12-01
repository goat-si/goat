// Shared, read-only parser for additive host-reported Home (quorum) and Relay telemetry metadata.
// Strictly never invents bytes, caps, voter counts, or Home ownership when the host does not report them.
import type { FleetMachine, FleetSnapshot } from "@goat2/contracts-rs";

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
}

interface AdditiveFleetMachine {
  readonly relayBytesToday?: unknown;
}

function asNonNegativeFinite(value: unknown): number | null {
  return typeof value === "number" && Number.isFinite(value) && value >= 0 ? value : null;
}

function asNonEmptyString(value: unknown): string | null {
  return typeof value === "string" && value.trim().length > 0 ? value.trim() : null;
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
