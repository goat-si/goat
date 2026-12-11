// Why a paired machine has no direct path (the phone's Direct connection screen): a concrete cause the person can act on,
// from the computer's direct mode (host_status) and what iOS LAN discovery saw (lanDiscoveryStatus). Null while the
// session is direct, and whenever nothing the phone knows explains it (Android, an older native build, a browse still
// running, a node it did reach).
import type { DirectMode } from "@goat2/client";
import type { LanDiscoveryStatus } from "@goat/mobile-pen-native";

export type ZeroDirectCause = "lan_mode_off" | "permission_denied" | "mdns_not_found" | "timeout";

export function zeroDirectCause(input: {
  readonly path: "direct" | "relay" | null;
  readonly hostMode: DirectMode | null;
  readonly lan: LanDiscoveryStatus | null;
}): ZeroDirectCause | null {
  if (input.path === "direct") return null;
  // The computer listens on its tailnet only, or not at all: nothing on the LAN can answer.
  if (input.hostMode === "off" || input.hostMode === "tailnet") return "lan_mode_off";
  const lan = input.lan;
  if (lan === null) return null;
  if (lan.permission === "denied" || lan.lastResult === "denied") return "permission_denied";
  if (lan.lastResult === "timeout" || lan.lastResult === "unusable") return "timeout";
  if (lan.permission === "granted" && !lan.browsing && !lan.advertised && !lan.resolved) return "mdns_not_found";
  return null;
}
