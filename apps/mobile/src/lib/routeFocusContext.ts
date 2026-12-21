import { use, useCallback, useSyncExternalStore, type Context } from "react";

import { useAppActive } from "./appState";
import { usePaneVisible } from "./paneVisibility";

export interface RouteFocusSource {
  isFocused(): boolean;
  addListener(type: "focus" | "blur", listener: () => void): () => void;
}

let navigationContext: Context<RouteFocusSource | undefined> | undefined;

/**
 * Registers React Navigation's `NavigationContext` once at app startup (and in `screenActivity.ts`)
 * so low-level hooks and shared UI primitives can observe route focus without statically importing
 * `@react-navigation/native`.
 */
export function registerRouteFocusNavigationContext(
  context: Context<RouteFocusSource | undefined> | undefined,
): void {
  navigationContext = context;
}

const noop = () => undefined;

/**
 * Whether the route this component renders in has the focus. Reads `true` outside a navigator or
 * before navigation context registration, so shared components and unit tests can call it safely.
 */
export function useOptionalRouteFocused(): boolean {
  const navigation = navigationContext === undefined ? undefined : use(navigationContext);
  const subscribe = useCallback(
    (onChange: () => void) => {
      if (navigation === undefined) return noop;
      const removeFocus = navigation.addListener("focus", onChange);
      const removeBlur = navigation.addListener("blur", onChange);
      return () => {
        removeFocus();
        removeBlur();
      };
    },
    [navigation],
  );
  const read = () => navigation?.isFocused() ?? true;
  return useSyncExternalStore(subscribe, read, read);
}

/**
 * True while the app is active, this component's route has the focus, and its pane is shown.
 */
export function useOptionalScreenActive(): boolean {
  const focused = useOptionalRouteFocused();
  const appActive = useAppActive();
  const paneVisible = usePaneVisible();
  return focused && appActive && paneVisible;
}
