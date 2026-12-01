// Local machine configuration store and derived Home / Relay view helpers for Settings › Machines.
import type { FleetAlert, FleetMachine } from "@goat2/contracts-rs";

const STORAGE_KEY = "goat2:machines.prefs.v1";

export const DEFAULT_RELAY_CAP_BYTES = 10 * 1024 * 1024 * 1024;
export const RELAY_CAP_VISIBILITY_THRESHOLD = 0.8;
const MIB = 1024 * 1024;
const GIB = 1024 * 1024 * 1024;

export interface MachineLocalPrefs {
  readonly runAgents: boolean;
  readonly allowConnections: boolean;
}

export interface MachinesPrefsState {
  readonly byNodeId: Readonly<Record<string, MachineLocalPrefs>>;
  readonly designatedHomeNodeId: string | null;
}

export interface RelayMachineUsage {
  readonly nodeId: string;
  readonly name: string;
  readonly path: "local" | "direct" | "relay";
  readonly usedBytes: number;
}

export interface RelayUsageOverride {
  readonly usedBytes: number;
  readonly capBytes?: number;
  readonly perMachine?: ReadonlyArray<{
    readonly nodeId: string;
    readonly name: string;
    readonly usedBytes: number;
    readonly path?: "local" | "direct" | "relay";
  }>;
}

export interface RelaySummaryView {
  readonly usedBytes: number;
  readonly usedMb: number;
  readonly capBytes: number;
  readonly capGb: string;
  readonly ratio: number;
  readonly percent: number;
  readonly showCap: boolean;
  readonly perMachine: ReadonlyArray<RelayMachineUsage>;
}

const DEFAULT_MACHINE_PREFS: MachineLocalPrefs = {
  runAgents: true,
  allowConnections: true,
};

const EMPTY_STATE: MachinesPrefsState = {
  byNodeId: {},
  designatedHomeNodeId: null,
};

function loadPrefsState(): MachinesPrefsState {
  if (typeof localStorage === "undefined") return EMPTY_STATE;
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (!raw) return EMPTY_STATE;
    const parsed: unknown = JSON.parse(raw);
    if (typeof parsed !== "object" || parsed === null) return EMPTY_STATE;
    const rec = parsed as Record<string, unknown>;
    const byNodeId: Record<string, MachineLocalPrefs> = {};
    if (typeof rec.byNodeId === "object" && rec.byNodeId !== null) {
      for (const [nodeId, val] of Object.entries(rec.byNodeId as Record<string, unknown>)) {
        if (typeof val !== "object" || val === null) continue;
        const entry = val as Record<string, unknown>;
        byNodeId[nodeId] = {
          runAgents: typeof entry.runAgents === "boolean" ? entry.runAgents : DEFAULT_MACHINE_PREFS.runAgents,
          allowConnections:
            typeof entry.allowConnections === "boolean"
              ? entry.allowConnections
              : DEFAULT_MACHINE_PREFS.allowConnections,
        };
      }
    }
    const designatedHomeNodeId =
      typeof rec.designatedHomeNodeId === "string" && rec.designatedHomeNodeId.length > 0
        ? rec.designatedHomeNodeId
        : null;
    return { byNodeId, designatedHomeNodeId };
  } catch {
    return EMPTY_STATE;
  }
}

class MachinesPrefsStore {
  private state: MachinesPrefsState = loadPrefsState();
  private listeners = new Set<() => void>();

  get = (): MachinesPrefsState => this.state;

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  prefsFor(nodeId: string): MachineLocalPrefs {
    return this.state.byNodeId[nodeId] ?? DEFAULT_MACHINE_PREFS;
  }

  setRunAgents(nodeId: string, runAgents: boolean): void {
    const current = this.prefsFor(nodeId);
    if (current.runAgents === runAgents) return;
    this.commit({
      ...this.state,
      byNodeId: {
        ...this.state.byNodeId,
        [nodeId]: { ...current, runAgents },
      },
    });
  }

  setAllowConnections(nodeId: string, allowConnections: boolean): void {
    const current = this.prefsFor(nodeId);
    if (current.allowConnections === allowConnections) return;
    this.commit({
      ...this.state,
      byNodeId: {
        ...this.state.byNodeId,
        [nodeId]: { ...current, allowConnections },
      },
    });
  }

  setDesignatedHome(nodeId: string | null): void {
    if (this.state.designatedHomeNodeId === nodeId) return;
    this.commit({
      ...this.state,
      designatedHomeNodeId: nodeId,
    });
  }

  resetForTest(): void {
    this.state = loadPrefsState();
    for (const listener of this.listeners) listener();
  }

