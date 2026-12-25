// How often a chat was asked to open its model picker, which ModelChip opens on (openRequestNonce): by the
// modelPicker.toggle shortcut, or by a control of the chat itself.
import { useState, useSyncExternalStore } from "react";
import { useLatestRef } from "../lib/useLatest.ts";
import { subscribeModelPickerToggle, type ModelPickerToggleRequest } from "./v1ShortcutsDispatch.ts";

interface ModelPickerRequests {
  readonly nonce: number;
  readonly request: () => void;
}

/** accepts says whether the shortcut means this chat; the dispatcher asks every mounted one. */
export function useModelPickerRequests(accepts: (request: ModelPickerToggleRequest) => boolean): ModelPickerRequests {
  const latest = useLatestRef(accepts);
  const [source] = useState(() => {
    let nonce = 0;
    const listeners = new Set<() => void>();
    const request = () => {
      nonce += 1;
      for (const listener of listeners) listener();
    };
    return {
      request,
      read: () => nonce,
      subscribe: (listener: () => void) => {
        listeners.add(listener);
        const stop = subscribeModelPickerToggle((toggle) => {
          if (!latest.current(toggle)) return false;
          request();
          return true;
        });
        return () => {
          listeners.delete(listener);
          stop();
        };
      },
    };
  });
  return { nonce: useSyncExternalStore(source.subscribe, source.read, source.read), request: source.request };
}
