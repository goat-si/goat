// "Fold long bot answers" (#4245, owner report 2026-12-07): a setting of this device only, kept in localStorage and off
// by default, so a long bot answer shows in full. On folds long answers behind Show more as the bot chat did before
// (BotTimelineOverlay.tsx). Settings > Appearance (AppearanceSettingsScreen.tsx) holds the switch.
import { useSyncExternalStore } from "react";

export const FOLD_LONG_BOT_ANSWERS_KEY = "goat2:bot-chat:fold-long-answers";
const CHANGE_EVENT = "goat2:fold-long-bot-answers-changed";

function storage(): Storage | null {
  try {
    return typeof window === "undefined" ? null : window.localStorage;
  } catch {
    // Storage access can throw (privacy mode, sandboxed frames): the setting then reads as off.
    return null;
  }
}

export function readFoldLongBotAnswers(): boolean {
  try {
    return storage()?.getItem(FOLD_LONG_BOT_ANSWERS_KEY) === "1";
  } catch {
    return false;
  }
}

/** Saves the choice on this device; returns false when the browser refused to store it (the switch then reads back off). */
export function writeFoldLongBotAnswers(on: boolean): boolean {
  const store = storage();
  if (!store) return false;
  try {
    if (on) store.setItem(FOLD_LONG_BOT_ANSWERS_KEY, "1");
    else store.removeItem(FOLD_LONG_BOT_ANSWERS_KEY);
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
  return useSyncExternalStore(subscribe, readFoldLongBotAnswers, () => false);
}
