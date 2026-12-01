// Lightweight reactive undo store for sidebar thread actions (archive, delete, hide, unpin).
import { useSyncExternalStore } from "react";

export type SidebarUndoActionKind = "archive" | "delete" | "hide" | "unpin" | "snooze" | "settle";

export interface SidebarUndoEntry {
  readonly id: string;
  readonly kind: SidebarUndoActionKind;
  readonly summary: string;
  readonly onUndo: () => void | Promise<void>;
  readonly createdAt: number;
}

export interface PushSidebarUndoInput {
  readonly id?: string;
  readonly kind: SidebarUndoActionKind;
  readonly summary: string;
  readonly onUndo: () => void | Promise<void>;
  /** Auto-dismiss timeout in milliseconds. Pass 0 to disable auto-dismiss. Defaults to 8000ms. */
  readonly ttlMs?: number;
}

const DEFAULT_UNDO_TTL_MS = 8000;

let currentEntry: SidebarUndoEntry | null = null;
let dismissTimer: ReturnType<typeof setTimeout> | null = null;
let nextId = 1;
const listeners = new Set<() => void>();

function notify() {
  for (const listener of listeners) listener();
}

function clearTimer() {
  if (dismissTimer !== null) {
    clearTimeout(dismissTimer);
    dismissTimer = null;
  }
}

export function getSidebarUndo(): SidebarUndoEntry | null {
  return currentEntry;
}

export function subscribeSidebarUndo(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function pushSidebarUndo(input: PushSidebarUndoInput): string {
  clearTimer();
  const id = input.id ?? `sidebar-undo-${nextId++}`;
  currentEntry = {
    id,
    kind: input.kind,
    summary: input.summary,
    onUndo: input.onUndo,
    createdAt: Date.now(),
  };
  const ttlMs = input.ttlMs ?? DEFAULT_UNDO_TTL_MS;
  if (ttlMs > 0) {
    dismissTimer = setTimeout(() => {
      if (currentEntry?.id === id) {
        currentEntry = null;
        dismissTimer = null;
        notify();
      }
    }, ttlMs);
  }
  notify();
  return id;
}

export function clearSidebarUndo(id?: string): void {
  if (currentEntry === null) return;
  if (id !== undefined && currentEntry.id !== id) return;
  clearTimer();
  currentEntry = null;
  notify();
}

export function useSidebarUndo(): SidebarUndoEntry | null {
  return useSyncExternalStore(subscribeSidebarUndo, getSidebarUndo, () => null);
}
