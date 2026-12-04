// Each Fleet machine's versions from the shared fleet update check (`fleet_update_check`, the Update dialog's data):
// its GOAT server version and whether a newer one (the latest Nightly on a Nightly build) is out, and its provider
// runtimes with the ones that are behind. v1 parity: hostStatusView.ts "GOAT <v>", versionSkew.ts:47-75 behind-latest,
// ProviderUpdateLaunchNotification.logic.ts behind_latest @ 916b5ccc1b2.
import type { FleetUpdateCheckResult } from "../../../../host/fleetUpdateRpc.ts";

export interface FleetProviderVersion {
  readonly label: string;
  readonly current: string;
  /** The newer version the host found, or null when this runtime is current or its latest is unknown. */
  readonly latest: string | null;
}

export interface FleetMachineVersions {
  /** The GOAT version the machine reports (fleet feed), else the update check's. */
  readonly goat: string | null;
  /** behind: a newer GOAT is out (`goatLatest`); current: checked and up to date; unknown: not checked or no answer. */
  readonly goatState: "behind" | "current" | "unknown";
  readonly goatLatest: string | null;
  /** Installed provider runtimes the check found on this machine, in the host's order. */
  readonly providers: ReadonlyArray<FleetProviderVersion>;
}

const NIGHTLY = /^v?(\d+\.\d+\.\d+)-nightly\.(?:\d{8}\.)?(\d+)$/;

/** "0.1.20-nightly.20261203.442" reads "0.1.20 Nightly 442"; other versions read as they are (without a leading v). */
export function formatGoatVersion(version: string): string {
  const trimmed = version.trim();
  const nightly = NIGHTLY.exec(trimmed);
  if (nightly) return `${nightly[1]} Nightly ${nightly[2]}`;
  return trimmed.replace(/^v(?=\d)/, "");
}

/** The update check keys this machine `local`; every other row carries its fleet machine id before `:server`/`:<runtime>`. */
function machineOf(row: { readonly hostId: string; readonly targetId?: string }, localId: string | null): string | null {
  const id = row.targetId ?? row.hostId;
  return id === "local" ? localId : id;
}

export function fleetMachineVersions(
  machines: ReadonlyArray<{ readonly id: string; readonly reportedVersion: string | null }>,
  check: FleetUpdateCheckResult | null,
  localId: string | null,
): ReadonlyMap<string, FleetMachineVersions> {
  const servers = new Map<string, FleetUpdateCheckResult["appAndServers"][number]>();
  const providers = new Map<string, FleetProviderVersion[]>();
  for (const row of check?.appAndServers ?? []) {
    const id = machineOf(row, localId);
    if (id === null) continue;
    // The machine's GOAT server row wins over the desktop app row on the same machine.
    const held = servers.get(id);
    if (held === undefined || (held.kind === "app" && row.kind === "server")) servers.set(id, row);
  }
  for (const row of check?.runtimes ?? []) {
    const id = machineOf(row, localId);
    const current = row.currentVersion?.trim();
    if (id === null || !current) continue;
    const latest = row.status === "update_available" && row.targetVersion?.trim() ? row.targetVersion.trim() : null;
    const list = providers.get(id) ?? [];
    list.push({ label: row.runtimeLabel, current, latest });
    providers.set(id, list);
  }
  const out = new Map<string, FleetMachineVersions>();
  for (const machine of machines) {
    const server = servers.get(machine.id);
    const goat = machine.reportedVersion?.trim() || server?.currentVersion?.trim() || null;
    const target = server?.targetVersion?.trim() || null;
    const goatState =
      server?.status === "update_available" && target !== null
        ? "behind"
        : server?.status === "up_to_date"
          ? "current"
          : "unknown";
    out.set(machine.id, {
      goat,
      goatState,
      goatLatest: goatState === "behind" ? target : null,
      providers: providers.get(machine.id) ?? [],
    });
  }
  return out;
}

