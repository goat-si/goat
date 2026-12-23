// Parity-Pair: crates/goat2-client-core/src/rpc/remote_gates.rs
// Per-machine remote settings and provider feeds (P1 machine-scoped settings), shared by Web and the phone. One wire
// subscription per remote machine serves every mounted settings and provider watcher. Never sends `machine` on settings
// or provider frames until the connected host advertises `host_status.remoteSettings === true`. Pure: the platform
// supplies its provider-list sanitizer and where a throwing watcher is reported. Moved from
// apps/web/src/host/remoteSettingsFeeds.ts (Part 3 slice 5C).
import type { ClientFrame, CommandError, HostFrame, HostSettings, HostSettingsReadIssue, MachineRef } from "@goat2/contracts-rs";

export type RemoteSettingsFeedStatus = "idle" | "connecting" | "live" | "refused" | "disconnected";

export interface RemoteSettingsFeedState {
  readonly status: RemoteSettingsFeedStatus;
  readonly settings: HostSettings | null;
  readonly externalMcpInjectionEnabled: boolean;
  /** What of that machine's settings file was not read (#5720); null when it read whole or the machine does not say. */
  readonly settingsReadIssue: HostSettingsReadIssue | null;
  readonly refusal: string | null;
}

/**
 * A machine's providers subscription. generation changes with each new wire subscription, a disconnect and the last
 * watcher leaving; providers is the last list received (kept as history across a disconnect); refusal is the current
 * subscription's refusal, cleared by a current list.
 */
export interface RemoteProviderFeedState<Provider> {
  readonly generation: number;
  readonly status: "idle" | "connecting" | "live" | "disconnected" | "refused";
  readonly providers: Provider[] | null;
  readonly refusal: string | null;
  /** True when the host advertises cross-provider handoff on the providers feed (HostFrame::Providers.providerHandoff). */
  readonly providerHandoff: boolean;
}

export interface RemoteSettingsFeedTransport {
  readonly isOpen: () => boolean;
  /** host_status.remoteSettings: null before the first status. */
  readonly capability: () => boolean | null;
  readonly send: (frame: ClientFrame) => void;
  readonly nextSubId: (prefix: string) => string;
}

export interface RemoteSettingsFeedPlatform<Provider> {
  /** Turns a providers frame's raw list into the platform's provider entries (dropping malformed ones). */
  readonly sanitizeProviders: (raw: unknown) => Provider[];
  /** Called with what a settings watcher threw; the other watchers still get the state. */
  readonly onWatcherError: (error: unknown) => void;
}

/** How a remote machine is named in messages: its name, or its node id when it has none. */
export function remoteMachineLabel(machine: MachineRef): string {
  return machine.name.trim() || machine.nodeId;
}

/** The answer for a remote-machine request the connected host is too old to carry. */
export function remoteOutdatedCommandError(message: string): CommandError {
  return { code: "failed_precondition", reason: "remote_outdated", message, retryable: false };
}

export function remoteSettingsOutdatedMessage(machine: MachineRef): string {
  return `This host runs an older GOAT 2; update it to manage settings on ${remoteMachineLabel(machine)}.`;
}

export function remoteSettingsOutdatedError(machine: MachineRef): CommandError {
  return remoteOutdatedCommandError(remoteSettingsOutdatedMessage(machine));
}

interface MachineSettingsSlot {
  machine: MachineRef;
  subId: string | null;
  state: RemoteSettingsFeedState;
  watchers: Set<(state: RemoteSettingsFeedState) => void>;
}

interface MachineProvidersSlot<Provider> {
  machine: MachineRef;
  subId: string | null;
  lastProviders: Provider[] | null;
  feed: RemoteProviderFeedState<Provider>;
  listWatchers: Set<(providers: Provider[]) => void>;
  feedWatchers: Set<(state: RemoteProviderFeedState<Provider>) => void>;
  refusalWatchers: Set<(message: string) => void>;
  feedQueue: RemoteProviderFeedState<Provider>[] | null;
}

const INITIAL_SETTINGS_STATE: RemoteSettingsFeedState = Object.freeze({
  status: "idle",
  settings: null,
  externalMcpInjectionEnabled: false,
  settingsReadIssue: null,
  refusal: null,
});

function initialProviderFeed<Provider>(): RemoteProviderFeedState<Provider> {
  return Object.freeze({
    generation: 0,
    status: "idle",
    providers: null,
    refusal: null,
    providerHandoff: false,
  });
}

