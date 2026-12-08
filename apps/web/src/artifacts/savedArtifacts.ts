// GOAT 2 (ART-UX, owner 2026-12-08): what the person saved with "Save as artifact" from a live visual or an html.render
// page, per thread and source (the visual's id, the page's attachment id), so a chip under that visual or page opens
// the saved artifact in the side panel, as an agent's artifact.create gets a chip under its turn. A UI save writes no
// tool row into the thread, so this browser keeps the link (localStorage, at most MAX entries, newest kept).
import { useSyncExternalStore } from "react";
import type { MachineRef } from "@goat2/contracts-rs";

export interface SavedArtifact {
  readonly artifactId: string;
  readonly machine: MachineRef | null;
  readonly version: number;
  readonly title: string;
  readonly kind: string;
}

const STORAGE_KEY = "goat2:saved-artifacts";
const MAX = 200;
const listeners = new Set<() => void>();
let entries: Map<string, SavedArtifact> | null = null;

const keyOf = (threadId: string, sourceKey: string) => threadId + "\u0000" + sourceKey;

function isSaved(value: unknown): value is SavedArtifact {
  if (typeof value !== "object" || value === null) return false;
  const v = value as Record<string, unknown>;
  const machine = v.machine as Record<string, unknown> | null | undefined;
  return typeof v.artifactId === "string" && /^art_[A-Za-z0-9]{1,64}$/.test(v.artifactId) && typeof v.version === "number" &&
    typeof v.title === "string" && typeof v.kind === "string" &&
    (machine === null || (typeof machine === "object" && typeof machine.nodeId === "string" && typeof machine.name === "string"));
}

function load(): Map<string, SavedArtifact> {
  if (entries) return entries;
  entries = new Map();
  try {
    const raw = typeof window === "undefined" ? null : window.localStorage.getItem(STORAGE_KEY);
    const parsed: unknown = raw ? JSON.parse(raw) : [];
    if (Array.isArray(parsed)) {
      for (const pair of parsed) {
        if (Array.isArray(pair) && typeof pair[0] === "string" && isSaved(pair[1])) entries.set(pair[0], pair[1]);
      }
    }
  } catch {
    // Unreadable storage keeps nothing; a new save still shows its chip for this session.
  }
  return entries;
}

export function rememberSavedArtifact(threadId: string, sourceKey: string, saved: SavedArtifact) {
  const map = load();
  const key = keyOf(threadId, sourceKey);
  map.delete(key);
  map.set(key, saved);
  while (map.size > MAX) map.delete(map.keys().next().value as string);
  entries = new Map(map);
  try {
    window.localStorage.setItem(STORAGE_KEY, JSON.stringify([...entries]));
  } catch {
    // Storage can be unavailable (private windows); the chip still shows for this session.
  }
  for (const listener of listeners) listener();
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
}

/** The artifact saved from this source in this thread, if any. */
export function useSavedArtifact(threadId: string | null, sourceKey: string | null): SavedArtifact | null {
  return useSyncExternalStore(
    subscribe,
    () => (threadId === null || sourceKey === null ? null : (load().get(keyOf(threadId, sourceKey)) ?? null)),
    () => null,
  );
}
