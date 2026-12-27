/** Rail items a person can show, hide, and reorder, in their default order. Home and Settings stay pinned. */
export const RAIL_ITEM_IDS = [
  "fleet",
  "bot",
  "decisions",
  "usage",
  "pullRequests",
  "memory",
  "scheduled",
  "hub",
  "notes",
  "addProvider",
] as const;
export type RailItemId = (typeof RAIL_ITEM_IDS)[number];

const RAIL_ITEM_ID_SET: ReadonlySet<string> = new Set(RAIL_ITEM_IDS);
const isRailItemId = (id: string): id is RailItemId => RAIL_ITEM_ID_SET.has(id);

/** Mirrors the `destinationRail` client setting. Ids are plain strings so other app versions' ids survive. */
export interface RailPreferences {
  readonly order: ReadonlyArray<string>;
  readonly shown: ReadonlyArray<string>;
  readonly hidden: ReadonlyArray<string>;
}

export const DEFAULT_RAIL_PREFERENCES: RailPreferences = { order: [], shown: [], hidden: [] };

export interface RailContext {
  readonly pullRequestsSupported: boolean;
  readonly memoryAvailable: boolean;
  readonly hubEnabled: boolean;
  /** A primary environment exists and this session may manage its providers. */
  readonly canAddProvider: boolean;
  /** Whether the primary environment has a ready provider; null until its providers load. */
  readonly primaryProviderReady: boolean | null;
}

export type RailChoice = "default" | "shown" | "hidden";

export interface ResolvedRailItem {
  readonly id: RailItemId;
  readonly shown: boolean;
  readonly available: boolean;
  readonly choice: RailChoice;
  readonly defaultShown: boolean;
}

function isAvailable(id: RailItemId, context: RailContext): boolean {
  switch (id) {
    case "pullRequests":
      return context.pullRequestsSupported;
    case "memory":
      return context.memoryAvailable;
    case "addProvider":
      return context.canAddProvider;
    default:
      return true;
  }
}

/** Context decides only what a person has not chosen; an explicit choice always wins. */
function isShownByDefault(id: RailItemId, context: RailContext): boolean {
  switch (id) {
    case "hub":
      return context.hubEnabled;
    case "addProvider":
      // Unknown readiness stays hidden so the item does not flash in while providers load.
      return context.primaryProviderReady === false;
    default:
      return true;
  }
}

/** Saved order first (unknown and repeated ids dropped), then any remaining items in default order. */
export function orderRailItems(order: ReadonlyArray<string>): RailItemId[] {
  const ordered = new Set<RailItemId>();
  for (const id of order) if (isRailItemId(id)) ordered.add(id);
  for (const id of RAIL_ITEM_IDS) ordered.add(id);
  return [...ordered];
}

function choiceOf(preferences: RailPreferences, id: RailItemId): RailChoice {
  if (preferences.shown.includes(id)) return "shown";
  if (preferences.hidden.includes(id)) return "hidden";
  return "default";
}

export function resolveRailItems(
  preferences: RailPreferences,
  context: RailContext,
): ResolvedRailItem[] {
  return orderRailItems(preferences.order).map((id) => {
    const available = isAvailable(id, context);
    const choice = choiceOf(preferences, id);
    const defaultShown = isShownByDefault(id, context);
    const wanted = choice === "default" ? defaultShown : choice === "shown";
    return { id, available, choice, defaultShown, shown: available && wanted };
  });
}

/**
 * Records an explicit choice even when it matches today's default, so a later change in
 * context (a host disconnecting, a provider becoming ready) never hides what the person
 * turned on.
 */
export function setRailItemShown(
  preferences: RailPreferences,
  id: RailItemId,
  shown: boolean,
): RailPreferences {
  const shownIds = preferences.shown.filter((entry) => entry !== id);
  const hiddenIds = preferences.hidden.filter((entry) => entry !== id);
  return shown
    ? { ...preferences, shown: [...shownIds, id], hidden: hiddenIds }
    : { ...preferences, shown: shownIds, hidden: [...hiddenIds, id] };
}

