import * as ReactNavigation from "@react-navigation/native";
import type { Context } from "react";

import {
  registerRouteFocusNavigationContext,
  useOptionalRouteFocused,
  useOptionalScreenActive,
  type RouteFocusSource,
} from "./routeFocusContext";

// Suites that mock @react-navigation/native without NavigationContext throw on access.
function readNavigationContext(): Context<RouteFocusSource | undefined> | undefined {
  try {
    return ReactNavigation.NavigationContext as Context<RouteFocusSource | undefined> | undefined;
  } catch {
    return undefined;
  }
}

registerRouteFocusNavigationContext(readNavigationContext());

/**
 * Whether the route this component renders in has the focus. Unlike useIsFocused it reads true
 * outside a navigator (root overlays, previews, tests), so shared components can call it anywhere.
 */
export const useRouteFocused = useOptionalRouteFocused;

/**
 * True while the app is active, this component's route has the focus and its pane is shown: the
 * gate for repeating timers, polling and endless animations, which burn battery and heat the phone
 * when nobody sees them. A hidden workspace tab keeps the focus of the route it shares, so the pane
 * decides there.
 */
export const useScreenActive = useOptionalScreenActive;
