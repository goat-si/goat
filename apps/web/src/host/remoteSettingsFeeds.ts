// Per-machine remote settings and provider feed registry for HostClient (P1 machine-scoped settings).
// Keeps HostClient's line count bounded while sharing one wire subscription per remote machine across
// all mounted settings and provider watchers. Never sends `machine` on settings/provider frames until
// the connected host advertises `host_status.remoteSettings === true`.
import type { ClientFrame, HostFrame, HostSettings, MachineRef } from "@goat2/contracts-rs";
import { sanitizeProviderEntries } from "../providers/sanitize.ts";
import { webT } from "../i18n/index.ts";
import type { ServerProviderEntry } from "../providers/wire.ts";
import type { ProviderFeedState } from "./client.ts";

export type RemoteSettingsFeedStatus = "idle" | "connecting" | "live" | "refused" | "disconnected";

export interface RemoteSettingsFeedState {
  readonly status: RemoteSettingsFeedStatus;
  readonly settings: HostSettings | null;
  readonly externalMcpInjectionEnabled: boolean;
  readonly refusal: string | null;
}

export function remoteSettingsOutdatedMessage(machine: MachineRef): string {
  const label = machine.name.trim() || machine.nodeId;
  return `This host runs an older GOAT 2; update it to manage settings on ${label}.`;
}

export function remoteSettingsOutdatedError(machine: MachineRef) {
  return {
    code: "failed_precondition" as const,
    reason: "remote_outdated",
    message: remoteSettingsOutdatedMessage(machine),
    retryable: false,
  };
}

/** This host (the one the window is connected to) cannot run provider steps on another machine yet. */
export function remoteProviderFlowsOutdatedError(machine: MachineRef) {
  const label = machine.name.trim() || machine.nodeId;
  return {
    code: "failed_precondition" as const,
    reason: "remote_outdated",
    message: webT("providers.port.hostOutdated", { machine: label }),
    retryable: false,
  };
}

interface MachineSettingsSlot {
  machine: MachineRef;
  subId: string | null;
  state: RemoteSettingsFeedState;
  watchers: Set<(state: RemoteSettingsFeedState) => void>;
}

interface MachineProvidersSlot {
  machine: MachineRef;
  subId: string | null;
  lastProviders: ServerProviderEntry[] | null;
  feed: ProviderFeedState;
  listWatchers: Set<(providers: ServerProviderEntry[]) => void>;
  feedWatchers: Set<(state: ProviderFeedState) => void>;
  refusalWatchers: Set<(message: string) => void>;
  feedQueue: ProviderFeedState[] | null;
}

export interface RemoteSettingsFeedTransport {
  readonly isOpen: () => boolean;
  readonly capability: () => boolean | null;
  readonly send: (frame: ClientFrame) => void;
  readonly nextSubId: (prefix: string) => string;
}

const INITIAL_SETTINGS_STATE: RemoteSettingsFeedState = Object.freeze({
  status: "idle",
  settings: null,
  externalMcpInjectionEnabled: false,
  refusal: null,
});

function initialProviderFeed(): ProviderFeedState {
  return Object.freeze({
    generation: 0,
    status: "idle",
    providers: null,
    refusal: null,
    providerHandoff: false,
  });
}

export class RemoteSettingsFeedRegistry {
  private readonly transport: RemoteSettingsFeedTransport;
  private readonly settingsSlots = new Map<string, MachineSettingsSlot>();
  private readonly providersSlots = new Map<string, MachineProvidersSlot>();
  private readonly subToSettingsKey = new Map<string, string>();
  private readonly subToProvidersKey = new Map<string, string>();

  constructor(transport: RemoteSettingsFeedTransport) {
    this.transport = transport;
  }

