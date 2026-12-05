// Every machine's provider limits, one row per account (lane goat2_p6_fleet_usage,
// docs/lanes/goat2_p6_fleet_usage.md section 3). Pure: the web and the phone build the same rows
// from the host's fleet_usage feed.
//
// Identity: readings are one account exactly when their host-computed accountKey is equal and the
// driver is the same. A reading without a key is its own row under its machine and never merges.
// Within an account the freshest reading wins per window id (observedAt, else checkedAt); a reading
// older than READING_STALE_AFTER_MS, or marked stale by its host, stays visible and is greyed.
import type { FleetMachineUsage, HostFrame, MachineState, ProviderUsageWindow } from "@goat2/contracts-rs";
import { providerOrderRank } from "./drivers.ts";

/** v1 QUOTA_MAX_AGE_MS (packages/shared/src/quotaVerdict.ts:18): older readings no longer count as current. */
export const READING_STALE_AFTER_MS = 5 * 60 * 1000;

export interface FleetLimitSource {
  readonly nodeId: string;
  readonly name: string;
}

/** One window of an account, from the machine whose reading of it is freshest. */
export interface FleetLimitWindow {
  readonly id: string;
  readonly window: ProviderUsageWindow;
  readonly usedPercent: number;
  readonly observedAt: string;
  readonly ageMs: number;
  readonly stale: boolean;
  readonly source: FleetLimitSource;
}

/** A machine that reports the account, with its own last reading. */
export interface FleetLimitMachine {
  readonly nodeId: string;
  readonly name: string;
  readonly state: MachineState;
  readonly instanceId: string;
  readonly displayName: string | null;
  readonly checkedAt: string;
  readonly ageMs: number | null;
  readonly stale: boolean;
  readonly status: "live" | "stale" | "unavailable";
  readonly statusDetail: string | null;
}

export interface FleetLimitRow {
  /** The account key, or `unknown:<nodeId>:<instanceId>` for a reading of an unknown account. */
  readonly key: string;
  readonly driver: string;
  readonly accountKey: string | null;
  /** Masked email from the owning host; null when the account is unknown. */
  readonly accountLabel: string | null;
  readonly windows: ReadonlyArray<FleetLimitWindow>;
  readonly machines: ReadonlyArray<FleetLimitMachine>;
  /** Every window is stale, or there is none and every machine's reading is. */
  readonly stale: boolean;
  /** Age of the freshest reading in the row; null when no time can be read. */
  readonly newestAgeMs: number | null;
}

export interface FleetLimitSection {
  readonly driver: string;
  readonly rows: ReadonlyArray<FleetLimitRow>;
}

const time = (value: string | undefined): number | null => {
  if (value === undefined) return null;
  const parsed = Date.parse(value);
  return Number.isFinite(parsed) ? parsed : null;
};

interface Collected {
  driver: string;
  accountKey: string | null;
  accountLabel: string | null;
  windows: Map<string, { window: ProviderUsageWindow; at: number; hostStale: boolean; source: FleetLimitSource }>;
  machines: FleetLimitMachine[];
}

/** Ties go to the lower node id, so the result never depends on arrival order. */
function fresher(at: number, source: FleetLimitSource, than: { at: number; source: FleetLimitSource }) {
  return at > than.at || (at === than.at && source.nodeId < than.source.nodeId);
}

