// Lightweight pub/sub store bridging active palette thread-search status from seam/state/queries.ts
// to V1CommandPalette.tsx so Verdicts 95 & 97 render outside role="listbox" without modifying lifted v1 files.
import { subscribeToSet } from "../lib/subscribeToSet.ts";
import { useSyncExternalStore } from "react";
import type {
  PaletteThreadSearchProgress,
  PaletteUnavailableSearchHost,
} from "./search.ts";

export interface PaletteSearchStatusSnapshot {
  readonly active: boolean;
  readonly query: string;
  readonly isPending: boolean;
  readonly resultCount: number;
  readonly hasMore: boolean;
  readonly unavailableHosts: ReadonlyArray<PaletteUnavailableSearchHost>;
  readonly allHostsFailed: boolean;
  readonly searchFailed: boolean;
  readonly indexProgress: PaletteThreadSearchProgress | null;
  readonly retryingHosts: boolean;
  readonly onRetryFailedPeers: () => void;
  readonly onRetryAll: () => void;
}

const NOOP = () => {};
const EMPTY_UNAVAILABLE: ReadonlyArray<PaletteUnavailableSearchHost> = [];

const EMPTY_SNAPSHOT: PaletteSearchStatusSnapshot = {
  active: false,
  query: "",
  isPending: false,
  resultCount: 0,
  hasMore: false,
  unavailableHosts: EMPTY_UNAVAILABLE,
  allHostsFailed: false,
  searchFailed: false,
  indexProgress: null,
  retryingHosts: false,
  onRetryFailedPeers: NOOP,
  onRetryAll: NOOP,
};

let currentSnapshot: PaletteSearchStatusSnapshot = EMPTY_SNAPSHOT;
const listeners = new Set<() => void>();
const subscribeStatus = subscribeToSet(listeners);

function notify(): void {
  for (const listener of listeners) {
    listener();
  }
}

export function publishPaletteSearchStatus(next: PaletteSearchStatusSnapshot): void {
  if (
    currentSnapshot.active === next.active &&
    currentSnapshot.query === next.query &&
    currentSnapshot.isPending === next.isPending &&
    currentSnapshot.resultCount === next.resultCount &&
    currentSnapshot.hasMore === next.hasMore &&
    currentSnapshot.allHostsFailed === next.allHostsFailed &&
    currentSnapshot.searchFailed === next.searchFailed &&
    currentSnapshot.indexProgress?.indexed === next.indexProgress?.indexed &&
    currentSnapshot.indexProgress?.total === next.indexProgress?.total &&
    currentSnapshot.retryingHosts === next.retryingHosts &&
    currentSnapshot.unavailableHosts === next.unavailableHosts &&
    currentSnapshot.onRetryFailedPeers === next.onRetryFailedPeers &&
    currentSnapshot.onRetryAll === next.onRetryAll
  ) {
    return;
  }
  currentSnapshot = next;
  notify();
}

export function clearPaletteSearchStatus(): void {
  if (currentSnapshot === EMPTY_SNAPSHOT) return;
  currentSnapshot = EMPTY_SNAPSHOT;
  notify();
}

export function usePaletteSearchStatus(): PaletteSearchStatusSnapshot {
  return useSyncExternalStore(
    subscribeStatus,
    () => currentSnapshot,
    () => EMPTY_SNAPSHOT,
  );
}