  watchSettings(
    machine: MachineRef,
    cb: (state: RemoteSettingsFeedState) => void,
  ): () => void {
    const key = machine.nodeId;
    let slot = this.settingsSlots.get(key);
    if (!slot) {
      slot = {
        machine,
        subId: null,
        state: INITIAL_SETTINGS_STATE,
        watchers: new Set(),
      };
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

  watchProviders(
    machine: MachineRef,
    cb: (providers: ServerProviderEntry[]) => void,
  ): () => void {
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
      if (this.providerSubscriberCount(current) === 0 && current.refusalWatchers.size === 0) {
        this.teardownProvidersSlot(machine.nodeId, current);
      } else if (this.providerSubscriberCount(current) === 0) {
        this.unsubscribeProvidersSlot(current);
      }
    };
  }

  watchProviderState(
    machine: MachineRef,
    cb: (state: ProviderFeedState) => void,
  ): () => void {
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
      if (this.providerSubscriberCount(current) === 0 && current.refusalWatchers.size === 0) {
        this.teardownProvidersSlot(machine.nodeId, current);
      } else if (this.providerSubscriberCount(current) === 0) {
        this.unsubscribeProvidersSlot(current);
      }
    };
  }

  onProvidersRefused(
    machine: MachineRef,
    cb: (message: string) => void,
  ): () => void {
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
        refusal: null,
      });
      return true;
    }
    if (frame.type === "providers" && frame.subId !== undefined) {
      const key = this.subToProvidersKey.get(frame.subId);
      if (!key) return false;
      const slot = this.providersSlots.get(key);
      if (!slot || slot.subId !== frame.subId) return true;
      const providers = sanitizeProviderEntries(frame.providers);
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
          const message = frame.message || frame.code;
          this.publishProviderFeed(slot, {
            status: "refused",
            refusal: message,
            providerHandoff: false,
          });
          for (const cb of [...slot.refusalWatchers]) {
            if (slot.refusalWatchers.has(cb)) cb(message);
          }
        }
        return true;
      }
    }
    return false;
  }

  private ensureProvidersSlot(machine: MachineRef): MachineProvidersSlot {
    const key = machine.nodeId;
    let slot = this.providersSlots.get(key);
    if (!slot) {
      slot = {
        machine,
        subId: null,
        lastProviders: null,
        feed: initialProviderFeed(),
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

  private providerSubscriberCount(slot: MachineProvidersSlot): number {
    return slot.listWatchers.size + slot.feedWatchers.size;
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
    this.transport.send({
      type: "subscribe_settings",
      subId,
      machine: slot.machine,
    });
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

  private startProvidersSlot(slot: MachineProvidersSlot): void {
    if (!this.transport.isOpen()) {
      this.publishProviderFeed(slot, {
        generation: slot.feed.generation + 1,
        status: "disconnected",
        refusal: null,
      });
      return;
    }
    const cap = this.transport.capability();
    if (cap === false) {
      const message = remoteSettingsOutdatedMessage(slot.machine);
      this.publishProviderFeed(slot, {
        generation: slot.feed.generation + 1,
        status: "refused",
        refusal: message,
        providerHandoff: false,
      });
      for (const cb of [...slot.refusalWatchers]) {
        if (slot.refusalWatchers.has(cb)) cb(message);
      }
      return;
    }
    if (cap === null) {
      this.publishProviderFeed(slot, {
        generation: slot.feed.generation + 1,
        status: "connecting",
        refusal: null,
      });
      return;
    }
    if (slot.subId) this.subToProvidersKey.delete(slot.subId);
    const subId = this.transport.nextSubId(`remote-providers-${slot.machine.nodeId}`);
    slot.subId = subId;
    this.subToProvidersKey.set(subId, slot.machine.nodeId);
    this.publishProviderFeed(slot, {
      generation: slot.feed.generation + 1,
      status: "connecting",
      refusal: null,
    });
    this.transport.send({
      type: "subscribe_providers",
      subId,
      machine: slot.machine,
    });
  }

  private unsubscribeProvidersSlot(slot: MachineProvidersSlot): void {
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

  private teardownProvidersSlot(key: string, slot: MachineProvidersSlot): void {
    this.unsubscribeProvidersSlot(slot);
    this.providersSlots.delete(key);
  }

  private publishSettings(
    slot: MachineSettingsSlot,
    patch: Partial<RemoteSettingsFeedState>,
  ): void {
    slot.state = Object.freeze({ ...slot.state, ...patch });
    for (const cb of [...slot.watchers]) {
      if (slot.watchers.has(cb)) {
        try {
          cb(slot.state);
        } catch (error) {
          console.error("Remote host settings watcher failed", error);
        }
      }
    }
  }

  private publishProviderFeed(
    slot: MachineProvidersSlot,
    patch: Partial<ProviderFeedState>,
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
