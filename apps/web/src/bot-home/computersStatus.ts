// Pure fleet computer-count status for Bot Home's owner line and Artifacts' Connect Hub.
// Kept separate from connectStatus.ts / ConnectHub.tsx so Bot Home does not pull Slack/channel host adapters
// or the Artifacts HubCard into the first-frame entry bundle.
import type { FleetSnapshot } from "@goat2/contracts-rs";
import { machineOnline } from "../fleet/machineState.ts";
import type { FleetFeed } from "../host/client.ts";
import { fillCopy } from "./copy.ts";
import type { BotSidebarCopy } from "./sidebarCopy.ts";

export type DotState = "on" | "off" | "unknown";

export type ComputersHubState =
  | { readonly kind: "checking" }
  | { readonly kind: "offline" }
  | { readonly kind: "unavailable" }
  | { readonly kind: "ready"; readonly online: number; readonly total: number };

/** Computers from the shared fleet feed: online counts only while the feed is live; a saved snapshot is not a count.
 * Before the first connection the state is still being checked; after a drop the host is offline. */
export function computersHubState(feed: FleetFeed & { readonly live: boolean }, everConnected: boolean): ComputersHubState {
  if (feed.unavailable !== null) return { kind: "unavailable" };
  if (!feed.live) return everConnected ? { kind: "offline" } : { kind: "checking" };
  if (feed.snapshot === null) return { kind: "checking" };
  return { kind: "ready", ...countMachines(feed.snapshot) };
}

function countMachines(snapshot: FleetSnapshot): { online: number; total: number } {
  return { online: snapshot.machines.filter((m) => machineOnline(m.status)).length, total: snapshot.machines.length };
}

export function computersStatus(state: ComputersHubState, copy: BotSidebarCopy): { readonly text: string; readonly dot: DotState } {
  switch (state.kind) {
    case "checking":
      return { text: copy.hubChecking, dot: "unknown" };
    case "offline":
      return { text: copy.hubHostOffline, dot: "unknown" };
    case "unavailable":
      return { text: copy.hubUnavailable, dot: "unknown" };
    case "ready":
      return state.total === 0
        ? { text: copy.hubComputersNone, dot: "off" }
        : { text: fillCopy(copy.hubComputersOnline, { online: state.online, total: state.total }), dot: state.online > 0 ? "on" : "off" };
  }
}