export class RemoteSettingsFeedRegistry<Provider> {
  private readonly transport: RemoteSettingsFeedTransport;
  private readonly platform: RemoteSettingsFeedPlatform<Provider>;
  private readonly settingsSlots = new Map<string, MachineSettingsSlot>();
  private readonly providersSlots = new Map<string, MachineProvidersSlot<Provider>>();
  private readonly subToSettingsKey = new Map<string, string>();
  private readonly subToProvidersKey = new Map<string, string>();

  constructor(transport: RemoteSettingsFeedTransport, platform: RemoteSettingsFeedPlatform<Provider>) {
    this.transport = transport;
    this.platform = platform;
  }

  watchSettings(machine: MachineRef, cb: (state: RemoteSettingsFeedState) => void): () => void {
    const key = machine.nodeId;
    let slot = this.settingsSlots.get(key);
    if (!slot) {
      slot = { machine, subId: null, state: INITIAL_SETTINGS_STATE, watchers: new Set() };
      this.settingsSlots.set(key, slot);
    } else {
      slot.machine = machine;
    }
    slot.watchers.add(cb);
    if (slot.watchers.size === 1) {
      this.startSettingsSlot(slot);
    } else {
      cb(slot.state);
    }
    return () => {
      const current = this.settingsSlots.get(key);
      if (!current || !current.watchers.delete(cb)) return;
      if (current.watchers.size > 0) return;
      this.teardownSettingsSlot(key, current);
    };
  }

  watchProviders(machine: MachineRef, cb: (providers: Provider[]) => void): () => void {
    const slot = this.ensureProvidersSlot(machine);
    slot.listWatchers.add(cb);
    if (this.providerSubscriberCount(slot) === 1) {
      this.startProvidersSlot(slot);
    } else if (slot.lastProviders) {
      cb(slot.lastProviders);
    }
    return () => {
      const current = this.providersSlots.get(machine.nodeId);
      if (!current || !current.listWatchers.delete(cb)) return;
      this.releaseProviderSubscriber(machine.nodeId, current);
    };
  }

  watchProviderState(machine: MachineRef, cb: (state: RemoteProviderFeedState<Provider>) => void): () => void {
    const slot = this.ensureProvidersSlot(machine);
    slot.feedWatchers.add(cb);
    if (this.providerSubscriberCount(slot) === 1) {
      this.startProvidersSlot(slot);
    } else {
      cb(slot.feed);
    }
    return () => {
      const current = this.providersSlots.get(machine.nodeId);
      if (!current || !current.feedWatchers.delete(cb)) return;
      this.releaseProviderSubscriber(machine.nodeId, current);
    };
  }

  onProvidersRefused(machine: MachineRef, cb: (message: string) => void): () => void {
    const slot = this.ensureProvidersSlot(machine);
    slot.refusalWatchers.add(cb);
    if (slot.feed.status === "refused" && slot.feed.refusal) {
      cb(slot.feed.refusal);
    }
    return () => {
      const current = this.providersSlots.get(machine.nodeId);
      if (!current || !current.refusalWatchers.delete(cb)) return;
      if (this.providerSubscriberCount(current) === 0 && current.refusalWatchers.size === 0) {
        this.teardownProvidersSlot(machine.nodeId, current);
      }
    };
  }

  onOpen(): void {
    for (const slot of this.settingsSlots.values()) {
      if (slot.watchers.size > 0) this.startSettingsSlot(slot);
    }
    for (const slot of this.providersSlots.values()) {
      if (this.providerSubscriberCount(slot) > 0) this.startProvidersSlot(slot);
    }
  }

  onClosed(): void {
    this.subToSettingsKey.clear();
    this.subToProvidersKey.clear();
    for (const slot of this.settingsSlots.values()) {
      slot.subId = null;
      if (slot.watchers.size > 0) {
        this.publishSettings(slot, { status: "disconnected", refusal: null });
      }
    }
    for (const slot of this.providersSlots.values()) {
      slot.subId = null;
      if (this.providerSubscriberCount(slot) > 0) {
        this.publishProviderFeed(slot, {
          generation: slot.feed.generation + 1,
          status: "disconnected",
          refusal: null,
        });
      }
    }
  }

