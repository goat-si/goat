import type { EnvironmentConnectionPhase } from "@goat2/client-runtime/connection";

import type { SafeGTFn } from "../../i18n/safeGT";
import type { FleetMachineStatus } from "../fleet/fleetModel";
import { parseRemoteMachineKey } from "../fleet/threadMachine";

/**
 * How a computer can be reached right now, from what this phone knows:
 * - connected: this phone holds a live connection to it;
 * - online: a computer this phone is connected to reports it online in its fleet;
 * - checking: a connection is being made or retried, so its state is not known yet;
 * - saved: saved on this phone, with no connection open;
 * - offline: the last try could not reach it, or its fleet reports it offline;
 * - switched_off: the computer that reports it has it switched Off (#4778), so nothing reaches it through there;
 * - error: the connection was refused or the server is not supported.
 */
export type MobileBotComputerState =
  | "connected"
  | "online"
  | "checking"
  | "saved"
  | "offline"
  | "switched_off"
  | "error";

export interface MobileBotComputerRow {
  readonly id: string;
  readonly label: string;
  readonly state: MobileBotComputerState;
  /** The computer a fleet member is reached through; null for a computer saved on this phone. */
  readonly via: string | null;
  /** The bot's home computer. */
  readonly home: boolean;
}

export interface MobileBotSavedComputer {
  readonly environmentId: string;
  readonly label: string;
  readonly phase: EnvironmentConnectionPhase;
}

export interface MobileBotFleetComputer {
  readonly environmentId: string;
  readonly label: string;
  readonly status: FleetMachineStatus;
}

const RANK: Readonly<Record<MobileBotComputerState, number>> = {
  connected: 0,
  online: 1,
  checking: 2,
  saved: 3,
  offline: 4,
  switched_off: 5,
  error: 6,
};

function savedState(phase: EnvironmentConnectionPhase): MobileBotComputerState {
  switch (phase) {
    case "connected":
      return "connected";
    case "connecting":
    case "reconnecting":
      return "checking";
    case "error":
    case "unsupported":
      return "error";
    case "offline":
      return "offline";
    case "available":
      return "saved";
  }
}

/**
 * Every computer the bot could work on, kept apart from the work it runs: the computers saved on
 * this phone by their own connection, then the fleet members a connected computer reports. A fleet
 * member reads online only while the computer that reports it is connected; a saved computer reads
 * connected only while this phone holds its connection. Nothing saved or cached reads online.
 * Rows are told apart by id only: two computers may share a name, and a saved computer and a fleet
 * member are different routes, so neither ever lends its state or its home mark to the other.
 */
export function mobileBotComputerRows(input: {
  readonly saved: ReadonlyArray<MobileBotSavedComputer>;
  readonly fleet: ReadonlyArray<MobileBotFleetComputer>;
  readonly homeId: string | null;
}): ReadonlyArray<MobileBotComputerRow> {
  const byId = new Map<string, MobileBotComputerRow>();
  const add = (row: MobileBotComputerRow) => {
    if (!byId.has(row.id)) byId.set(row.id, row);
  };
  for (const computer of input.saved)
    add({
      id: computer.environmentId,
      label: computer.label,
      state: savedState(computer.phase),
      via: null,
      home: computer.environmentId === input.homeId,
    });
  for (const member of input.fleet) {
    const remote = parseRemoteMachineKey(
      member.environmentId as Parameters<typeof parseRemoteMachineKey>[0],
    );
    if (remote === null) continue;
    const transport = input.saved.find(
      (computer) => computer.environmentId === remote.environmentId,
    );
    if (transport === undefined) continue;
    add({
      id: member.environmentId,
      label: member.label,
      state:
        transport.phase !== "connected"
          ? "checking"
          : member.status === "online"
            ? "online"
            : member.status === "switched_off"
              ? "switched_off"
              : "offline",
      via: transport.label,
      home: false,
    });
  }
  return [...byId.values()].sort(
    (a, b) =>
      Number(b.home) - Number(a.home) ||
      RANK[a.state] - RANK[b.state] ||
      a.label.localeCompare(b.label),
  );
}

/** What a row says about its computer in words; its dot never says it alone. */
export function mobileBotComputerStateText(
  row: Pick<MobileBotComputerRow, "state" | "via">,
  gt: SafeGTFn,
): string {
  switch (row.state) {
    case "connected":
      return gt("Connected");
    case "online":
      return row.via === null ? gt("Online") : gt("Online via {via}", { via: row.via });
    case "checking":
      return gt("Checking…");
    case "saved":
      return gt("Saved · not connected");
    case "offline":
      return gt("Offline");
    case "switched_off":
      return gt("Switched off");
    case "error":
      return gt("Can't connect");
  }
}

export const mobileBotComputerReachable = (row: Pick<MobileBotComputerRow, "state">) =>
  row.state === "connected" || row.state === "online";
