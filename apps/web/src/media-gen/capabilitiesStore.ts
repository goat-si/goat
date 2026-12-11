import { useSyncExternalStore } from "react";
import type { MediaCapabilitiesResponse } from "@goat2/contracts-rs";
import { fetchMediaCapabilities, isMediaGenApiAvailable } from "./api.ts";

export interface MediaCapabilitiesState {
  readonly status: "idle" | "loading" | "ready" | "error";
  readonly data: MediaCapabilitiesResponse | null;
  readonly error: string | null;
}

const listeners = new Set<() => void>();
const beforeUpdateListeners = new Set<(prev: MediaCapabilitiesResponse) => void>();
let state: MediaCapabilitiesState = { status: "idle", data: null, error: null };
let inFlight: Promise<void> | null = null;

function emit(): void {
  for (const listener of listeners) listener();
}

function notifyBeforeSnapshotChange(): void {
  if (state.data) {
    for (const hook of beforeUpdateListeners) hook(state.data);
  }
}

function commitReadyCapabilities(data: MediaCapabilitiesResponse): void {
  notifyBeforeSnapshotChange();
  state = { status: "ready", data, error: null };
  emit();
}

function commitErrorCapabilities(error: string): void {
  notifyBeforeSnapshotChange();
  state = { status: "error", data: null, error };
  emit();
}

/** Register a synchronous hook invoked right before an existing ready capabilities snapshot is replaced. */
export function onBeforeMediaCapabilitiesUpdate(
  listener: (prev: MediaCapabilitiesResponse) => void,
): () => void {
  beforeUpdateListeners.add(listener);
  return () => {
    beforeUpdateListeners.delete(listener);
  };
}

export function ensureMediaCapabilitiesLoaded(force = false): void {
  if (!force && (state.status === "ready" || inFlight)) return;
  if (!isMediaGenApiAvailable()) {
    commitErrorCapabilities("no_host");
    return;
  }
  state = { ...state, status: "loading", error: null };
  emit();
  inFlight = fetchMediaCapabilities()
    .then((data) => {
      commitReadyCapabilities(data);
    })
    .catch((err: unknown) => {
      const msg =
        typeof err === "object" && err !== null && "message" in err && typeof err.message === "string"
          ? err.message
          : "Failed to load media capabilities.";
      commitErrorCapabilities(msg);
    })
    .finally(() => {
      inFlight = null;
    });
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

function getSnapshot(): MediaCapabilitiesState {
  return state;
}

export function applyMediaCapabilities(data: MediaCapabilitiesResponse): void {
  commitReadyCapabilities(data);
}

export function useMediaCapabilities(): MediaCapabilitiesState {
  return useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
}
