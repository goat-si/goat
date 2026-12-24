// Whether the Hub is really up on the computer the fleet names. The control record names the new Hub as soon as a move is
// accepted, before its copy is installed there; the pool owner in host_status turns ready only once it is.
import { useSyncExternalStore } from "react";
import { createClientWatch } from "@goat2/client";
import type { HostClient } from "../host/client.ts";
import { readyPoolOwner, type HostStatus } from "../host/hostStatus.ts";

export type HubOwner =
  | { readonly phase: "ready"; readonly nodeId: string }
  /** Being set up or moved. */
  | { readonly phase: "preparing" }
  /** Not answering, or a host that does not say. */
  | { readonly phase: "unknown" };

const PREPARING: HubOwner = { phase: "preparing" };
const UNKNOWN: HubOwner = { phase: "unknown" };

export function hubOwnerOf(status: HostStatus | null): HubOwner {
  if (status === null) return UNKNOWN;
  const owner = readyPoolOwner(status);
  if (owner !== null && owner !== "waiting") return { phase: "ready", nodeId: owner.nodeId };
  return status.poolOwner?.phase === "preparing" ? PREPARING : UNKNOWN;
}

/** One string per state, so a status frame that changes nothing here wakes nobody. */
const encode = (owner: HubOwner): string => (owner.phase === "ready" ? "ready:" + owner.nodeId : owner.phase);
const decode = (key: string | null): HubOwner =>
  key === null || key === "unknown" ? UNKNOWN : key === "preparing" ? PREPARING : { phase: "ready", nodeId: key.slice("ready:".length) };

const owners = createClientWatch<"hubOwner", string>();
const NO_SUBSCRIBE = () => () => {};

export function useHubOwner(client: HostClient | null): HubOwner {
  const watched = client !== null && typeof client.watchHostStatus === "function" ? client : null;
  return decode(
    useSyncExternalStore(
      watched
        ? (onChange) => owners.subscribe(watched, "hubOwner", (emit) => watched.watchHostStatus((status) => emit(encode(hubOwnerOf(status)))), onChange)
        : NO_SUBSCRIBE,
      () => (watched ? owners.read(watched, "hubOwner") : null),
      () => null,
    ),
  );
}
