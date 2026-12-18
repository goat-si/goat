import * as ReactNavigation from "@react-navigation/native";
import { use, useCallback, useSyncExternalStore, type Context } from "react";

import { useAppActive } from "./appState";
import { usePaneVisible } from "./paneVisibility";

interface FocusSource {
  isFocused(): boolean;
  addListener(type: "focus" | "blur", listener: () => void): () => void;
}

// Suites that mock @react-navigation/native without NavigationContext throw on access.
function readNavigationContext(): Context<FocusSource | undefined> | undefined {
  try {
    return ReactNavigation.NavigationContext as Context<FocusSource | undefined> | undefined;
  } catch {
    return undefined;
  }
}

const NavigationContext = readNavigationContext();
const noop = () => undefined;

/**
 * Whether the route this component renders in has the focus. Unlike useIsFocused it reads true
 * outside a navigator (root overlays, previews, tests), so shared components can call it anywhere.
 */
export function useRouteFocused(): boolean {
  const navigation = NavigationContext === undefined ? undefined : use(NavigationContext);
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
 * True while the app is active, this component's route has the focus and its pane is shown: the
 * gate for repeating timers, polling and endless animations, which burn battery and heat the phone
 * when nobody sees them. A hidden workspace tab keeps the focus of the route it shares, so the pane
 * decides there.
 */
export function useScreenActive(): boolean {
  const focused = useRouteFocused();
  const appActive = useAppActive();
  const paneVisible = usePaneVisible();
  return focused && appActive && paneVisible;
}
