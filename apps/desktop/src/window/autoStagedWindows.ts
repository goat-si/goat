import type { DesktopWindowBounds } from "../settings/DesktopAppSettings.ts";

/** GOAT windows standing beside an agent's app right now, with the bounds they had before (cua/autoStageCoordinator.ts).
 *  Those bounds are the person's own: they are the ones to save and to come back to. */
export const autoStagedWindows = new WeakMap<object, DesktopWindowBounds>();
