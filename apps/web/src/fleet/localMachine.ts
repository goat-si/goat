import type { FleetMachine, FleetSnapshot } from "@goat2/contracts-rs";

const SNAPSHOT_LOCAL_ID_KEYS = ["localMachineId", "localNodeId", "currentMachineId"] as const;
const MACHINE_LOCAL_FLAG_KEYS = ["isLocal", "local"] as const;

function asRecord(value: unknown): Record<string, unknown> | null {
  return typeof value === "object" && value !== null ? (value as Record<string, unknown>) : null;
}

function readExplicitSnapshotLocalId(snapshot: FleetSnapshot): string | null {
  const record = asRecord(snapshot);
  if (record === null) return null;
  for (const key of SNAPSHOT_LOCAL_ID_KEYS) {
    const value = record[key];
    if (typeof value === "string") {
      const trimmed = value.trim();
      if (trimmed.length > 0) return trimmed;
    }
  }
  return null;
}

function readExplicitLocalFlag(machine: FleetMachine): boolean | null {
  const targets: ReadonlyArray<unknown> = [machine, machine.status, machine.status.machine];
  let sawFalse = false;
  for (const target of targets) {
    const record = asRecord(target);
    if (record === null) continue;
    for (const key of MACHINE_LOCAL_FLAG_KEYS) {
      const value = record[key];
      if (value === true) return true;
      if (value === false) sawFalse = true;
    }
  }
  return sawFalse ? false : null;
}

// Snapshots may contain only remotes. Prefer an explicit local id, then a local flag.
// Otherwise look for an uncached machine with no remote path or non-local flag,
// preferring an absent lastSeenAt as in goat2_fleet::this_device.
export function findLocalFleetMachine(snapshot: FleetSnapshot | null): FleetMachine | null {
  if (!snapshot || snapshot.machines.length === 0) return null;

  const explicitLocalId = readExplicitSnapshotLocalId(snapshot);
  if (explicitLocalId !== null) {
    return snapshot.machines.find((machine) => machine.status.machine.nodeId === explicitLocalId) ?? null;
  }

  const flaggedLocal = snapshot.machines.find((machine) => readExplicitLocalFlag(machine) === true);
  if (flaggedLocal !== undefined) return flaggedLocal;

  const localCandidates = snapshot.machines.filter((machine) => {
    if (readExplicitLocalFlag(machine) === false) return false;
    if (machine.cached === true) return false;
    if (machine.status.path != null) return false;
    if (machine.status.directRoute != null) return false;
    // Bound remote peers always carry `enabled: boolean` (including offline/switched-off/unprobed peers whose
    // `path` and `lastSeenAt` are absent and which sort lexicographically before `this_device` in `fleet_summary`);
    // `goat2_fleet::this_device` leaves `enabled` unset.
    if (machine.status.enabled != null) return false;
    return true;
  });
  if (localCandidates.length === 0) return null;

  const withoutLastSeen = localCandidates.find((machine) => machine.status.lastSeenAt == null);
  return withoutLastSeen ?? localCandidates[0] ?? null;
}
