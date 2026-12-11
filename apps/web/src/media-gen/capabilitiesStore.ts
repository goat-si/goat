import { useSyncExternalStore } from "react";
import type { MediaCapabilitiesResponse } from "@goat2/contracts-rs";
import { fetchMediaCapabilities, isMediaGenApiAvailable } from "./api.ts";

export interface MediaCapabilitiesState {
  readonly status: "idle" | "loading" | "ready" | "error";
  readonly data: MediaCapabilitiesResponse | null;
  readonly error: string | null;
}

const listeners = new Set<() => void>();
let state: MediaCapabilitiesState = { status: "idle", data: null, error: null };
let inFlight: Promise<void> | null = null;

function emit(): void {
  for (const listener of listeners) listener();
}

export function ensureMediaCapabilitiesLoaded(force = false): void {
  if (!force && (state.status === "ready" || inFlight)) return;
  if (!isMediaGenApiAvailable()) {
    state = { status: "error", data: null, error: "no_host" };
    emit();
    return;
  }
  state = { ...state, status: "loading", error: null };
  emit();
  inFlight = fetchMediaCapabilities()
    .then((data) => {
      state = { status: "ready", data, error: null };
      emit();
    })
    .catch((err: unknown) => {
      const msg =
        typeof err === "object" && err !== null && "message" in err && typeof err.message === "string"
          ? err.message
          : "Failed to load media capabilities.";
      state = { status: "error", data: null, error: msg };
      emit();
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
  state = { status: "ready", data, error: null };
  emit();
}

export function useMediaCapabilities(): MediaCapabilitiesState {
  return useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
}
