// The typed boundary of @v1/rail-prefs, the left-rail destination preferences GOAT 2's ui-state keeps (PART_HOT W4 §6 W1).
// ui-state/uiState.ts cannot import @v1/surfaces: 52 seam files import uiState, so the barrel would close a cycle. GOAT 2's
// tsconfig resolves @v1/rail-prefs here, vite and tsconfig.v1.paths.json to railPrefsEntry.ts, which implements these
// declarations from sidebar/railPrefs.ts. Declarations only, valid under both compiler setups.

/** GOAT 2's rail destinations in their default order. */
export declare const GOAT2_RAIL_DESTINATIONS: readonly ["activity", "decisions", "usage", "pullRequests", "memory", "scheduled", "fleet", "artifacts"];

export type Goat2RailDestinationId = (typeof GOAT2_RAIL_DESTINATIONS)[number];

export interface Goat2RailPrefs {
  readonly order: string[];
  readonly shown: string[];
  readonly hidden: string[];
}

/** Shows or hides one destination. */
export declare function setGoat2RailDestinationShown(prefs: Goat2RailPrefs | undefined, id: Goat2RailDestinationId, shown: boolean): Goat2RailPrefs;
/** Moves a destination one step up (-1) or down (+1), keeping foreign and v1-only ids. */
export declare function moveGoat2RailDestination(prefs: Goat2RailPrefs | undefined, id: Goat2RailDestinationId, delta: -1 | 1): Goat2RailPrefs;
/** The default rail preferences. */
export declare function resetGoat2RailPrefs(): Goat2RailPrefs;
