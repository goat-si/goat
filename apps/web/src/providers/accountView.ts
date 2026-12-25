// Which account of each provider is the default, read from a machine's settings feed: all the composer's model chip and a new
// chat need, and small because the first frame loads it. Screens that change accounts use useProviderOrder instead, which
// also shows a change before the host answers it.
import { useState, useSyncExternalStore } from "react";
import type { HostSettings, MachineRef, RunningSessionSwitchPolicy } from "@goat2/contracts-rs";
import { effectiveAutomaticAccountSwitching, effectiveRunningSessionSwitchPolicy } from "@goat2/client";
import type { HostClient } from "../host/client.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { NO_ACCOUNT_VIEW, UNKNOWN_ACCOUNT_VIEW, type AccountView } from "./accounts.ts";

export interface AccountPrefs {
  /** The chosen default account per driver; a driver without one uses its built-in account. */
  readonly defaults: Readonly<Record<string, string>>;
  readonly order: Readonly<Record<string, readonly string[]>>;
  readonly paused: Readonly<Record<string, readonly string[]>>;
}

export interface AccountPolicy {
  readonly automaticAccountSwitching: boolean;
  readonly excludeApiKeysFromAutoSwitch: boolean;
  readonly codexAllowExtraCredits: boolean;
  /** Stored by the host, which does not act on it yet. */
  readonly claudeOAuthUsageChecks: boolean;
  readonly runningSessionSwitchPolicy: RunningSessionSwitchPolicy;
}

export interface AccountSettings { readonly prefs: AccountPrefs; readonly policy: AccountPolicy }

/** What the settings feed says. The host leaves a setting out while it is at its default. */
export const readAccountSettings = (s: HostSettings): AccountSettings => ({
  prefs: { defaults: s.driverDefaultAccounts ?? {}, order: s.providerAccountOrder ?? {}, paused: s.pausedAccounts ?? {} },
  policy: {
    automaticAccountSwitching: effectiveAutomaticAccountSwitching(s),
    excludeApiKeysFromAutoSwitch: s.excludeApiKeysFromAutoSwitch ?? true,
    codexAllowExtraCredits: s.codexAllowExtraCredits ?? false,
    claudeOAuthUsageChecks: s.claudeOAuthUsageChecks ?? false,
    runningSessionSwitchPolicy: effectiveRunningSessionSwitchPolicy(s),
  },
});

interface Feed { view: AccountView; readonly listeners: Set<() => void>; stop: () => void }
const feeds = new WeakMap<object, Map<string, Feed>>();
const feedKey = (machine: MachineRef | null) => machine?.nodeId ?? "";
/** Before the settings arrive. Another machine may never send them, so its accounts show in the built-in order. */
const emptyView = (client: HostClient, nodeId: string): AccountView =>
  nodeId === "" && typeof client.watchSettings === "function" ? UNKNOWN_ACCOUNT_VIEW : NO_ACCOUNT_VIEW;

function subscribeView(client: HostClient, machine: MachineRef | null, notify: () => void): () => void {
  const byMachine = feeds.get(client) ?? new Map<string, Feed>();
  feeds.set(client, byMachine);
  const key = feedKey(machine);
  let feed = byMachine.get(key);
  if (!feed) {
    const opened: Feed = { view: emptyView(client, key), listeners: new Set(), stop: () => {} };
    feed = opened;
    byMachine.set(key, opened);
    let settings: HostSettings | null = null;
    let keeps: boolean | null = null;
    // While a link is down the last answer stands: the default does not change because a machine went offline.
    const update = () => {
      const flag = typeof client.multiAccountSettings === "function" ? client.multiAccountSettings() : false;
      if (flag !== null) keeps = flag;
      // Settings can come before the host says whether it keeps the accounts.
      if (settings === null || (keeps === null && key === "")) return;
      const read = keeps ? readAccountSettings(settings) : null;
      const next: AccountView = { order: settings.providerOrder ?? [], accounts: read && { ...read.prefs, policy: read.policy } };
      // Most settings frames change something else, and must not render every chip.
      if (JSON.stringify(next) === JSON.stringify(opened.view)) return;
      opened.view = next;
      for (const listener of [...opened.listeners]) listener();
    };
    const take = (next: HostSettings | null) => { settings = next ?? settings; update(); };
    const stops = [
      machine
        ? typeof client.watchMachineSettings === "function" ? client.watchMachineSettings(machine, (state) => take(state.status === "live" ? state.settings : null)) : null
        : typeof client.watchSettings === "function" ? client.watchSettings(take) : null,
      typeof client.subscribe === "function" ? client.subscribe(update) : null,
    ];
    opened.stop = () => { for (const stop of stops) stop?.(); };
  }
  const mine = feed;
  mine.listeners.add(notify);
  return () => {
    mine.listeners.delete(notify);
    if (mine.listeners.size > 0) return;
    mine.stop();
    byMachine.delete(key);
  };
}

const subscriber = (client: HostClient | null, machine: MachineRef | null) => (notify: () => void) =>
  client ? subscribeView(client, machine, notify) : () => {};

/** This machine's accounts, or another machine's; the built-in order when it is not known which machine that is. */
export function useDefaultAccounts({ elsewhere = false, machine = null }: { readonly elsewhere?: boolean; readonly machine?: MachineRef | null } = {}): AccountView {
  const client = useOptionalHostClient();
  const target = elsewhere ? machine : null;
  const known = client !== null && (!elsewhere || machine !== null);
  const nodeId = feedKey(target);
  // One subscribe function per client and machine: a new one would close and open the feed on every render.
  const [held, setHeld] = useState(() => ({ client: known ? client : null, nodeId, subscribe: subscriber(known ? client : null, target) }));
  const current = held.client === (known ? client : null) && held.nodeId === nodeId ? held : { client: known ? client : null, nodeId, subscribe: subscriber(known ? client : null, target) };
  if (current !== held) setHeld(current);
  return useSyncExternalStore(current.subscribe, () => (known && client ? feeds.get(client)?.get(nodeId)?.view ?? emptyView(client, nodeId) : NO_ACCOUNT_VIEW));
}
