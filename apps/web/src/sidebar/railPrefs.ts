// GOAT 2 seam (G23 Item D / Issue #5): adapts verbatim-lifted v1 components/sidebar/destinationRail.logic.ts
// to GOAT 2's left-rail middle destinations (Inbox, Usage, Pulls, Memory, Routines, Fleet, Artifacts, Media, Terminals). The bots'
// Activity feed joins this list when Part 10 builds it; a saved order that still names "activity" is ignored.
// Artifacts (GOAT Artifacts P1-D) is GOAT 2's own: v1's lifted logic never knew it, so it is resolved here (shown by
// default while the host has artifacts) and the verbatim v1 file stays as lifted.
// Terminals (lane T2, the dedicated terminal workspace) is GOAT 2's own too: shown by default unless the person hid it,
// and last in the default order so every existing destination keeps its place and its Cmd+Option+N slot.
// Visibility decisions for shared v1 IDs delegate directly to v1's resolveRailItems & setRailItemShown, while
// ordering preserves GOAT 2's 7-destination order plus any foreign/v1-only IDs.
import {
  DEFAULT_RAIL_PREFERENCES,
  orderRailItems,
  resolveRailItems,
  setRailItemShown as v1SetRailItemShown,
  type RailContext,
  type RailItemId,
  type RailPreferences,
} from "../components/sidebar/destinationRail.logic.ts";

export const GOAT2_RAIL_DESTINATIONS = [
  "decisions",
  "usage",
  "pullRequests",
  "memory",
  "scheduled",
  "fleet",
  "artifacts",
  "media",
  "terminals",
] as const;

export type Goat2RailDestinationId = (typeof GOAT2_RAIL_DESTINATIONS)[number];

export interface Goat2RailPrefs {
  readonly order: string[];
  readonly shown: string[];
  readonly hidden: string[];
}

export interface ResolvedGoat2RailDestination {
  readonly id: Goat2RailDestinationId;
  readonly shown: boolean;
}

const GOAT2_ID_SET: ReadonlySet<string> = new Set(GOAT2_RAIL_DESTINATIONS);
const isGoat2RailDestinationId = (id: string): id is Goat2RailDestinationId => GOAT2_ID_SET.has(id);

export interface Goat2RailContextOverrides {
  readonly pullRequestsSupported?: boolean | undefined;
  readonly memoryAvailable?: boolean | undefined;
  /** host_status.artifacts (GOAT Artifacts P1-D); Artifacts is on the rail only while it is true (unless hidden). */
  readonly artifactsAvailable?: boolean | undefined;
}

const GOAT2_RAIL_CONTEXT: RailContext = {
  pullRequestsSupported: false,
  memoryAvailable: true,
  hubEnabled: false,
  canAddProvider: false,
  primaryProviderReady: true,
};

function resolveContext(context?: Goat2RailContextOverrides): RailContext {
  return {
    ...GOAT2_RAIL_CONTEXT,
    ...(context?.pullRequestsSupported !== undefined ? { pullRequestsSupported: context.pullRequestsSupported } : {}),
    ...(context?.memoryAvailable !== undefined ? { memoryAvailable: context.memoryAvailable } : {}),
  };
}

function toV1Prefs(prefs?: Goat2RailPrefs): RailPreferences {
  if (!prefs) return DEFAULT_RAIL_PREFERENCES;
  return {
    order: Array.isArray(prefs.order) ? prefs.order : [],
    shown: Array.isArray(prefs.shown) ? prefs.shown : [],
    hidden: Array.isArray(prefs.hidden) ? prefs.hidden : [],
  };
}

function toMutablePrefs(prefs: RailPreferences): Goat2RailPrefs {
  return {
    order: [...prefs.order],
    shown: [...prefs.shown],
    hidden: [...prefs.hidden],
  };
}

/** Ordered GOAT 2 destination IDs: saved order first (deduped), then remaining defaults. */
export function orderGoat2RailDestinations(order: ReadonlyArray<string>): Goat2RailDestinationId[] {
  const ordered = new Set<Goat2RailDestinationId>();
  for (const id of order) {
    if (isGoat2RailDestinationId(id)) ordered.add(id);
  }
  for (const id of GOAT2_RAIL_DESTINATIONS) ordered.add(id);
  return [...ordered];
}

