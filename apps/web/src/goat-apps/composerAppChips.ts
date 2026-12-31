// Reactive store for structured context chips attached from sandboxed GOAT Apps via
// window.goat.composer.attachChip({ appId, kind, id, label, summary, meta }).
import { useSyncExternalStore } from "react";
import { NEW_THREAD_DRAFT_KEY } from "../composer/composerDraftStore.ts";
import { sanitizeComposerAppChip, type ComposerAppChip } from "./types.ts";

export interface AttachedAppChip extends ComposerAppChip {
  readonly chipKey: string;
  readonly attachedAtMs: number;
}

const EMPTY_CHIPS: readonly AttachedAppChip[] = Object.freeze([]);
const MAX_APP_CHIPS_PER_DRAFT = 16;

let activeComposerDraftKey: string = NEW_THREAD_DRAFT_KEY;
const chipsByDraftKey = new Map<string, readonly AttachedAppChip[]>();
const listeners = new Set<() => void>();

function notify(): void {
  for (const listener of listeners) listener();
}

export function chipIdentityKey(chip: Pick<ComposerAppChip, "appId" | "kind" | "id">): string {
  return `${chip.appId}:${chip.kind}:${chip.id}`;
}

/** Tracks the active composer draft key so right-dock or full-tab apps attach to the open thread. */
export function setActiveComposerDraftKey(draftKey: string | null | undefined): void {
  activeComposerDraftKey = draftKey && draftKey.trim().length > 0 ? draftKey : NEW_THREAD_DRAFT_KEY;
}

export function getAppComposerChips(draftKey: string): readonly AttachedAppChip[] {
  return chipsByDraftKey.get(draftKey) ?? EMPTY_CHIPS;
}

export function attachAppComposerChip(
  rawChip: unknown,
  targetDraftKey?: string | null,
): AttachedAppChip | null {
  const sanitized = sanitizeComposerAppChip(rawChip);
  if (!sanitized) return null;
  const key = targetDraftKey && targetDraftKey.trim().length > 0 ? targetDraftKey : activeComposerDraftKey;
  const chipKey = chipIdentityKey(sanitized);
  const current = chipsByDraftKey.get(key) ?? EMPTY_CHIPS;
  const attached: AttachedAppChip = {
    ...sanitized,
    chipKey,
    attachedAtMs: Date.now(),
  };
  const existingIdx = current.findIndex((item) => item.chipKey === chipKey);
  const next =
    existingIdx >= 0
      ? current.map((item, idx) => (idx === existingIdx ? attached : item))
      : [...current, attached].slice(-MAX_APP_CHIPS_PER_DRAFT);
  chipsByDraftKey.set(key, Object.freeze(next));
  notify();
  return attached;
}

export function removeAppComposerChip(draftKey: string, chipKey: string): void {
  const current = chipsByDraftKey.get(draftKey);
  if (!current || current.length === 0) return;
  const next = current.filter((item) => item.chipKey !== chipKey);
  if (next.length === current.length) return;
  if (next.length === 0) chipsByDraftKey.delete(draftKey);
  else chipsByDraftKey.set(draftKey, Object.freeze(next));
  notify();
}

export function clearAppComposerChips(draftKey: string): void {
  if (!chipsByDraftKey.has(draftKey)) return;
  chipsByDraftKey.delete(draftKey);
  notify();
}

export function subscribeAppComposerChips(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function useAppComposerChips(draftKey: string | null): readonly AttachedAppChip[] {
  const key = draftKey ?? activeComposerDraftKey;
  return useSyncExternalStore(
    subscribeAppComposerChips,
    () => getAppComposerChips(key),
    () => EMPTY_CHIPS,
  );
}

/** Formats attached app context chips into clean structured context lines prepended on send. */
export function formatAppComposerChipsForSend(chips: readonly AttachedAppChip[]): string {
  if (chips.length === 0) return "";
  const lines = chips.map((chip) => {
    const header = `[App Context: ${chip.appId}/${chip.kind}:${chip.id} — ${chip.label}]`;
    const parts = [header];
    if (chip.summary) parts.push(chip.summary);
    if (chip.meta && Object.keys(chip.meta).length > 0) {
      try {
        parts.push(JSON.stringify(chip.meta));
      } catch {
        // Skip non-serializable metadata defensively.
      }
    }
    return parts.join(" ");
  });
  return lines.join("\n");
}

export function __resetAppComposerChipsForTests(): void {
  chipsByDraftKey.clear();
  activeComposerDraftKey = NEW_THREAD_DRAFT_KEY;
  notify();
}
