// "Fold long bot answers" (#4245): a setting of this device only, kept in localStorage. On folds long answers behind
// Show more (BotTimelineOverlay.tsx); off shows every answer in full. Settings > Appearance (AppearanceSettingsScreen.tsx)
// holds the switch. Owner 2026-12-09: on by default on desktop/web, as on mobile (GoatBotCollapsibleBubble); turning it
// off is kept as "0", so an unset key, or no storage at all, reads as on.
import { useSyncExternalStore } from "react";

export const FOLD_LONG_BOT_ANSWERS_KEY = "goat2:bot-chat:fold-long-answers";
const CHANGE_EVENT = "goat2:fold-long-bot-answers-changed";

function storage(): Storage | null {
  try {
    return typeof window === "undefined" ? null : window.localStorage;
  } catch {
    // Storage access can throw (privacy mode, sandboxed frames): the setting then reads as on, the default.
    return null;
  }
}

export function readFoldLongBotAnswers(): boolean {
  try {
    return storage()?.getItem(FOLD_LONG_BOT_ANSWERS_KEY) !== "0";
  } catch {
    return true;
  }
}

/** Saves the choice on this device ("1" on, "0" off); returns false when the browser refused to store it (the switch then reads back on). */
export function writeFoldLongBotAnswers(on: boolean): boolean {
  const store = storage();
  if (!store) return false;
  try {
    store.setItem(FOLD_LONG_BOT_ANSWERS_KEY, on ? "1" : "0");
  } catch {
    return false;
  } finally {
    window.dispatchEvent(new Event(CHANGE_EVENT));
  }
  return true;
}

function subscribe(onChange: () => void): () => void {
  if (typeof window === "undefined") return () => {};
  const onStorage = (e: StorageEvent) => { if (e.key === null || e.key === FOLD_LONG_BOT_ANSWERS_KEY) onChange(); };
  window.addEventListener(CHANGE_EVENT, onChange);
  window.addEventListener("storage", onStorage);
  return () => {
    window.removeEventListener(CHANGE_EVENT, onChange);
    window.removeEventListener("storage", onStorage);
  };
}

export function useFoldLongBotAnswers(): boolean {
  return useSyncExternalStore(subscribe, readFoldLongBotAnswers, () => true);
}