  private commit(next: MachinesPrefsState): void {
    this.state = next;
    try {
      if (typeof localStorage !== "undefined") {
        localStorage.setItem(STORAGE_KEY, JSON.stringify(next));
      }
    } catch {
      // Keep in-memory state when storage is unavailable.
    }
    for (const listener of this.listeners) listener();
  }
}

export const machinesPrefs = new MachinesPrefsStore();

export function resolveHomeMachine(
  machines: readonly FleetMachine[],
  designatedHomeNodeId: string | null,
): FleetMachine | null {
  if (machines.length === 0) return null;
  if (designatedHomeNodeId !== null) {
    const found = machines.find((m) => m.status.machine.nodeId === designatedHomeNodeId);
    if (found) return found;
  }
  return machines[0] ?? null;
}

export type HomeHealth = "healthy" | "attention" | "reconnecting";

export function deriveHomeHealth(
  machines: readonly FleetMachine[],
  alerts: readonly FleetAlert[],
  live: boolean,
): HomeHealth {
  if (!live) return "reconnecting";
  if (alerts.length > 0 || machines.some((m) => m.status.state === "blocked")) return "attention";
  return "healthy";
}

function formatCapGb(capBytes: number): string {
  const gb = capBytes / GIB;
  if (Number.isInteger(gb)) return String(gb);
  return gb.toFixed(1).replace(/\.0$/, "");
}

export function deriveRelaySummary(
  machines: readonly FleetMachine[],
  override?: RelayUsageOverride,
): RelaySummaryView {
  const capBytes = override?.capBytes && override.capBytes > 0 ? override.capBytes : DEFAULT_RELAY_CAP_BYTES;
  let perMachine: RelayMachineUsage[];
  let usedBytes: number;

  if (override) {
    usedBytes = Math.max(0, override.usedBytes);
    if (override.perMachine) {
      perMachine = override.perMachine.map((entry) => ({
        nodeId: entry.nodeId,
        name: entry.name,
        path: entry.path ?? "relay",
        usedBytes: Math.max(0, entry.usedBytes),
      }));
    } else {
      const relayMachines = machines.filter((m, idx) => idx > 0 && m.status.path === "relay");
      const share = relayMachines.length > 0 ? Math.round(usedBytes / relayMachines.length) : 0;
      perMachine = machines.map((m, idx) => ({
        nodeId: m.status.machine.nodeId,
        name: m.status.machine.name,
        path: idx === 0 ? "local" : m.status.path === "relay" ? "relay" : "direct",
        usedBytes:
          idx === 0
            ? relayMachines.length === 0
              ? usedBytes
              : 0
            : m.status.path === "relay"
              ? share
              : 0,
      }));
    }
  } else {
    perMachine = machines.map((m, idx) => {
      const path: "local" | "direct" | "relay" =
        idx === 0 ? "local" : m.status.path === "relay" ? "relay" : "direct";
      const running = m.work?.running ?? m.sample?.admission.running ?? 0;
      const estimatedBytes = path === "relay" ? Math.max(12, running * 18 + 24) * MIB : 0;
      return {
        nodeId: m.status.machine.nodeId,
        name: m.status.machine.name,
        path,
        usedBytes: estimatedBytes,
      };
    });
    usedBytes = perMachine.reduce((total, item) => total + item.usedBytes, 0);
  }

  const ratio = capBytes > 0 ? usedBytes / capBytes : 0;
  const percent = Math.min(100, Math.round(ratio * 100));
  const usedMb = Math.round(usedBytes / MIB);
  return {
    usedBytes,
    usedMb,
    capBytes,
    capGb: formatCapGb(capBytes),
    ratio,
    percent,
    showCap: ratio >= RELAY_CAP_VISIBILITY_THRESHOLD,
    perMachine,
  };
}

export type MachinesSubpage = "home" | "relay" | null;

export function parseMachinesSubpage(
  subpage?: string | null,
  hash?: string | null,
): MachinesSubpage {
  if (subpage === "home" || subpage === "relay") return subpage;
  const normalizedHash = (hash ?? "").replace(/^#/, "").trim().toLowerCase();
  if (normalizedHash === "home" || normalizedHash === "machines-home") return "home";
  if (normalizedHash === "relay" || normalizedHash === "machines-relay") return "relay";
  return null;
}

export function onlinePeerWorkCounts(
  machine: FleetMachine,
): { readonly threads: number; readonly agents: number } | null {
  if (machine.work === undefined) return null;
  const threads = machine.work.running + machine.work.attention;
  const agents = machine.work.agents.length;
  return { threads, agents };
}
