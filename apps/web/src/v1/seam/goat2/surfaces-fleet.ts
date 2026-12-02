// @v1/surfaces/fleet: lazy subpath for lifted v1 Fleet screen and sidebar, typed against surfaces-fleet.types.ts.
import type * as Api from "./surfaces-fleet.types.ts";
import { FleetScreen, FleetSidebar } from "./fleet/FleetScreen.tsx";

export const V1FleetScreen: typeof Api.V1FleetScreen = FleetScreen;
export const V1FleetSidebar: typeof Api.V1FleetSidebar = FleetSidebar;
