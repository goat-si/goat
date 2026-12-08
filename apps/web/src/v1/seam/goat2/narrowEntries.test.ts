// PART_HOT W4 §6 W1: the narrow @v1/* entries resolve through vite-plugin-v1.ts to the lifted modules themselves, so a
// GOAT 2 call site that switches from a src/v1 path import to the entry gets the same function and icon objects.
import path from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import * as RailEntry from "@v1/rail-prefs";
import * as SolarEntry from "@v1/solar";
import * as UiHelpersEntry from "@v1/ui-helpers";
import * as Solar from "../../components/solar/index.tsx";
import * as PreviewActionBus from "../../components/preview/previewActionBus.ts";
import * as ObserveResize from "../../lib/observeResize.ts";
import * as PreviewFocus from "../../lib/previewFocus.ts";
import * as VisibleAnimation from "../../lib/visibleAnimation.ts";
import * as RailPrefs from "./sidebar/railPrefs.ts";
import { v1Aliases } from "../../../../vite-plugin-v1.ts";

describe("narrow @v1 entries", () => {
  it("vite resolves each entry for a GOAT 2 importer outside src/v1", async () => {
    // This file sits under src/v1, where the npm-alias map also answers these names; a GOAT 2 call site needs the
    // plugin's own narrow entry table, so resolve as one would.
    const webRoot = fileURLToPath(new URL("../../../../", import.meta.url));
    const resolveId = v1Aliases(webRoot).resolveId as (source: string, importer: string, options: object) => Promise<unknown>;
    const importer = path.join(webRoot, "src", "app", "Workspace.tsx");
    const entries = { "@v1/hint-tooltip": "HintTooltip.tsx", "@v1/solar": "solarEntry.ts", "@v1/rail-prefs": "railPrefsEntry.ts", "@v1/ui-helpers": "uiHelpersEntry.ts" };
    for (const [source, file] of Object.entries(entries)) {
      expect(await resolveId.call({}, source, importer, {})).toBe(path.join(webRoot, "src", "v1", "seam", "goat2", file));
    }
  });

  it("@v1/solar re-exports the lifted icons", () => {
    expect(Object.keys(SolarEntry).sort()).toEqual(["CheckIcon", "ChevronDownIcon", "CircleAlertIcon", "CopyIcon", "ExternalLinkIcon", "LaptopIcon", "LockIcon", "MessageSquareIcon", "RefreshCwIcon", "SendIcon", "ServerIcon", "ShieldCheckIcon", "SmartphoneIcon", "TriangleAlertIcon", "UserRoundIcon", "XIcon"]);
    for (const [name, icon] of Object.entries(SolarEntry)) expect(icon).toBe(Solar[name as keyof typeof Solar]);
  });

  it("@v1/rail-prefs re-exports the seam rail preferences", () => {
    expect(RailEntry.GOAT2_RAIL_DESTINATIONS).toBe(RailPrefs.GOAT2_RAIL_DESTINATIONS);
    expect(RailEntry.setGoat2RailDestinationShown).toBe(RailPrefs.setGoat2RailDestinationShown);
    expect(RailEntry.moveGoat2RailDestination).toBe(RailPrefs.moveGoat2RailDestination);
    expect(RailEntry.resetGoat2RailPrefs).toBe(RailPrefs.resetGoat2RailPrefs);
    expect(Object.keys(RailEntry).sort()).toEqual(["GOAT2_RAIL_DESTINATIONS", "moveGoat2RailDestination", "resetGoat2RailPrefs", "setGoat2RailDestinationShown"]);
  });

  it("@v1/ui-helpers re-exports the lifted DOM helpers", () => {
    expect(UiHelpersEntry.observeResize).toBe(ObserveResize.observeResize);
    expect(UiHelpersEntry.observeVisibleAnimation).toBe(VisibleAnimation.observeVisibleAnimation);
    expect(UiHelpersEntry.dispatchPreviewAction).toBe(PreviewActionBus.dispatchPreviewAction);
    expect(UiHelpersEntry.isBrowserSurfaceFocused).toBe(PreviewFocus.isBrowserSurfaceFocused);
    expect(Object.keys(UiHelpersEntry).sort()).toEqual(["dispatchPreviewAction", "isBrowserSurfaceFocused", "observeResize", "observeVisibleAnimation"]);
  });
});
