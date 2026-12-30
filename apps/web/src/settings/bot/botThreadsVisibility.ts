// Showing bot conversations in Threads is a per-device opt-in. They remain available in Bots.
import { useSyncExternalStore } from "react";
import { windowLocalStorage as storage } from "~/lib/browserStorage.ts";

export const SHOW_BOT_CONVERSATIONS_KEY = "goat2:threads:show-bot-conversations";
const CHANGE_EVENT = "goat2:show-bot-conversations-changed";

export function readShowBotConversationsInThreads(): boolean {
  try {
    return storage()?.getItem(SHOW_BOT_CONVERSATIONS_KEY) === "1";
  } catch {
    return false;
  }
}

/** Saves the choice on this device; returns false when the browser refused to store it (the switch then reads back off). */
export function writeShowBotConversationsInThreads(on: boolean): boolean {
  const store = storage();
  if (!store) return false;
  try {
    if (on) store.setItem(SHOW_BOT_CONVERSATIONS_KEY, "1");
    else store.removeItem(SHOW_BOT_CONVERSATIONS_KEY);
  } catch {
    return false;
  } finally {
    window.dispatchEvent(new Event(CHANGE_EVENT));
  }
  return true;
}

function subscribe(onChange: () => void): () => void {
  if (typeof window === "undefined") return () => {};
  const onStorage = (e: StorageEvent) => { if (e.key === null || e.key === SHOW_BOT_CONVERSATIONS_KEY) onChange(); };
  window.addEventListener(CHANGE_EVENT, onChange);
  window.addEventListener("storage", onStorage);
  return () => {
    window.removeEventListener(CHANGE_EVENT, onChange);
    window.removeEventListener("storage", onStorage);
  };
}

export function useShowBotConversationsInThreads(): boolean {
  return useSyncExternalStore(subscribe, readShowBotConversationsInThreads, () => false);
}