export function buildFleetLimits(
  machines: ReadonlyArray<FleetMachineUsage>,
  now: number,
): ReadonlyArray<FleetLimitSection> {
  const rows = new Map<string, Collected>();
  const ordered = [...machines].sort((a, b) => (a.machine.nodeId < b.machine.nodeId ? -1 : a.machine.nodeId > b.machine.nodeId ? 1 : 0));
  for (const entry of ordered) {
    const source = { nodeId: entry.machine.nodeId, name: entry.machine.name };
    for (const provider of entry.providers) {
      const usage = provider.usage;
      const accountKey = usage.accountKey ?? null;
      const key =
        accountKey === null
          ? `unknown:${entry.machine.nodeId}:${provider.instanceId}`
          : `${provider.driver}\u0000${accountKey}`;
      let row = rows.get(key);
      if (row === undefined) {
        row = {
          driver: provider.driver,
          accountKey,
          accountLabel: accountKey === null ? null : (usage.accountLabel ?? null),
          windows: new Map(),
          machines: [],
        };
        rows.set(key, row);
      } else if (row.accountLabel === null && accountKey !== null && usage.accountLabel !== undefined) {
        row.accountLabel = usage.accountLabel;
      }
      const checkedAt = time(usage.checkedAt);
      const hostStale = usage.status === "stale";
      const checkedAge = checkedAt === null ? null : Math.max(0, now - checkedAt);
      const machineStale = hostStale || checkedAge === null || checkedAge > READING_STALE_AFTER_MS;
      row.machines.push({
        nodeId: entry.machine.nodeId,
        name: entry.machine.name,
        state: entry.state,
        instanceId: provider.instanceId,
        displayName: provider.displayName?.trim() || null,
        checkedAt: usage.checkedAt,
        ageMs: checkedAge,
        stale: machineStale,
        status: usage.status === "unavailable" ? "unavailable" : hostStale ? "stale" : "live",
        statusDetail: usage.statusDetail ?? null,
      });
      for (const window of usage.windows) {
        const at = time(window.observedAt) ?? checkedAt;
        if (at === null) continue;
        const held = row.windows.get(window.id);
        if (held === undefined || fresher(at, source, held)) {
          row.windows.set(window.id, { window, at, hostStale, source });
        }
      }
    }
  }

  const sections = new Map<string, FleetLimitRow[]>();
  for (const [key, row] of rows) {
    const windows: FleetLimitWindow[] = [...row.windows.values()].map(({ window, at, hostStale, source }) => {
      const ageMs = Math.max(0, now - at);
      return {
        id: window.id,
        window,
        usedPercent: window.usedPercent,
        observedAt: new Date(at).toISOString(),
        ageMs,
        stale: hostStale || ageMs > READING_STALE_AFTER_MS,
        source,
      };
    });
    const ages = [...windows.map((w) => w.ageMs), ...row.machines.flatMap((m) => (m.ageMs === null ? [] : [m.ageMs]))];
    const built: FleetLimitRow = {
      key: row.accountKey === null ? key : row.accountKey,
      driver: row.driver,
      accountKey: row.accountKey,
      accountLabel: row.accountLabel,
      windows,
      machines: row.machines,
      stale: windows.length > 0 ? windows.every((w) => w.stale) : row.machines.every((m) => m.stale),
      newestAgeMs: ages.length > 0 ? Math.min(...ages) : null,
    };
    const list = sections.get(row.driver) ?? [];
    list.push(built);
    sections.set(row.driver, list);
  }
  return [...sections.entries()]
    .sort(([a], [b]) => providerOrderRank(a) - providerOrderRank(b) || (a < b ? -1 : a > b ? 1 : 0))
    .map(([driver, list]) => ({
      driver,
      rows: list.sort(
        (a, b) =>
          Number(a.accountKey === null) - Number(b.accountKey === null) ||
          Number(a.stale) - Number(b.stale) ||
          (a.accountLabel ?? "").localeCompare(b.accountLabel ?? "") ||
          (a.key < b.key ? -1 : a.key > b.key ? 1 : 0),
      ),
    }));
}

/** The machines a fleet_usage subscription holds, and the seq of the last frame applied. */
export interface FleetUsageState {
  readonly seq: number;
  readonly machines: ReadonlyArray<FleetMachineUsage>;
}

export const emptyFleetUsage = (): FleetUsageState => ({ seq: 0, machines: [] });

type FleetUsageFrame = Extract<HostFrame, { type: "fleet_usage" } | { type: "fleet_usage_delta" }>;

/**
 * Apply one frame of a fleet_usage subscription. A delta whose seq is not the next one leaves the
 * state as it was and asks the caller to subscribe again (it then gets the whole list).
 */
export function applyFleetUsageFrame(
  state: FleetUsageState,
  frame: FleetUsageFrame,
): { readonly state: FleetUsageState; readonly resync: boolean } {
  if (frame.type === "fleet_usage") {
    return { state: { seq: frame.seq, machines: frame.machines }, resync: false };
  }
  if (frame.seq !== state.seq + 1) return { state, resync: true };
  const byNode = new Map(state.machines.map((m) => [m.machine.nodeId, m]));
  for (const nodeId of frame.removed ?? []) byNode.delete(nodeId);
  for (const machine of frame.updated ?? []) byNode.set(machine.machine.nodeId, machine);
  const machines = [...byNode.values()].sort((a, b) =>
    a.machine.nodeId < b.machine.nodeId ? -1 : a.machine.nodeId > b.machine.nodeId ? 1 : 0,
  );
  return { state: { seq: frame.seq, machines }, resync: false };
}