  onCapabilityChanged(): void {
    if (!this.transport.isOpen()) return;
    const cap = this.transport.capability();
    if (cap === null) return;
    for (const slot of this.settingsSlots.values()) {
      if (slot.watchers.size === 0 || slot.subId !== null) continue;
      this.startSettingsSlot(slot);
    }
    for (const slot of this.providersSlots.values()) {
      if (this.providerSubscriberCount(slot) === 0 || slot.subId !== null) continue;
      this.startProvidersSlot(slot);
    }
  }

  /** True when the frame belonged to one of these feeds (current or superseded); false leaves it to the caller. */
  handleFrame(frame: HostFrame): boolean {
    if (frame.type === "settings" && frame.subId !== undefined) {
      const key = this.subToSettingsKey.get(frame.subId);
      if (!key) return false;
      const slot = this.settingsSlots.get(key);
      if (!slot || slot.subId !== frame.subId) return true;
      this.publishSettings(slot, {
        status: "live",
        settings: frame.settings,
        externalMcpInjectionEnabled: frame.externalMcpInjectionEnabled === true,
        settingsReadIssue: frame.settingsReadIssue ?? null,
        refusal: null,
      });
      return true;
    }
    if (frame.type === "providers" && frame.subId !== undefined) {
      const key = this.subToProvidersKey.get(frame.subId);
      if (!key) return false;
      const slot = this.providersSlots.get(key);
      if (!slot || slot.subId !== frame.subId) return true;
      const providers = this.platform.sanitizeProviders(frame.providers);
      slot.lastProviders = providers;
      this.publishProviderFeed(slot, {
        status: "live",
        providers,
        refusal: null,
        providerHandoff: frame.providerHandoff === true,
      });
      for (const cb of [...slot.listWatchers]) {
        if (slot.listWatchers.has(cb)) cb(providers);
      }
      return true;
    }
    if (frame.type === "error" && frame.subId !== undefined) {
      const settingsKey = this.subToSettingsKey.get(frame.subId);
      if (settingsKey) {
        const slot = this.settingsSlots.get(settingsKey);
        if (slot && slot.subId === frame.subId) {
          this.subToSettingsKey.delete(frame.subId);
          slot.subId = null;
          this.publishSettings(slot, {
            status: "refused",
            settings: null,
            externalMcpInjectionEnabled: false,
            settingsReadIssue: null,
            refusal: frame.message || frame.code,
          });
        }
        return true;
      }
      const providersKey = this.subToProvidersKey.get(frame.subId);
      if (providersKey) {
        const slot = this.providersSlots.get(providersKey);
        if (slot && slot.subId === frame.subId) {
          this.subToProvidersKey.delete(frame.subId);
          slot.subId = null;
          this.refuseProviders(slot, frame.message || frame.code, {});
        }
        return true;
      }
    }
    return false;
  }

  private ensureProvidersSlot(machine: MachineRef): MachineProvidersSlot<Provider> {
    const key = machine.nodeId;
    let slot = this.providersSlots.get(key);
    if (!slot) {
      slot = {
        machine,
        subId: null,
        lastProviders: null,
        feed: initialProviderFeed<Provider>(),
        listWatchers: new Set(),
        feedWatchers: new Set(),
        refusalWatchers: new Set(),
        feedQueue: null,
      };
      this.providersSlots.set(key, slot);
    } else {
      slot.machine = machine;
    }
    return slot;
  }

  private providerSubscriberCount(slot: MachineProvidersSlot<Provider>): number {
    return slot.listWatchers.size + slot.feedWatchers.size;
  }

  /** After a list or state watcher left: drop the slot when nobody listens, or only the wire subscription when a
   * refusal listener remains. */
  private releaseProviderSubscriber(key: string, slot: MachineProvidersSlot<Provider>): void {
    if (this.providerSubscriberCount(slot) > 0) return;
    if (slot.refusalWatchers.size === 0) this.teardownProvidersSlot(key, slot);
    else this.unsubscribeProvidersSlot(slot);
  }

