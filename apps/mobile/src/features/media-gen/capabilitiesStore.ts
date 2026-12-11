import { useSyncExternalStore } from "react";
import type { EnvironmentId } from "@goat2/contracts";
import type { Goat2PenConnectionTarget } from "@goat2/client-runtime/connection";
import { resolveMediaStudioModel, type MediaCapabilitiesResponse } from "@goat2/client";
import { fetchMobileMediaCapabilities } from "./api";
import { getMobileMediaStudioDraft, updateMobileMediaStudioDraft } from "./events";

export interface MobileMediaCapabilitiesState {
  readonly status: "idle" | "loading" | "ready" | "error";
  readonly data: MediaCapabilitiesResponse | null;
  readonly error: string | null;
}

const IDLE_STATE: MobileMediaCapabilitiesState = {
  status: "idle",
  data: null,
  error: null,
};

const listeners = new Set<() => void>();
let snapshotMap: ReadonlyMap<string, MobileMediaCapabilitiesState> = new Map();
const inFlightByKey = new Set<string>();
const subscriberCache = new WeakMap<Goat2PenConnectionTarget, (listener: () => void) => () => void>();

function emit(): void {
  for (const listener of listeners) listener();
}

function setStateForKey(key: string, next: MobileMediaCapabilitiesState): void {
  const prev = snapshotMap.get(key)?.data ?? null;
  if (prev && (next.status === "ready" || next.status === "error")) {
    // Pin an implicit default `(provider, modelId)` before replacing OR clearing capabilities (on
    // refresh error) so a subsequent refresh can never silently switch to another (paid) route.
    const envId = key as EnvironmentId;
    const currentDraft = getMobileMediaStudioDraft(envId);
    if (currentDraft.modelId === null) {
      const active = resolveMediaStudioModel(prev, currentDraft);
      if (active) {
        updateMobileMediaStudioDraft(envId, (d) =>
          d.modelId === null ? { ...d, provider: active.provider, modelId: active.modelId } : d,
        );
      }
    }
  }
  const updated = new Map(snapshotMap);
  updated.set(key, next);
  snapshotMap = updated;
  emit();
}

export function applyMobileMediaCapabilities(
  key: string,
  data: MediaCapabilitiesResponse,
): void {
  setStateForKey(key, { status: "ready", data, error: null });
}

export function ensureMobileMediaCapabilitiesLoaded(
  key: string,
  target: Goat2PenConnectionTarget,
  force = false,
): void {
  const current = snapshotMap.get(key);
  if (!force && (current?.status === "ready" || inFlightByKey.has(key))) return;
  inFlightByKey.add(key);
  setStateForKey(key, {
    status: "loading",
    data: current?.data ?? null,
    error: null,
  });
  fetchMobileMediaCapabilities(target)
    .then((data) => {
      setStateForKey(key, { status: "ready", data, error: null });
    })
    .catch((err: unknown) => {
      const message = err instanceof Error ? err.message : "Failed to load media capabilities.";
      setStateForKey(key, { status: "error", data: null, error: message });
    })
    .finally(() => {
      inFlightByKey.delete(key);
    });
}

function noopSubscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

function subscriberForTarget(
  key: string | null,
  target: Goat2PenConnectionTarget | null,
): (listener: () => void) => () => void {
  if (!key || !target) return noopSubscribe;
  let sub = subscriberCache.get(target);
  if (!sub) {
    sub = (listener: () => void) => {
      listeners.add(listener);
      queueMicrotask(() => {
        ensureMobileMediaCapabilitiesLoaded(key, target);
      });
      return () => {
        listeners.delete(listener);
      };
    };
    subscriberCache.set(target, sub);
  }
  return sub;
}

function getAllSnapshots(): ReadonlyMap<string, MobileMediaCapabilitiesState> {
  return snapshotMap;
}

export function useMobileMediaCapabilities(
  key: string | null,
  target: Goat2PenConnectionTarget | null,
): MobileMediaCapabilitiesState {
  const map = useSyncExternalStore(
    subscriberForTarget(key, target),
    getAllSnapshots,
    getAllSnapshots,
  );
  if (!key) return IDLE_STATE;
  return map.get(key) ?? IDLE_STATE;
}
