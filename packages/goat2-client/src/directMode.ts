// A machine's direct connections mode as host_status.lanConnections reports it (Part 8 TS-1/TS-2): which mode is on and
// the notes Settings shows beside it. Shared by the web's Settings › Machines row and the phone's machine settings.
import type { DirectMode, LanConnectionsStatus } from "@goat2/contracts-rs";

export const DIRECT_MODES: ReadonlyArray<DirectMode> = ["off", "tailnet", "lan"];

export type DirectModeNote =
  | { readonly kind: "relay-only" }
  | { readonly kind: "relayless" }
  | { readonly kind: "leased" }
  | { readonly kind: "failed"; readonly message: string }
  | { readonly kind: "listening"; readonly address: string };

/** The mode in force: the person's mode, else the v1.12 switch (on is lan); Windows (relayOnly) is off; null undecided. */
export function directModeOf(lan: LanConnectionsStatus | null): DirectMode | null {
  if (lan === null) return null;
  if (lan.relayOnly === true) return "off";
  if (lan.mode !== undefined) return lan.mode;
  if (lan.setting === undefined) return null;
  return lan.setting ? "lan" : "off";
}

/** Pen's listener address from lanConnections.direct ("off", "failed" or an address); null when it listens nowhere. */
export function listenerAddress(direct: string | undefined): string | null {
  if (direct === undefined) return null;
  const value = direct.trim();
  return value === "" || value === "off" || value === "failed" ? null : value;
}

/**
 * The notes beside the mode (TS-2 DirectModeRow, crates/goat2-host-kit lan_switch status): Windows is relay only;
 * otherwise the relayless reason while direct is on, an Add a machine lease holding lan open, Pen's failure, or the
 * address it listens on (while a mode or a lease has it listening).
 */
export function directModeNotes(lan: LanConnectionsStatus, current: DirectMode): DirectModeNote[] {
  if (lan.relayOnly === true) return [{ kind: "relay-only" }];
  const notes: DirectModeNote[] = [];
  if (current !== "off" && lan.reason === "relayless") notes.push({ kind: "relayless" });
  if (current !== "lan" && lan.leased === true) notes.push({ kind: "leased" });
  const address = listenerAddress(lan.direct);
  if (lan.direct === "failed") notes.push({ kind: "failed", message: lan.directError ?? "" });
  else if (address !== null && (current !== "off" || lan.leased === true)) notes.push({ kind: "listening", address });
  return notes;
}