/** Resolves all 7 GOAT 2 rail destinations (order + visibility), delegating v1 IDs to lifted resolveRailItems. */
export function resolveGoat2RailDestinations(
  prefs?: Goat2RailPrefs,
  context?: Goat2RailContextOverrides,
): ResolvedGoat2RailDestination[] {
  const normalized = toV1Prefs(prefs);
  const v1Resolved = new Map(
    resolveRailItems(normalized, resolveContext(context)).map((item) => [item.id as string, item.shown]),
  );
  return orderGoat2RailDestinations(normalized.order).map((id) => {
    if (id === "scheduled" || id === "fleet") {
      // Routines and Fleet (now inside Settings › Fleet) stay off the default rail unless explicitly shown.
      return { id, shown: normalized.shown.includes(id) };
    }
    if (id === "artifacts") {
      // setRailItemShown keeps an id in only one of shown/hidden: shown unless the person hid it.
      return { id, shown: context?.artifactsAvailable === true && !normalized.hidden.includes(id) };
    }
    if (id === "terminals") return { id, shown: !normalized.hidden.includes(id) };
    const v1Shown = v1Resolved.get(id);
    if (v1Shown !== undefined) {
      return { id, shown: v1Shown };
    }
    const shown = normalized.shown.includes(id) ? true : normalized.hidden.includes(id) ? false : true;
    return { id, shown };
  });
}

/** Toggles a destination's visibility, delegating directly to lifted v1 setRailItemShown. */
export function setGoat2RailDestinationShown(
  prefs: Goat2RailPrefs | undefined,
  id: Goat2RailDestinationId,
  shown: boolean,
): Goat2RailPrefs {
  const next = v1SetRailItemShown(toV1Prefs(prefs), id as RailItemId, shown);
  return toMutablePrefs(next);
}

/** Moves a destination one step up (-1) or down (+1) in GOAT 2's 7-destination order, keeping foreign/v1 IDs intact. */
export function moveGoat2RailDestination(
  prefs: Goat2RailPrefs | undefined,
  id: Goat2RailDestinationId,
  delta: -1 | 1,
): Goat2RailPrefs {
  const current = toV1Prefs(prefs);
  const ordered = orderGoat2RailDestinations(current.order);
  const from = ordered.indexOf(id);
  const to = from + delta;
  if (from < 0 || to < 0 || to >= ordered.length) return toMutablePrefs(current);
  const next = [...ordered];
  const fromItem = next[from];
  const toItem = next[to];
  if (fromItem === undefined || toItem === undefined) return toMutablePrefs(current);
  next[from] = toItem;
  next[to] = fromItem;
  // Preserve foreign / v1-only IDs (including any saved in current.order) in v1's canonical order.
  const foreignFromSaved = current.order.filter(
    (entry): entry is string => typeof entry === "string" && !isGoat2RailDestinationId(entry),
  );
  const foreignFromV1 = orderRailItems(foreignFromSaved).filter((entry) => !isGoat2RailDestinationId(entry));
  const preservedForeign = [
    ...foreignFromSaved,
    ...foreignFromV1.filter((entry) => !foreignFromSaved.includes(entry)),
  ];
  return {
    order: [...next, ...preservedForeign],
    shown: [...current.shown],
    hidden: [...current.hidden],
  };
}

/** True when any destination's visibility or order differs from default. */
export function isGoat2RailCustomized(
  prefs?: Goat2RailPrefs,
  context?: Goat2RailContextOverrides,
): boolean {
  const resolved = resolveGoat2RailDestinations(prefs, context);
  const defaults = resolveGoat2RailDestinations(undefined, context);
  return resolved.some(
    (item, index) => item.id !== defaults[index]?.id || item.shown !== defaults[index]?.shown,
  );
}

/** Resets rail preferences back to lifted DEFAULT_RAIL_PREFERENCES. */
export function resetGoat2RailPrefs(): Goat2RailPrefs {
  return toMutablePrefs(DEFAULT_RAIL_PREFERENCES);
}
