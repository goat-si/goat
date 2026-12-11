// railPrefsEntry.ts: the rail preferences GOAT 2's ui-state may import (railPrefsEntry.types.ts), from sidebar/railPrefs.ts.
// The destination tuple is typed exactly, so the typecheck fails when the seam adds or drops a destination the
// declarations do not list.
import * as Rail from "./sidebar/railPrefs.ts";
import type * as Api from "./railPrefsEntry.types.ts";
export type { Goat2RailDestinationId, Goat2RailPrefs } from "./railPrefsEntry.types.ts";

export const GOAT2_RAIL_DESTINATIONS: typeof Api.GOAT2_RAIL_DESTINATIONS = Rail.GOAT2_RAIL_DESTINATIONS;
export const setGoat2RailDestinationShown: typeof Api.setGoat2RailDestinationShown = Rail.setGoat2RailDestinationShown;
export const moveGoat2RailDestination: typeof Api.moveGoat2RailDestination = Rail.moveGoat2RailDestination;
export const resetGoat2RailPrefs: typeof Api.resetGoat2RailPrefs = Rail.resetGoat2RailPrefs;
