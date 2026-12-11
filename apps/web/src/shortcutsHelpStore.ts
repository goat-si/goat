// Lightweight external store for the in-app Keyboard Shortcuts cheatsheet dialog.
// Uses useSyncExternalStore with zero React effect hooks.
import { useSyncExternalStore } from "react";

let shortcutsHelpOpen = false;
const listeners = new Set<() => void>();

function emit(): void {
  for (const listener of [...listeners]) {
    listener();
  }
}

export function openShortcutsHelp(): void {
  if (shortcutsHelpOpen) return;
  shortcutsHelpOpen = true;
  emit();
}

export function closeShortcutsHelp(): void {
  if (!shortcutsHelpOpen) return;
  shortcutsHelpOpen = false;
  emit();
}

export function toggleShortcutsHelp(): void {
  shortcutsHelpOpen = !shortcutsHelpOpen;
  emit();
}

export function readShortcutsHelpOpen(): boolean {
  return shortcutsHelpOpen;
}

export function subscribeShortcutsHelp(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function useShortcutsHelpOpen(): boolean {
  return useSyncExternalStore(
    subscribeShortcutsHelp,
    readShortcutsHelpOpen,
    readShortcutsHelpOpen,
  );
}
