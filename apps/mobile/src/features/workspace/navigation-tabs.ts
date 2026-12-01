import { useAtomValue } from "@effect/atom-react";
import { AsyncResult } from "effect/reactivity";
import { useMemo } from "react";
import {
  NAVIGATION_TAB_LABELS,
  navigationCustomizationAvailable,
  resolveHiddenNavigationTabs,
  enabledNavigationTabs,
  type NavigationTab,
} from "./navigation-tab-order";
import type { AppSymbolName } from "../../components/ui/AppSymbol";
import { mobilePreferencesAtom } from "../../state/preferences";
import { resolveWorkspaceTabOrder } from "./workspace-tabs-state";

export const WORKSPACE_TAB_LABELS: Readonly<Record<NavigationTab, string>> = {
  ...NAVIGATION_TAB_LABELS,
};

export const NAVIGATION_TAB_ICONS = {
  bots: "bubble.left.and.bubble.right",
  threads: "text.alignleft",
  inbox: "tray",
  library: "square.grid.2x2",
} as const satisfies Readonly<Record<NavigationTab, AppSymbolName>>;

export function useNavigationTabOrder() {
  const preferences = useAtomValue(mobilePreferencesAtom);
  const saved = AsyncResult.isSuccess(preferences)
    ? preferences.value.navigationTabOrder
    : undefined;
  return useMemo(() => resolveWorkspaceTabOrder(saved), [saved]);
}

export function useHiddenNavigationTabs() {
  const preferences = useAtomValue(mobilePreferencesAtom);
  const saved = AsyncResult.isSuccess(preferences)
    ? preferences.value.hiddenNavigationTabs
    : undefined;
  return useMemo(
    () => (navigationCustomizationAvailable() ? resolveHiddenNavigationTabs(saved) : []),
    [saved],
  );
}

export function useEnabledNavigationTabs() {
  const order = useNavigationTabOrder();
  const hidden = useHiddenNavigationTabs();
  return useMemo(() => enabledNavigationTabs(order, hidden), [order, hidden]);
}
