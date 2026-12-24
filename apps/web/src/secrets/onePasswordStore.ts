// The 1Password accounts of a machine (secret_providers). Settings, the request card and the add-secret dialog share one
// list per client and machine. An account is a name for the 1Password CLI, never a credential.
import { useSyncExternalStore } from "react";
import type { MachineRef, OnePasswordAccount, SecretProvidersReply, SecretProvidersRequest } from "@goat2/contracts-rs";
import { isOnePasswordReference } from "@goat2/contracts";
import type { HostClient } from "../host/client.ts";
import type { CommandBody } from "../host/wire.ts";

export interface OnePasswordState {
  /** hidden: this host does not serve accounts, or not to this window. */
  readonly kind: "hidden" | "loading" | "ready" | "error";
  readonly revision: string;
  readonly accounts: readonly OnePasswordAccount[];
  /** Why the list could not be read, in the host's words. */
  readonly message: string | null;
}

export type OnePasswordResult =
  | { readonly ok: true; readonly reply: SecretProvidersReply }
  | { readonly ok: false; readonly reason: string; readonly message: string | null };

export interface OnePasswordStore {
  readonly subscribe: (onChange: () => void) => () => void;
  readonly get: () => OnePasswordState;
  readonly send: (request: SecretProvidersRequest) => Promise<OnePasswordResult>;
}

const HIDDEN: OnePasswordState = { kind: "hidden", revision: "", accounts: [], message: null };
const NONE: OnePasswordStore = {
  subscribe: () => () => {},
  get: () => HIDDEN,
  send: async () => ({ ok: false, reason: "not_available", message: null }),
};

function createStore(client: HostClient, machine: MachineRef | undefined): OnePasswordStore {
  let state = HIDDEN;
  let served = false;
  let stop: (() => void) | null = null;
  const watchers = new Set<() => void>();
  const publish = (next: OnePasswordState) => {
    state = next;
    for (const watcher of watchers) watcher();
  };
  const send = async (request: SecretProvidersRequest): Promise<OnePasswordResult> => {
    const body: CommandBody = { type: "secret_providers", request, ...(machine ? { machine } : {}) };
    const result = await client.command(body);
    const reply = result.ok ? result.value?.secretProviders : undefined;
    if (reply) {
      publish({ kind: "ready", revision: reply.revision, accounts: reply.accounts, message: null });
      return { ok: true, reply };
    }
    return { ok: false, reason: result.error?.reason ?? "internal", message: result.error?.message ?? null };
  };
  const load = async () => {
    if (state.kind !== "ready") publish({ ...HIDDEN, kind: "loading" });
    const result = await send({ op: "list" });
    if (result.ok || !served) return;
    publish(result.reason === "not_allowed" ? HIDDEN : { ...HIDDEN, kind: "error", message: result.message });
  };
  return {
    subscribe: (onChange) => {
      watchers.add(onChange);
      stop ??= client.watchHostStatus((status) => {
        const now = status?.secretProviders === true;
        if (now === served) return;
        served = now;
        if (now) void load();
        else publish(HIDDEN);
      });
      return () => {
        watchers.delete(onChange);
        if (watchers.size > 0) return;
        stop?.();
        stop = null;
        // The next view reads the list again: somebody may have edited it elsewhere.
        served = false;
      };
    },
    get: () => state,
    send,
  };
}

const stores = new WeakMap<HostClient, Map<string, OnePasswordStore>>();

export function onePasswordStore(client: HostClient | null, machine?: MachineRef): OnePasswordStore {
  if (!client || typeof client.watchHostStatus !== "function") return NONE;
  let byMachine = stores.get(client);
  if (!byMachine) stores.set(client, (byMachine = new Map()));
  const key = machine?.nodeId ?? "";
  let store = byMachine.get(key);
  if (!store) byMachine.set(key, (store = createStore(client, machine)));
  return store;
}

export function useOnePassword(
  client: HostClient | null,
  { machine, active = true }: { readonly machine?: MachineRef | undefined; readonly active?: boolean } = {},
): OnePasswordState & { readonly send: OnePasswordStore["send"] } {
  const store = active ? onePasswordStore(client, machine) : NONE;
  const state = useSyncExternalStore(store.subscribe, store.get, store.get);
  return { ...state, send: store.send };
}

/** What a reference to this account starts with. */
export const referencePrefix = (account: OnePasswordAccount | undefined): string =>
  account?.vault ? "op://" + account.vault + "/" : "op://";

/** The full reference in value, or null. op://item/field takes the account's default vault. */
export function readReference(value: string, account: OnePasswordAccount | undefined): string | null {
  const text = value.trim();
  if (isOnePasswordReference(text)) return text;
  const rest = text.startsWith("op://") ? text.slice("op://".length) : null;
  if (rest === null || !account?.vault || rest.split("?")[0]?.split("/").length !== 2) return null;
  const full = referencePrefix(account) + rest;
  return isOnePasswordReference(full) ? full : null;
}
