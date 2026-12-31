// These names cannot collide with a destination id or another bot's/app's id.
import { GOAT2_RAIL_DESTINATIONS } from "../sidebar/railPrefs.ts";
import type { UiState } from "./uiState.ts";

export const RAIL_REORDER_KEYS = "Alt+Shift+ArrowUp Alt+Shift+ArrowDown";
export const ACCOUNT_RAIL_ICON = "rail:account";
// A drop target only. Absence of the account id in saved order means it lives in its original dock.
export const ACCOUNT_RAIL_DOCK = "rail:account-dock";
export const MAIN_RAIL_ICON = "rail:main";
export const THREADS_RAIL_ICON = "rail:threads";
export const MORE_RAIL_ICON = "rail:more";
export const botRailIcon = (id: string) => `rail:bot:${id}`;
export const appRailIcon = (appId: string) => `rail:app:${appId}`;

/** The complete order includes hidden, unavailable, pinned bots, pinned apps and future-version items so drags never erase their positions. */
export function workspaceRailOrder(
  railBots: readonly string[],
  savedOrder: readonly string[] = [],
  railApps: readonly string[] = [],
): string[] {
  const botPins = railBots.map(botRailIcon);
  const appPins = railApps.map(appRailIcon);
  const saved = Array.isArray(savedOrder) ? savedOrder : [];
  if (!saved.includes(THREADS_RAIL_ICON)) {
    // Older clients saved only middle destinations. Restore the original top group and preserve any saved dynamic ids.
    return [
      ...new Set([
        MAIN_RAIL_ICON,
        ...botPins,
        THREADS_RAIL_ICON,
        MORE_RAIL_ICON,
        ...saved,
        ...GOAT2_RAIL_DESTINATIONS,
        ...appPins,
      ]),
    ];
  }
  const order = new Set(saved);
  const threads = saved.indexOf(THREADS_RAIL_ICON);
  return [
    ...new Set([
      ...saved.slice(0, threads),
      ...botPins.filter((id) => !order.has(id)),
      ...saved.slice(threads),
      MAIN_RAIL_ICON,
      MORE_RAIL_ICON,
      ...GOAT2_RAIL_DESTINATIONS,
      ...appPins.filter((id) => !order.has(id)),
    ]),
  ];
}

export function moveWorkspaceRailIcon(s: UiState, from: string, to: string): Partial<UiState> {
  const prefs = s.railPrefs ?? { order: [], shown: [], hidden: [] };
  const order = workspaceRailOrder(s.railBots, prefs.order, s.railApps ?? []);
  if (to === ACCOUNT_RAIL_DOCK) {
    if (from !== ACCOUNT_RAIL_ICON || !order.includes(from)) return {};
    return { railPrefs: { ...prefs, order: order.filter((id) => id !== from) } };
  }
  if (from === ACCOUNT_RAIL_ICON && !order.includes(from)) order.push(from);
  const source = order.indexOf(from);
  // Dropping onto the docked account sends a shortcut to the end of navigation without undocking Account.
  const target = to === ACCOUNT_RAIL_ICON && !order.includes(to) ? order.length : order.indexOf(to);
  if (source === -1 || target === -1 || source === target) return {};
  order.splice(source, 1);
  order.splice(target, 0, from);
  return { railPrefs: { ...prefs, order } };
}
