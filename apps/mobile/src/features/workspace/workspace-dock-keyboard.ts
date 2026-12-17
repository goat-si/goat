import { useSyncExternalStore } from "react";
import { AppState } from "react-native";
import { KeyboardController, KeyboardEvents } from "react-native-keyboard-controller";

type Subscription = { remove(): void };
type KeyboardEventName = "keyboardWillShow" | "keyboardDidShow" | "keyboardDidHide";

export interface DockKeyboardSources {
  readonly isVisible: () => boolean;
  readonly onKeyboard: (event: KeyboardEventName, listener: () => void) => Subscription;
  readonly onAppState: (listener: (state: string) => void) => Subscription | undefined;
}

/**
 * Whether the keyboard is up, as far as the bottom dock is concerned.
 *
 * keyboard-controller's own flag turns false only on keyboardDidHide, which its iOS observer derives from
 * keyboardWillHide. iOS sends no keyboardWillHide when the app goes to the background with the keyboard up, and
 * sends keyboardWillShow again on return only while an input still holds focus. A chat screen popped or reset
 * away in between (a link from another app, a notification) leaves that flag true with no keyboard on screen,
 * and the dock would stay hidden until the next keyboard cycle. So leaving for the background counts as the
 * keyboard going away; a keyboard that really comes back announces itself with keyboardWillShow.
 */
export function createDockKeyboardStore(sources: DockKeyboardSources) {
  let visible = false;
  let installed = false;
  const listeners = new Set<() => void>();
  const set = (next: boolean) => {
    if (visible === next) return;
    visible = next;
    for (const listener of listeners) listener();
  };
  // Installed once and kept: a background reset must hold even while no dock is mounted.
  const install = () => {
    if (installed) return;
    installed = true;
    visible = sources.isVisible();
    sources.onKeyboard("keyboardWillShow", () => set(true));
    sources.onKeyboard("keyboardDidShow", () => set(true));
    sources.onKeyboard("keyboardDidHide", () => set(false));
    sources.onAppState((state) => {
      if (state === "background") set(false);
    });
  };
  return {
    subscribe(listener: () => void) {
      install();
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    getSnapshot() {
      install();
      return visible;
    },
  };
}

let dockKeyboard: ReturnType<typeof createDockKeyboardStore> | undefined;
function dockKeyboardStore() {
  dockKeyboard ??= createDockKeyboardStore({
    isVisible: () => KeyboardController.isVisible(),
    onKeyboard: (event, listener) => KeyboardEvents.addListener(event, listener),
    onAppState: (listener) => AppState.addEventListener("change", listener),
  });
  return dockKeyboard;
}

export function useDockKeyboardVisible(): boolean {
  const store = dockKeyboardStore();
  return useSyncExternalStore(store.subscribe, store.getSnapshot, store.getSnapshot);
}