  private startSettingsSlot(slot: MachineSettingsSlot): void {
    if (!this.transport.isOpen()) {
      this.publishSettings(slot, { status: "disconnected", refusal: null });
      return;
    }
    const cap = this.transport.capability();
    if (cap === false) {
      this.publishSettings(slot, {
        status: "refused",
        settings: null,
        externalMcpInjectionEnabled: false,
        settingsReadIssue: null,
        refusal: remoteSettingsOutdatedMessage(slot.machine),
      });
      return;
    }
    if (cap === null) {
      this.publishSettings(slot, { status: "connecting", refusal: null });
      return;
    }
    if (slot.subId) this.subToSettingsKey.delete(slot.subId);
    const subId = this.transport.nextSubId(`remote-settings-${slot.machine.nodeId}`);
    slot.subId = subId;
    this.subToSettingsKey.set(subId, slot.machine.nodeId);
    this.publishSettings(slot, { status: "connecting", refusal: null });
    this.transport.send({ type: "subscribe_settings", subId, machine: slot.machine });
  }

  private teardownSettingsSlot(key: string, slot: MachineSettingsSlot): void {
    if (slot.subId) {
      this.subToSettingsKey.delete(slot.subId);
      if (this.transport.isOpen()) {
        this.transport.send({ type: "unsubscribe", subId: slot.subId });
      }
      slot.subId = null;
    }
    this.settingsSlots.delete(key);
  }

  private startProvidersSlot(slot: MachineProvidersSlot<Provider>): void {
    const generation = slot.feed.generation + 1;
    if (!this.transport.isOpen()) {
      this.publishProviderFeed(slot, { generation, status: "disconnected", refusal: null });
      return;
    }
    const cap = this.transport.capability();
    if (cap === false) {
      this.refuseProviders(slot, remoteSettingsOutdatedMessage(slot.machine), { generation });
      return;
    }
    if (cap === null) {
      this.publishProviderFeed(slot, { generation, status: "connecting", refusal: null });
      return;
    }
    if (slot.subId) this.subToProvidersKey.delete(slot.subId);
    const subId = this.transport.nextSubId(`remote-providers-${slot.machine.nodeId}`);
    slot.subId = subId;
    this.subToProvidersKey.set(subId, slot.machine.nodeId);
    this.publishProviderFeed(slot, { generation, status: "connecting", refusal: null });
    this.transport.send({ type: "subscribe_providers", subId, machine: slot.machine });
  }

  private refuseProviders(
    slot: MachineProvidersSlot<Provider>,
    message: string,
    patch: Partial<RemoteProviderFeedState<Provider>>,
  ): void {
    this.publishProviderFeed(slot, { ...patch, status: "refused", refusal: message, providerHandoff: false });
    for (const cb of [...slot.refusalWatchers]) {
      if (slot.refusalWatchers.has(cb)) cb(message);
    }
  }

  private unsubscribeProvidersSlot(slot: MachineProvidersSlot<Provider>): void {
    if (slot.subId) {
      this.subToProvidersKey.delete(slot.subId);
      if (this.transport.isOpen()) {
        this.transport.send({ type: "unsubscribe", subId: slot.subId });
      }
      slot.subId = null;
    }
    slot.feed = Object.freeze({
      generation: slot.feed.generation + 1,
      status: "idle",
      providers: slot.feed.providers,
      refusal: null,
      providerHandoff: slot.feed.providerHandoff ?? false,
    });
  }

  private teardownProvidersSlot(key: string, slot: MachineProvidersSlot<Provider>): void {
    this.unsubscribeProvidersSlot(slot);
    this.providersSlots.delete(key);
  }

  private publishSettings(slot: MachineSettingsSlot, patch: Partial<RemoteSettingsFeedState>): void {
    slot.state = Object.freeze({ ...slot.state, ...patch });
    for (const cb of [...slot.watchers]) {
      if (slot.watchers.has(cb)) {
        try {
          cb(slot.state);
        } catch (error) {
          this.platform.onWatcherError(error);
        }
      }
    }
  }

  private publishProviderFeed(
    slot: MachineProvidersSlot<Provider>,
    patch: Partial<RemoteProviderFeedState<Provider>>,
  ): void {
    slot.feed = Object.freeze({ ...slot.feed, ...patch });
    if (slot.feedQueue) {
      slot.feedQueue.push(slot.feed);
      return;
    }
    const queue = (slot.feedQueue = [slot.feed]);
    try {
      for (let next = queue.shift(); next; next = queue.shift()) {
        for (const cb of [...slot.feedWatchers]) {
          if (slot.feedWatchers.has(cb)) cb(next);
        }
      }
    } finally {
      slot.feedQueue = null;
    }
  }
}
