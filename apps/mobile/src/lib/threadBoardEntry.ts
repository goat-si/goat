import { useSyncExternalStore } from "react";
import type { SafeGTFn } from "../i18n/safeGT";

/**
 * A thread's Board as the rest of the thread screen sees it. MobileBoardHost publishes one entry per thread while
 * its board is available (ready, or known but failed); the header's Thread actions menu, the composer's /board and
 * the feed's board wake rows read it from their own subtrees and open the sheet through `open`.
 */
export interface BoardEntry {
  readonly needsYou: number;
  readonly active: number;
  readonly open: () => void;
}

const entries = new Map<string, BoardEntry>();
const listeners = new Set<() => void>();

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

function emit() {
  for (const listener of listeners) listener();
}

/** Publishes `key`'s entry (a `scopedThreadKey`); the returned cleanup removes it unless a newer one replaced it. */
export function publishBoardEntry(key: string, entry: BoardEntry): () => void {
  entries.set(key, entry);
  emit();
  return () => {
    if (entries.get(key) !== entry) return;
    entries.delete(key);
    emit();
  };
}

export function useBoardEntry(key: string | null): BoardEntry | null {
  return useSyncExternalStore(subscribe, () => (key === null ? null : (entries.get(key) ?? null)));
}

/** Opens `key`'s Board sheet; false when that thread has no available board. */
export function openBoard(key: string): boolean {
  const entry = entries.get(key);
  entry?.open();
  return entry !== undefined;
}

/** The Thread actions menu's Board subtitle: what needs the person, then who is working; nothing when both are 0. */
export function boardMenuSubtitle(
  entry: { readonly needsYou: number; readonly active: number },
  gt: SafeGTFn,
): string | undefined {
  const parts: string[] = [];
  if (entry.needsYou > 0) {
    parts.push(gt("{count, plural, one {# needs you} other {# need you}}", { count: entry.needsYou }));
  }
  if (entry.active > 0) parts.push(gt("{count} active", { count: entry.active }));
  return parts.length > 0 ? parts.join(" · ") : undefined;
}

/** The host's own board wake input text (goat2-board wake.rs BOARD_WAKE_TEXT_PREFIX); read only on system inputs. */
export const isBoardWakeText = (text: string) => text.startsWith("[board wake] ");
