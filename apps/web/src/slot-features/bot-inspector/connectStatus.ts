// Connect Hub and Suggested status (PRD v3 A1): what the bot home knows about Computers (the shared fleet feed) and
// Channels (Slack, through the same host adapter Settings > Channels uses). One Slack read per client is shared by every
// view that shows it; it runs when the first view mounts and again each time the host link opens. Unknown states stay
// unknown (checking, host offline, not on this host): none of them reads as "not set up" (UX-STATE-01).
import { useSyncExternalStore } from "react";
import type { ChannelConnectionConfig, ChannelConnectionStatus, ChannelPlatform } from "@goat2/contracts-rs";
import type { HostClient } from "../../host/client.ts";
import { useClient } from "../../host/HostProvider.tsx";
import { visibleInterval } from "../../lib/visibleInterval.ts";
import { createBotChannelHostPort, type BotChannelHostState } from "../../settings/botChannelHostAdapter.ts";
import { createSlackHostPort, type SlackHostState } from "../../settings/slackHostAdapter.ts";
import type { SlackConnectionStatus } from "../../settings/slackSettingsModel.ts";

type HubState<Ready> =
  | { readonly kind: "checking" }
  | { readonly kind: "offline" }
  | { readonly kind: "unavailable" }
  | { readonly kind: "error" }
  | ({ readonly kind: "ready" } & Ready);

export type SlackHubState = HubState<{
  readonly status: "not_set_up" | "off" | Exclude<SlackConnectionStatus, "disabled">;
}>;

const CHECKING = { kind: "checking" } as const;
/** How often a shown Slack status is read again while the host link is open (the host pushes no Slack events). */
export const SLACK_REFRESH_MS = 30_000;
const OFFLINE = { kind: "offline" } as const;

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

interface StatusStore<Ready> {
  readonly get: () => HubState<Ready>;
  readonly subscribe: (listener: () => void) => () => void;
}

function statusStoreFor<Answer, Ready>(
  defaultLoad: (client: HostClient) => Promise<Answer>,
  toState: (answer: Answer) => HubState<Ready>,
) {
  const stores = new WeakMap<HostClient, StatusStore<Ready>>();
  return (client: HostClient, load = defaultLoad): StatusStore<Ready> => {
    const existing = stores.get(client);
    if (existing) return existing;
    const store = createStatusStore(client, load, toState);
    stores.set(client, store);
    return store;
  };
}

function createStatusStore<Answer, Ready>(
  client: HostClient,
  load: (client: HostClient) => Promise<Answer>,
  toState: (answer: Answer) => HubState<Ready>,
): StatusStore<Ready> {
  let state: HubState<Ready> = CHECKING;
  let generation = 0;
  let wasOpen = false;
  let stopConnection: (() => void) | null = null;
  const listeners = new Set<() => void>();
  const set = (next: HubState<Ready>) => {
    state = next;
    for (const listener of listeners) listener();
  };
  let stopRefresh: (() => void) | null = null;
  /** quiet: a background refresh keeps showing the last answer until the new one lands. */
  const read = (quiet = false) => {
    const mine = ++generation;
    if (!quiet) set(CHECKING);
    load(client).then(
      (next) => { if (mine === generation) set(toState(next)); },
      () => { if (mine === generation) set({ kind: "error" }); },
    );
  };
  return {
    get: () => state,
    subscribe: (listener) => {
      listeners.add(listener);
      if (listeners.size === 1) {
        const snapshot = client.getSnapshot();
        wasOpen = snapshot.connection === "open";
        if (wasOpen) queueMicrotask(() => read());
        else state = snapshot.everConnected === true ? OFFLINE : CHECKING;
        const subscribeConn = client.subscribeConnection ?? client.subscribe;
        stopConnection = subscribeConn(() => {
          const open = client.getSnapshot().connection === "open";
          if (open && !wasOpen) read();
          else if (!open && wasOpen) { generation++; set(OFFLINE); }
          wasOpen = open;
        });
        // The host does not push status changes while the link stays open.
        stopRefresh = visibleInterval(() => {
          if (wasOpen) read(true);
        }, SLACK_REFRESH_MS);
      }
      return () => {
        listeners.delete(listener);
        if (listeners.size > 0) return;
        generation++;
        stopConnection?.();
        stopConnection = null;
        stopRefresh?.();
        stopRefresh = null;
      };
    },
  };
}

export const slackStatusStore = statusStoreFor(
  (client) => createSlackHostPort(client).load(),
  slackHubState,
);

export function useSlackHubState(): SlackHubState {
  const store = slackStatusStore(useClient());
  return useSyncExternalStore(store.subscribe, store.get);
}

export type ChannelsHubState = HubState<{
  readonly totalCount: number;
  readonly connectedCount: number;
  readonly connectedPlatforms: readonly ChannelPlatform[];
  readonly status: "not_set_up" | "off" | Exclude<ChannelConnectionStatus, "disabled">;
}>;

export function channelsHubState(state: BotChannelHostState | null): ChannelsHubState {
  if (state === null) return CHECKING;
  switch (state.kind) {
    case "disconnected":
      return OFFLINE;
    case "unavailable":
      return { kind: "unavailable" };
    case "error":
      return { kind: "error" };
    case "ready":
      return summarizeChannelConnections(state.connections);
  }
}

function summarizeChannelConnections(connections: readonly ChannelConnectionConfig[]): ChannelsHubState {
  if (connections.length === 0) {
    return { kind: "ready", totalCount: 0, connectedCount: 0, connectedPlatforms: [], status: "not_set_up" };
  }
  const connected = connections.filter((c) => c.status === "connected");
  const platforms: ChannelPlatform[] = [];
  for (const p of ["slack", "discord", "telegram"] as const) {
    if (connected.some((c) => c.platform === p)) platforms.push(p);
  }
  const status: "off" | Exclude<ChannelConnectionStatus, "disabled"> =
    connected.length > 0
      ? "connected"
      : connections.some((c) => c.status === "reconnecting")
        ? "reconnecting"
        : connections.some((c) => c.status === "connecting")
          ? "connecting"
          : connections.some((c) => c.status === "error")
            ? "error"
            : "off";
  return {
    kind: "ready",
    totalCount: connections.length,
    connectedCount: connected.length,
    connectedPlatforms: platforms,
    status,
  };
}

export const channelsStatusStore = statusStoreFor(
  (client) => createBotChannelHostPort(client).load(),
  channelsHubState,
);

export function useChannelsHubState(): ChannelsHubState {
  const store = channelsStatusStore(useClient());
  return useSyncExternalStore(store.subscribe, store.get);
}

