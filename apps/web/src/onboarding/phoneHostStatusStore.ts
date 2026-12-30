// Shared per-HostClient WS-push store helper for phoneAccountAdmitsStore and phoneSignKeyBindsStore.
import { visibleInterval } from "../lib/visibleInterval.ts";
import type { FleetHostHttpConfig } from "../fleet/fleetControlClient.ts";
import type { HostClient } from "../host/client.ts";
import type { FetchLike } from "../auth/cloudAccountApi.ts";

export interface ClientPhoneStore<T> {
  readonly subscribe: (listener: () => void) => () => void;
  readonly getSnapshot: () => ReadonlyArray<T>;
  readonly answer: (
    id: string,
    accept: boolean,
  ) => Promise<{ readonly ok: true; readonly state: string } | { readonly ok: false; readonly message: string }>;
}

export function sameJsonList<T>(a: ReadonlyArray<T>, b: ReadonlyArray<T>): boolean {
  return a === b || (a.length === b.length && JSON.stringify(a) === JSON.stringify(b));
}

export function createClientPhoneStoreFactory<T>(opts: {
  readonly empty: ReadonlyArray<T>;
  readonly pollMs: number;
  readonly getConfig: () => FleetHostHttpConfig | null;
  readonly getFetch: () => FetchLike | undefined;
  readonly pushKey: string;
  readonly listKey: string;
  readonly fetchFallback: (config: FleetHostHttpConfig, fetchImpl: FetchLike | undefined) => Promise<ReadonlyArray<T>>;
  readonly answerRemote: (
    config: FleetHostHttpConfig,
    id: string,
    accept: boolean,
    fetchImpl: FetchLike | undefined,
  ) => Promise<{ readonly ok: true; readonly state: string } | { readonly ok: false; readonly message: string }>;
  readonly answerNoop: (
    id: string,
    accept: boolean,
  ) => Promise<{ readonly ok: true; readonly state: string } | { readonly ok: false; readonly message: string }>;
  readonly idOf: (item: T) => string;
}): (client: HostClient | null) => ClientPhoneStore<T> {
  const noopStore: ClientPhoneStore<T> = {
    subscribe: () => () => {},
    getSnapshot: () => opts.empty,
    answer: opts.answerNoop,
  };
  const cache = new WeakMap<HostClient, ClientPhoneStore<T>>();

  return (client) => {
    if (client === null) return noopStore;
    const hit = cache.get(client);
    if (hit !== undefined) return hit;

    let current = opts.empty;
    const listeners = new Set<() => void>();
    let stopStatus: (() => void) | null = null;
    let stopFallback: (() => void) | null = null;
    let inFlight = false;

    const publish = (next: ReadonlyArray<T>): void => {
      if (sameJsonList(next, current)) return;
      current = next.length === 0 ? opts.empty : next;
      for (const l of [...listeners]) l();
    };
    const stopHttp = (): void => {
      stopFallback?.();
      stopFallback = null;
    };
    const pollOnce = async (): Promise<void> => {
      if (inFlight || listeners.size === 0) return;
      const config = opts.getConfig();
      if (!config) return;
      inFlight = true;
      try {
        publish(await opts.fetchFallback(config, opts.getFetch()));
      } catch {
        // Ignore transient local host / Pen restarts cleanly.
      } finally {
        inFlight = false;
      }
    };
    const startHttp = (): void => {
      if (stopFallback !== null || opts.getConfig() === null) return;
      const poll = () => void pollOnce();
      if (typeof document === "undefined" || document.visibilityState !== "hidden") poll();
      stopFallback = visibleInterval(poll, opts.pollMs);
    };

    const store: ClientPhoneStore<T> = {
      subscribe(listener) {
        listeners.add(listener);
        if (listeners.size === 1 && stopStatus === null) {
          if (typeof client.watchHostStatus === "function") {
            stopStatus = client.watchHostStatus((status) => {
              if (status === null) {
                stopHttp();
                return;
              }
              const rec = status as unknown as Record<string, unknown>;
              if (rec[opts.pushKey] === true || Array.isArray(rec[opts.listKey])) {
                stopHttp();
                publish((rec[opts.listKey] as ReadonlyArray<T> | undefined) ?? opts.empty);
              } else {
                startHttp();
              }
            });
          } else {
            startHttp();
          }
        }
        return () => {
          listeners.delete(listener);
          if (listeners.size === 0) {
            stopStatus?.();
            stopStatus = null;
            stopHttp();
          }
        };
      },
      getSnapshot: () => current,
      async answer(id, accept) {
        const config = opts.getConfig();
        if (!config) return { ok: false, message: "Local host unavailable." };
        const result = await opts.answerRemote(config, id, accept, opts.getFetch());
        if (result.ok) publish(current.filter((item) => opts.idOf(item) !== id));
        return result;
      },
    };
    cache.set(client, store);
    return store;
  };
}
