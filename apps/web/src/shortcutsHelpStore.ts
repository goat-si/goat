import { subscribeToSet } from "./lib/subscribeToSet.ts";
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

export const subscribeShortcutsHelp = subscribeToSet(listeners);

export function useShortcutsHelpOpen(): boolean {
  return useSyncExternalStore(
    subscribeShortcutsHelp,
    readShortcutsHelpOpen,
    readShortcutsHelpOpen,
  );
}
