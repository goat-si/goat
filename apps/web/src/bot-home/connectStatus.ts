// Connect Hub and Suggested status (PRD v3 A1): what the bot home knows about Computers (the shared fleet feed) and
// Channels (Slack, through the same host adapter Settings > Channels uses). One Slack read per client is shared by every
// view that shows it; it runs when the first view mounts and again each time the host link opens. Unknown states stay
// unknown (checking, host offline, not on this host): none of them reads as "not set up" (UX-STATE-01).
import { useSyncExternalStore } from "react";
import type { FleetSnapshot } from "@goat2/contracts-rs";
import { machineOnline } from "../fleet/machineState.ts";
import type { FleetFeed, HostClient } from "../host/client.ts";
import { useClient } from "../host/HostProvider.tsx";
import { createSlackHostPort, type SlackHostState } from "../settings/slackHostAdapter.ts";
import type { SlackConnectionStatus } from "../settings/slackSettingsModel.ts";

export type SlackHubState =
  | { readonly kind: "checking" }
  | { readonly kind: "offline" }
  | { readonly kind: "unavailable" }
  | { readonly kind: "error" }
  | { readonly kind: "ready"; readonly status: "not_set_up" | "off" | Exclude<SlackConnectionStatus, "disabled"> };

const CHECKING: SlackHubState = { kind: "checking" };
/** How often a shown Slack status is read again while the host link is open (the host pushes no Slack events). */
export const SLACK_REFRESH_MS = 30_000;
const OFFLINE: SlackHubState = { kind: "offline" };

/** The host's Slack answer as the hub reads it: no connection or missing tokens is "not set up", switched off is "off". */
export function slackHubState(state: SlackHostState | null): SlackHubState {
  if (state === null) return CHECKING;
  switch (state.kind) {
    case "disconnected":
      return OFFLINE;
    case "unavailable":
      return { kind: "unavailable" };
    case "error":
      return { kind: "error" };
    case "ready": {
      const config = state.config;
      if (config === null || !config.hasAppToken || !config.hasBotToken) return { kind: "ready", status: "not_set_up" };
      if (!config.enabled || config.status === "disabled") return { kind: "ready", status: "off" };
      return { kind: "ready", status: config.status };
    }
  }
}

interface SlackStore {
  readonly get: () => SlackHubState;
  readonly subscribe: (listener: () => void) => () => void;
}

const slackStores = new WeakMap<HostClient, SlackStore>();

/** One Slack status per client, read while some view shows it. */
export function slackStatusStore(client: HostClient, load: (client: HostClient) => Promise<SlackHostState> = (c) => createSlackHostPort(c).load()): SlackStore {
  const existing = slackStores.get(client);
  if (existing) return existing;
  let state: SlackHubState = CHECKING;
  let generation = 0;
  let wasOpen = false;
  let stopConnection: (() => void) | null = null;
  const listeners = new Set<() => void>();
  const set = (next: SlackHubState) => {
    state = next;
    for (const listener of listeners) listener();
  };
  let refreshTimer: ReturnType<typeof setInterval> | null = null;
  /** quiet: a background refresh keeps showing the last answer until the new one lands. */
  const read = (quiet = false) => {
    const mine = ++generation;
    if (!quiet) set(CHECKING);
    load(client).then(
      (next) => { if (mine === generation) set(slackHubState(next)); },
      () => { if (mine === generation) set({ kind: "error" }); },
    );
  };
  const store: SlackStore = {
    get: () => state,
    subscribe: (listener) => {
      listeners.add(listener);
      if (listeners.size === 1) {
        const snapshot = client.getSnapshot();
        wasOpen = snapshot.connection === "open";
        if (wasOpen) queueMicrotask(() => read());
        else state = snapshot.everConnected === true ? OFFLINE : CHECKING;
        stopConnection = client.subscribe(() => {
          const open = client.getSnapshot().connection === "open";
          if (open && !wasOpen) read();
          else if (!open && wasOpen) { generation++; set(OFFLINE); }
          wasOpen = open;
        });
        // Slack moves (connecting, connected, error) while the host link stays open and the host pushes no Slack event,
        // so a shown status is asked again every SLACK_REFRESH_MS while the window is visible.
        refreshTimer = setInterval(() => {
          if (wasOpen && (typeof document === "undefined" || document.visibilityState === "visible")) read(true);
        }, SLACK_REFRESH_MS);
      }
      return () => {
        listeners.delete(listener);
        if (listeners.size > 0) return;
        generation++;
        stopConnection?.();
        stopConnection = null;
        if (refreshTimer !== null) clearInterval(refreshTimer);
        refreshTimer = null;
      };
    },
  };
  slackStores.set(client, store);
  return store;
}

export function useSlackHubState(): SlackHubState {
  const store = slackStatusStore(useClient());
  return useSyncExternalStore(store.subscribe, store.get);
}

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
