// What the bot home's task list can honestly say (UX-STATE-01): still loading, out of reach (saved cards only), or settled.
import type { ConnectionState } from "../host/transport.ts";

export type TaskListState = "loading" | "offline" | "ready";

export function taskListState({ connection, everConnected, fromCache, settled }: {
  readonly connection: ConnectionState;
  readonly everConnected: boolean;
  readonly fromCache: boolean;
  readonly settled: boolean;
}): TaskListState {
  if (connection === "open") return settled ? "ready" : "loading";
  // The first connect with nothing saved is loading; after a drop, with saved cards, or once the socket gave up, offline.
  if (connection === "connecting" && !everConnected && !fromCache) return "loading";
  return "offline";
}

/** The host link as the Overview's Computers and Routines cards read it: first connect (loading), open, or out of reach. */
export type OverviewConnection = "open" | "connecting" | "offline";

export function overviewConnection({ connection, everConnected, fromCache }: {
  readonly connection: ConnectionState;
  readonly everConnected: boolean;
  readonly fromCache: boolean;
}): OverviewConnection {
  if (connection === "open") return "open";
  if (connection === "connecting" && !everConnected && !fromCache) return "connecting";
  return "offline";
}
