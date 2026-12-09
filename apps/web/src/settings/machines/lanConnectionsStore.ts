import { useSyncExternalStore } from "react";
import type { LanConnectionsStatus } from "@goat2/contracts-rs";
import type { HostClient } from "../../host/client.ts";

type LanStore = { readonly subscribe: (cb: () => void) => () => void; readonly get: () => LanConnectionsStatus | null };
const lanStores = new WeakMap<HostClient, LanStore>();
const NO_LAN: LanStore = { subscribe: () => () => {}, get: () => null };

/** host_status.lanConnections as an external store per client (as CodeJoinGate reads its capabilities). */
function lanStore(client: HostClient | null): LanStore {
  if (client === null) return NO_LAN;
  const existing = lanStores.get(client);
  if (existing) return existing;
  let value: LanConnectionsStatus | null = null;
  const store: LanStore = {
    subscribe: (cb) =>
      client.watchLanConnections((next) => {
        value = next;
        cb();
      }),
    get: () => value,
  };
  lanStores.set(client, store);
  return store;
}

/** Connections on this network (docs/design/pen-lan-off.md); null on a host without the switch or before it reports. */
export function useLanConnections(client: HostClient | null): LanConnectionsStatus | null {
  const store = lanStore(client);
  return useSyncExternalStore(store.subscribe, store.get, store.get);
}

/** The switch as this connection's host_status reports it; lan null in a status: a host without the switch. */
export type LanRead = { readonly kind: "known"; readonly lan: LanConnectionsStatus | null } | { readonly kind: "timeout" } | { readonly kind: "aborted" };

/**
 * Waits for this connection's host_status: between a (re)connect and the host's first status the feed holds null,
 * which must not read as "a host without the switch" (review r2: a cached phone capacity keeps Pair a device on screen
 * through a reconnect).
 */
export function readLanConnections(client: HostClient, timeoutMs = 10_000, signal?: AbortSignal): Promise<LanRead> {
  return new Promise((resolve) => {
    let done = false;
    let stop: (() => void) | null = null;
    const onAbort = () => finish({ kind: "aborted" });
    const finish = (result: LanRead) => {
      if (done) return;
      done = true;
      clearTimeout(timer);
      signal?.removeEventListener("abort", onAbort);
      stop?.();
      resolve(result);
    };
    const timer = setTimeout(() => finish({ kind: "timeout" }), timeoutMs);
    if (signal?.aborted) {
      finish({ kind: "aborted" });
      return;
    }
    signal?.addEventListener("abort", onAbort);
    // The feed replays its latest frame at once, possibly before stop is assigned: stop it right after.
    stop = client.watchHostStatus((status) => {
      if (status !== null) finish({ kind: "known", lan: (status as { lanConnections?: LanConnectionsStatus }).lanConnections ?? null });
    });
    if (done) stop();
  });
}

/** How waiting for Pen's direct listener ended: listening, a failed open (with Pen's error), no answer in time, or the
 * person left (aborted). */
export type ListenerWait =
  | { readonly kind: "listening" }
  | { readonly kind: "failed"; readonly message: string }
  | { readonly kind: "timeout" }
  | { readonly kind: "aborted" };

/** Pen reports its listener as "off", "failed" or the address it listens on. Only an address counts: no report yet (or
 * a Pen older than v1.12, which never reports) is not a listener, so an invite made then would name no address. */
function listenerState(lan: LanConnectionsStatus | null): ListenerWait | null {
  if (lan === null) return null;
  if (lan.relayOnly === true && lan.mode !== "tailnet") return null;
  if (!lan.enabled && lan.mode !== "tailnet") return null;
  if (lan.direct === "failed") return { kind: "failed", message: lan.directError ?? "" };
  return typeof lan.direct === "string" && lan.direct !== "off" && lan.direct.trim() !== "" ? { kind: "listening" } : null;
}

/**
 * Waits until Pen listens after the switch was turned on: the host applies the setting with op direct.set a moment
 * later (crates/goat2-host/src/pen_lan.rs reconcile), and an invite made before that names no address.
 */
export function waitForLanListener(client: HostClient, timeoutMs = 15_000, signal?: AbortSignal): Promise<ListenerWait> {
  return new Promise((resolve) => {
    let done = false;
    let stop: (() => void) | null = null;
    const onAbort = () => finish({ kind: "aborted" });
    const finish = (result: ListenerWait) => {
      if (done) return;
      done = true;
      clearTimeout(timer);
      signal?.removeEventListener("abort", onAbort);
      stop?.();
      resolve(result);
    };
    const timer = setTimeout(() => finish({ kind: "timeout" }), timeoutMs);
    if (signal?.aborted) {
      finish({ kind: "aborted" });
      return;
    }
    signal?.addEventListener("abort", onAbort);
    // The feed replays its latest frame at once, possibly before stop is assigned: stop it right after.
    stop = client.watchLanConnections((lan) => {
      const state = listenerState(lan);
      if (state !== null) finish(state);
    });
    if (done) stop();
  });
}
