import { useSyncExternalStore } from "react";

import { defaultHotShellKvStore } from "../../persistence/hot-shell-store";
import type { MobileBotSuggestionId } from "./mobileBotSuggestions";

// Suggestions the person hid on this device, per computer and bot, newest last and at most 200.
// Hiding takes effect at once; if storing fails it lasts for this session only.
const storageKey = "goat.bot-suggested-hidden.v1";
const MAX_HIDDEN = 200;

let hidden: ReadonlyArray<string> | null = null;
const listeners = new Set<() => void>();

const keyOf = (environmentId: string, botId: string, id: MobileBotSuggestionId) =>
  [environmentId, botId, id].join("\u0000");

function read(): ReadonlyArray<string> {
  if (hidden !== null) return hidden;
  let stored: ReadonlyArray<string> = [];
  try {
    const raw = defaultHotShellKvStore.getStringSync(storageKey);
    const value: unknown = raw === null ? [] : JSON.parse(raw);
    if (Array.isArray(value))
      stored = value.filter((key): key is string => typeof key === "string");
  } catch {
    // Unreadable storage reads as nothing hidden.
  }
  hidden = stored;
  return hidden;
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

/** The suggestions hidden for this bot on this computer. */
export function useMobileBotSuggestedHidden(
  environmentId: string | null,
  botId: string,
): ReadonlySet<MobileBotSuggestionId> {
  const keys = useSyncExternalStore(subscribe, read, read);
  if (environmentId === null) return new Set();
  const ids: ReadonlyArray<MobileBotSuggestionId> = ["pair-computer", "new-routine", "customize"];
  return new Set(ids.filter((id) => keys.includes(keyOf(environmentId, botId, id))));
}

export function hideMobileBotSuggestion(
  environmentId: string,
  botId: string,
  id: MobileBotSuggestionId,
): void {
  const key = keyOf(environmentId, botId, id);
  hidden = [...read().filter((item) => item !== key), key].slice(-MAX_HIDDEN);
  for (const listener of listeners) listener();
  try {
    defaultHotShellKvStore.setStringSync(storageKey, JSON.stringify(hidden));
  } catch {
    // Hidden for this session only.
  }
}

/** Forgets what was read, so the next read comes from storage again, as after a restart. */
export function forgetMobileBotSuggestedHiddenRead(): void {
  hidden = null;
}

export const MOBILE_BOT_SUGGESTED_HIDDEN_KEY = storageKey;
