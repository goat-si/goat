// A machine's direct connections mode as host_status.lanConnections reports it (Part 8 TS-1/TS-2): which mode is on and
// the notes Settings shows beside it. Shared by the web's Settings › Machines row and the phone's machine settings.
import type { DirectMode, LanConnectionsStatus } from "@goat2/contracts-rs";

export type { DirectMode, LanConnectionsStatus };

export const DIRECT_MODES: ReadonlyArray<DirectMode> = ["off", "tailnet", "lan"];

export type DirectModeNote =
  | { readonly kind: "relay-only" }
  | { readonly kind: "relayless" }
  | { readonly kind: "leased" }
  | { readonly kind: "failed"; readonly message: string }
  | { readonly kind: "listening"; readonly address: string };

/** The mode in force: the person's mode, else the v1.12 switch (on is lan); Windows (relayOnly) allows tailnet or off, never lan; null undecided. */
export function directModeOf(lan: LanConnectionsStatus | null): DirectMode | null {
  if (lan === null) return null;
  if (lan.relayOnly === true) return lan.mode === "tailnet" ? "tailnet" : "off";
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
  const notes: DirectModeNote[] = [];
  const address = listenerAddress(lan.direct);
  if (lan.relayOnly === true) {
    notes.push({ kind: "relay-only" });
    if (current === "tailnet") {
      if (lan.direct === "failed") notes.push({ kind: "failed", message: lan.directError ?? "" });
      else if (address !== null) notes.push({ kind: "listening", address });
    }
    return notes;
  }
  if (current !== "off" && lan.reason === "relayless") notes.push({ kind: "relayless" });
  if (current !== "lan" && lan.leased === true) notes.push({ kind: "leased" });
  if (lan.direct === "failed") notes.push({ kind: "failed", message: lan.directError ?? "" });
  else if (address !== null && (current !== "off" || lan.leased === true)) notes.push({ kind: "listening", address });
  return notes;
}

const DIRECT_MODE_SET: ReadonlySet<string> = new Set(DIRECT_MODES);

/**
 * host_status.lanConnections, checked against the contract (LanConnectionsStatus); null for a host without the switch
 * (the field absent) or a value that does not fit. Unknown fields are dropped.
 */
export function readLanConnections(status: object | null | undefined): LanConnectionsStatus | null {
  const raw = (status as { readonly lanConnections?: unknown } | null | undefined)?.lanConnections;
  if (typeof raw !== "object" || raw === null) return null;
  const value = raw as Readonly<Record<string, unknown>>;
  if (typeof value.enabled !== "boolean") return null;
  const out: { -readonly [K in keyof LanConnectionsStatus]: LanConnectionsStatus[K] } = { enabled: value.enabled };
  if (typeof value.setting === "boolean") out.setting = value.setting;
  if (typeof value.mode === "string" && DIRECT_MODE_SET.has(value.mode)) out.mode = value.mode as DirectMode;
  if (typeof value.leased === "boolean") out.leased = value.leased;
  if (typeof value.reason === "string") out.reason = value.reason;
  if (typeof value.relayOnly === "boolean") out.relayOnly = value.relayOnly;
  if (typeof value.direct === "string") out.direct = value.direct;
  if (typeof value.directError === "string") out.directError = value.directError;
  return out;
}
