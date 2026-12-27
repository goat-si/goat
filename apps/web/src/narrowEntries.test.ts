// PART_HOT W4 §6 W1: the narrow entries (railPrefsEntry.ts, solarEntry.ts, uiHelpersEntry.ts) re-export the lifted
// modules themselves, so a GOAT 2 call site that imports an entry gets the same function and icon objects.
import { describe, expect, it } from "vitest";
import * as RailEntry from "~/railPrefsEntry.ts";
import * as SolarEntry from "~/solarEntry.ts";
import * as UiHelpersEntry from "~/uiHelpersEntry.ts";
import * as Solar from "./components/solar/index.tsx";
import * as PreviewActionBus from "./components/preview/previewActionBus.ts";
import * as ObserveResize from "./lib/observeResize.ts";
import * as PreviewFocus from "./lib/previewFocus.ts";
import * as VisibleAnimation from "./lib/visibleAnimation.ts";
import * as RailPrefs from "./sidebar/railPrefs.ts";

describe("narrow entries", () => {
  it("solarEntry re-exports the lifted icons", () => {
    expect(Object.keys(SolarEntry).sort()).toEqual(["CheckIcon", "ChevronDownIcon", "CircleAlertIcon", "CopyIcon", "ExternalLinkIcon", "LaptopIcon", "LockIcon", "MessageSquareIcon", "RefreshCwIcon", "SendIcon", "ServerIcon", "ShieldCheckIcon", "SmartphoneIcon", "TriangleAlertIcon", "UserRoundIcon", "XIcon"]);
    for (const [name, icon] of Object.entries(SolarEntry)) expect(icon).toBe(Solar[name as keyof typeof Solar]);
  });

  it("railPrefsEntry re-exports the seam rail preferences", () => {
    expect(RailEntry.GOAT2_RAIL_DESTINATIONS).toBe(RailPrefs.GOAT2_RAIL_DESTINATIONS);
    expect(RailEntry.setGoat2RailDestinationShown).toBe(RailPrefs.setGoat2RailDestinationShown);
    expect(RailEntry.moveGoat2RailDestination).toBe(RailPrefs.moveGoat2RailDestination);
    expect(RailEntry.resetGoat2RailPrefs).toBe(RailPrefs.resetGoat2RailPrefs);
    expect(Object.keys(RailEntry).sort()).toEqual(["GOAT2_RAIL_DESTINATIONS", "moveGoat2RailDestination", "resetGoat2RailPrefs", "setGoat2RailDestinationShown"]);
  });

  it("uiHelpersEntry re-exports the lifted DOM helpers", () => {
    expect(UiHelpersEntry.observeResize).toBe(ObserveResize.observeResize);
    expect(UiHelpersEntry.observeVisibleAnimation).toBe(VisibleAnimation.observeVisibleAnimation);
    expect(UiHelpersEntry.dispatchPreviewAction).toBe(PreviewActionBus.dispatchPreviewAction);
    expect(UiHelpersEntry.isBrowserSurfaceFocused).toBe(PreviewFocus.isBrowserSurfaceFocused);
    expect(UiHelpersEntry.browserTabOf).toBe(PreviewFocus.browserTabOf);
    expect(Object.keys(UiHelpersEntry).sort()).toEqual(["browserTabOf", "dispatchPreviewAction", "isBrowserSurfaceFocused", "observeResize", "observeVisibleAnimation"]);
  });
});
