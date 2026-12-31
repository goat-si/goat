// Keep these declarations separate because the surfaces barrel imports UI state transitively.

/** GOAT 2's rail destinations in their default order. */
export declare const GOAT2_RAIL_DESTINATIONS: readonly ["decisions", "usage", "pullRequests", "memory", "scheduled", "fleet", "artifacts", "media", "terminals", "apps"];

export type Goat2RailDestinationId = (typeof GOAT2_RAIL_DESTINATIONS)[number];

export interface Goat2RailPrefs {
  readonly order: string[];
  readonly shown: string[];
  readonly hidden: string[];
}

export declare function setGoat2RailDestinationShown(prefs: Goat2RailPrefs | undefined, id: Goat2RailDestinationId, shown: boolean): Goat2RailPrefs;
/** Moves a destination one step up (-1) or down (+1), keeping foreign and v1-only ids. */
export declare function moveGoat2RailDestination(prefs: Goat2RailPrefs | undefined, id: Goat2RailDestinationId, delta: -1 | 1): Goat2RailPrefs;
export declare function resetGoat2RailPrefs(): Goat2RailPrefs;
