// Part 10 (PRD part10 identity.md): this machine's owner name, machine name and how it reaches its other machines,
// read once per HostClient and shared by first run, the rail account menu (A1/A2) and Settings › Account. The host
// answers identity_read / identity_set only when host_status.machineIdentity is true; before that, and for a host
// that never advertises it, the state is "unsupported" and nothing is shown or blocked.
import { useSyncExternalStore } from "react";
import type { MachineIdentity } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client";
import { useOptionalHostClient } from "../host/HostProvider";
import { observeFreshIdentity } from "../onboarding/freshIdentitySignal.ts";

export type MachineIdentityState =
  | { readonly status: "unsupported" }
  | { readonly status: "loading" }
  | { readonly status: "ready"; readonly identity: MachineIdentity }
  | { readonly status: "error"; readonly message: string };

export interface MachineIdentitySaveInput {
  readonly ownerName?: string;
  readonly machineName?: string;
}

export type MachineIdentitySaveResult = { readonly ok: true; readonly identity: MachineIdentity } | { readonly ok: false; readonly message: string };

/** What a HostClient needs to offer for the identity store (the real client, or a test double). */
export type MachineIdentitySource = {
  readonly watchMachineIdentityCapability: HostClient["watchMachineIdentityCapability"];
  /** A failed read with "retryable" (timeout, lost connection) is read again; a refusal is not. */
  readonly identityRead: () => Promise<
    { readonly ok: true; readonly value: MachineIdentity } | { readonly ok: false; readonly message: string; readonly retryable?: boolean }
  >;
  readonly identitySet: HostClient["identitySet"];
};

const UNSUPPORTED: MachineIdentityState = { status: "unsupported" };
const LOADING: MachineIdentityState = { status: "loading" };
/** Pen may still be starting when the app opens: read again until it names this machine (5 s, doubling to 30 s). */
const RETRY_FIRST_MS = 5_000;
const RETRY_MAX_MS = 30_000;

interface Store {
  state: MachineIdentityState;
  readonly listeners: Set<() => void>;
  stopCapability: (() => void) | null;
  readSeq: number;
  retryTimer: ReturnType<typeof setTimeout> | null;
  retryDelay: number;
  readonly subscribe: (listener: () => void) => () => void;
  readonly refresh: () => Promise<void>;
  readonly save: (input: MachineIdentitySaveInput) => Promise<MachineIdentitySaveResult>;
}

const stores = new WeakMap<MachineIdentitySource, Store>();
const activeStores = new Set<Store>();

/** Re-reads machine identity on every live subscriber (e.g., right after sign-in/sign-out/delete). */
export function refreshActiveMachineIdentity(): void {
  for (const store of activeStores) {
    void store.refresh();
  }
}

function storeFor(source: MachineIdentitySource): Store {
  const existing = stores.get(source);
  if (existing) return existing;
  const set = (next: MachineIdentityState) => {
    store.state = next;
    if (next.status === "ready" && (next.identity.needsConfirmation || next.identity.machineName != null)) observeFreshIdentity(source, next.identity.needsConfirmation);
    for (const listener of [...store.listeners]) listener();
  };
  const cancelRetry = () => {
    if (store.retryTimer !== null) clearTimeout(store.retryTimer);
    store.retryTimer = null;
  };
  const refresh = async () => {
    cancelRetry();
    const seq = ++store.readSeq;
    if (store.state.status !== "ready") set(LOADING);
    const answer = await source.identityRead();
    if (seq !== store.readSeq) return;
    set(answer.ok ? { status: "ready", identity: answer.value } : { status: "error", message: answer.message });
    const readAgain = answer.ok ? answer.value.machineName == null : answer.retryable === true;
    if (readAgain && store.listeners.size > 0) {
      const delay = store.retryDelay;
      store.retryDelay = Math.min(delay * 2, RETRY_MAX_MS);
      store.retryTimer = setTimeout(() => {
        store.retryTimer = null;
        void refresh();
      }, delay);
    } else if (answer.ok) {
      store.retryDelay = RETRY_FIRST_MS;
    }
  };
  const store: Store = {
    state: UNSUPPORTED,
    listeners: new Set(),
    stopCapability: null,
    readSeq: 0,
    retryTimer: null,
    retryDelay: RETRY_FIRST_MS,
    subscribe: (listener) => {
      store.listeners.add(listener);
      activeStores.add(store);
      if (store.stopCapability === null) {
        store.stopCapability = source.watchMachineIdentityCapability((enabled) => {
          if (enabled === true) {
            void refresh();
          } else if (enabled === false) {
            store.readSeq += 1;
            cancelRetry();
            set(UNSUPPORTED);
          }
        });
      }
      return () => {
        store.listeners.delete(listener);
        if (store.listeners.size === 0) {
          activeStores.delete(store);
        }
        if (store.listeners.size === 0 && store.stopCapability !== null) {
          const stop = store.stopCapability;
          store.stopCapability = null;
          cancelRetry();
          store.readSeq += 1;
          store.retryDelay = RETRY_FIRST_MS;
          store.state = UNSUPPORTED;
          stop();
        }
      };
    },
    refresh,
    save: async (input) => {
      const answer = await source.identitySet(input);
      if (!answer.ok) {
        // A save that failed or timed out may still have changed something on the host: show what is true now.
        void refresh();
        return answer;
      }
      store.readSeq += 1;
      set({ status: "ready", identity: answer.value });
      return { ok: true, identity: answer.value };
    },
  };
  stores.set(source, store);
  return store;
}

const noopSubscribe = () => () => {};
const getUnsupported = () => UNSUPPORTED;

export interface UseMachineIdentity {
  readonly state: MachineIdentityState;
  readonly refresh: () => Promise<void>;
  readonly save: (input: MachineIdentitySaveInput) => Promise<MachineIdentitySaveResult>;
}

const UNSUPPORTED_SAVE = async (): Promise<MachineIdentitySaveResult> => ({ ok: false, message: "This host cannot keep an owner name." });

/** The shared identity state of a source (tests pass one; the app uses the current HostClient). */
export function useMachineIdentityFrom(source: MachineIdentitySource | null): UseMachineIdentity {
  const store = source ? storeFor(source) : null;
  const state = useSyncExternalStore(
    store ? store.subscribe : noopSubscribe,
    store ? () => store.state : getUnsupported,
    store ? () => store.state : getUnsupported,
  );
  const refresh = async () => { await store?.refresh(); };
  return { state, refresh, save: store ? store.save : UNSUPPORTED_SAVE };
}

export function useMachineIdentity(): UseMachineIdentity {
  return useMachineIdentityFrom(useOptionalHostClient());
}

/** The anonymous ("no account, Tailscale only") read the anon-gate lane shares: null until the host answered. */
export function isAnonymousIdentity(state: MachineIdentityState): boolean | null {
  return state.status === "ready" ? state.identity.account === "anonymous" : null;
}

/** The first letter an avatar shows for a name (first grapheme, upper-cased when it has a case). */
export function avatarInitial(name: string): string {
  const trimmed = name.trim();
  if (trimmed.length === 0) return "";
  const first = [...trimmed][0] ?? "";
  return first.toLocaleUpperCase();
}
