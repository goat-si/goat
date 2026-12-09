// Usage page provider sources: one per machine, for buildFleetAccountQuotaView (split out of UsageMode.tsx, P3-2).
// This machine reads its own providers list; every other machine comes from the host's one subscribe_fleet_usage
// stream (Track C-2), which keeps each machine's last readings with its state and lastSeenAt, so a machine that went
// offline still shows its limits with their age instead of an empty card. No provider stream is opened per machine.
import type {
  FleetMachine,
  FleetMachineUsage,
  FleetProviderUsage,
  MachineRef,
  MachineState,
  ProviderCapabilities,
  ServerProviderEntry,
} from "@goat2/contracts-rs";
import type { FleetMachineFeedStatus, FleetMachineProviderSource } from "./fleetAccountQuota.ts";

export interface LocalUsageSourceInput {
  readonly machine: MachineRef;
  readonly state: MachineState;
  readonly lastSeenAt: string | null;
  readonly feedStatus: FleetMachineFeedStatus;
  readonly refusal: string | null;
  readonly entries: ReadonlyArray<ServerProviderEntry> | null;
}

export interface UsageSourcesInput {
  readonly local: LocalUsageSourceInput;
  /**
   * The fleet snapshot named this machine, so local.machine.nodeId is its real node id. Until then the fleet usage row
   * without lastSeenAt stands for this machine (the FleetMachineUsage contract leaves lastSeenAt out only for it).
   */
  readonly localNodeKnown: boolean;
  readonly fleetMachines: ReadonlyArray<FleetMachine>;
  /** The host's subscribe_fleet_usage machines (fleetUsageMachines); kept while the feed reconnects. */
  readonly fleetUsage: ReadonlyArray<FleetMachineUsage>;
  /** The feed itself: loading until its first snapshot (and while it resubscribes), live, or refused by the host. */
  readonly fleetUsageStatus: "loading" | "live" | "refused";
  /** Why the host does not serve the feed (its message), shown on every remote machine while refused. */
  readonly fleetUsageRefusal: string | null;
}

export interface UsageSources {
  readonly sources: ReadonlyArray<FleetMachineProviderSource>;
  /** Every node id with a source, the local machine included. */
  readonly nodeIds: ReadonlySet<string>;
}


/**
 * One fleet usage reading as a provider entry for the quota views (buildQuotaView, buildFleetAccountQuotaView), which
 * read only the driver, names, sign-in state and usage. A reading carries no probe or capabilities: the entry says
 * "installed and ready, sign-in unknown" so the account is grouped by the host's accountKey alone, and it is never used
 * to start or configure a provider.
 */
export function fleetUsageReadingEntry(reading: FleetProviderUsage): ServerProviderEntry {
  return {
    instanceId: reading.instanceId,
    driver: reading.driver,
    ...(reading.displayName !== undefined ? { displayName: reading.displayName } : {}),
    enabled: true,
    capabilities: READING_CAPABILITIES,
    probe: {
      installed: true,
      version: null,
      status: "ready",
      auth: { status: "unknown" },
      models: [],
      checkedAt: reading.usage.checkedAt,
    },
    usage: reading.usage,
  };
}

// The quota views never read capabilities (see fleetUsageReadingEntry); an empty object keeps the entry shape.
const READING_CAPABILITIES = Object.freeze({}) as ProviderCapabilities;

function readingEntries(usage: FleetMachineUsage | undefined): ReadonlyArray<ServerProviderEntry> | null {
  if (usage === undefined || usage.providers.length === 0) return null;
  return usage.providers.map(fleetUsageReadingEntry);
}

/**
 * A remote machine's source from the fleet usage feed: offline unless the fleet says it is online, else the feed's
 * status. Its readings show in every state; a live machine without readings has no providers to show (the host lists
 * only machines with readings), never an endless "loading".
 */
function remoteSource(
  input: UsageSourcesInput,
  machine: MachineRef,
  state: MachineState,
  lastSeenAt: string | null,
  usage: FleetMachineUsage | undefined,
): FleetMachineProviderSource {
  const online = state === "online";
  const feedStatus: FleetMachineFeedStatus = online ? input.fleetUsageStatus : "offline";
  const readings = readingEntries(usage);
  return {
    machine,
    isLocal: false,
    state,
    lastSeenAt,
    feedStatus,
    refusal: feedStatus === "refused" ? input.fleetUsageRefusal : null,
    entries: readings ?? (feedStatus === "live" ? [] : null),
    ...(readings !== null ? { entriesFrom: "fleetUsage" as const } : {}),
  };
}

/**
 * The local host first, then every enabled machine in the fleet snapshot, then machines only the fleet usage feed
 * knows so far. The host's own fleet usage row is the local source, never a second row: matched by node id once the
 * fleet names this machine, else the row without lastSeenAt.
 */
export function buildUsageSources(input: UsageSourcesInput): UsageSources {
  const { local, localNodeKnown, fleetMachines, fleetUsage } = input;
  const usageByNode = new Map<string, FleetMachineUsage>();
  let selfUsage: FleetMachineUsage | undefined;
  for (const usage of fleetUsage) {
    const isSelf = localNodeKnown ? usage.machine.nodeId === local.machine.nodeId : usage.lastSeenAt === undefined;
    // Only one row is this host; any other row without lastSeenAt stays a remote machine of unknown age.
    if (isSelf && selfUsage === undefined) selfUsage = usage;
    else usageByNode.set(usage.machine.nodeId, usage);
  }
  const localReadings = local.entries === null ? readingEntries(selfUsage) : null;
  const sources: FleetMachineProviderSource[] = [
    { ...local, isLocal: true, entries: local.entries ?? localReadings, ...(localReadings !== null ? { entriesFrom: "fleetUsage" as const } : {}) },
  ];
  const nodeIds = new Set<string>([local.machine.nodeId]);
  const disabled = new Set<string>();
  for (const m of fleetMachines) {
    const nodeId = m.status.machine.nodeId;
    if (m.status.enabled === false) disabled.add(nodeId);
    if (nodeIds.has(nodeId) || m.status.enabled === false) continue;
    nodeIds.add(nodeId);
    const usage = usageByNode.get(nodeId);
    sources.push(remoteSource(input, m.status.machine, m.status.state, m.status.lastSeenAt ?? usage?.lastSeenAt ?? null, usage));
  }
  for (const usage of usageByNode.values()) {
    const nodeId = usage.machine.nodeId;
    if (nodeIds.has(nodeId) || disabled.has(nodeId)) continue;
    nodeIds.add(nodeId);
    sources.push(remoteSource(input, usage.machine, usage.state, usage.lastSeenAt ?? null, usage));
  }
  return { sources, nodeIds };
}
