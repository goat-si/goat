import { ComposerContextId, OrchestrationMessageContext } from "@goat2/contracts";
import { Schema } from "effect";
import { describe, expect, it } from "vite-plus/test";
import { contextChipPresentation } from "../../lib/composerChipPresentation";
import { serializeComposerMessageForServer } from "../../lib/composerContext";
import {
  formatScreenCellInlineRow,
  parseScreenCellEntry,
  screenCellSurfaceKind,
} from "./screenCellPresentation";

describe("Mobile ScreenCell 3-Use single-line rows & @Phone capability", () => {
  it("parses GOAT 2 output.screenRun phone target into single-line row with bespoke phone icon mapping", () => {
    const model = parseScreenCellEntry({
      type: "dynamic_tool",
      id: "item-phone-1",
      toolName: "goat_screen_run",
      status: "inProgress",
      input: { code: "await screen.phone().tap()" },
      output: {
        screenRun: {
          title: "Open Settings on iPhone",
          status: "running",
          durationMs: 2100,
          actionCount: 2,
          targets: [
            {
              kind: "phone",
              label: "GOAT Dev iPhone · Settings",
              bundleId: "com.apple.Preferences",
            },
          ],
          steps: ["phoneBind", "phoneObserve", "phoneTap"],
        },
      },
    } as unknown as Parameters<typeof parseScreenCellEntry>[0]);

    expect(model).not.toBeNull();
    if (!model) throw new Error("Expected phone model");
    expect(model.targetKind).toBe("phone");
    expect(model.targetLabel).toBe("GOAT Dev iPhone · Settings");
    expect(model.status).toBe("running");
    expect(model.activityLabel).toBe("Tapping");
    expect(model.actionCount).toBe(2);
    expect(screenCellSurfaceKind(model)).toBe("phone");
    expect(formatScreenCellInlineRow(model)).toEqual({
      primary: "GOAT Dev iPhone · Settings · Tapping",
      meta: "2 actions · 2.1s",
    });
  });

  it("maps browser site and computer app rows to single-line labels, validated iconHash, and bespoke icons without duplication", () => {
    const validSiteHash = "a".repeat(64);
    const browserModel = parseScreenCellEntry({
      type: "dynamic_tool",
      id: "item-browser-1",
      toolName: "goat_screen_run",
      status: "completed",
      input: { code: "await screen.tab().navigate('https://github.com')" },
      output: {
        screenRun: {
          status: "completed",
          durationMs: 1240,
          actionCount: 2,
          targets: [{ kind: "tab", label: "github.com", tabId: "tab-1", iconHash: validSiteHash }],
          calls: [{ method: "navigate_tab", verb: "open", outcome: "confirmed", durationMs: 250 }],
        },
      },
    } as unknown as Parameters<typeof parseScreenCellEntry>[0]);
    if (!browserModel) throw new Error("Expected browser model");
    expect(browserModel.targetKind).toBe("site");
    expect(browserModel.targetLabel).toBe("github.com");
    expect(browserModel.iconHash).toBe(validSiteHash);
    expect(browserModel.activityLabel).toBe("Navigated");
    expect(screenCellSurfaceKind(browserModel)).toBe("browser");
    expect(formatScreenCellInlineRow(browserModel)).toEqual({
      primary: "github.com · Navigated",
      meta: "2 actions · 1.2s",
    });

    const appModel = parseScreenCellEntry({
      type: "dynamic_tool",
      id: "item-app-1",
      toolName: "goat_screen_run",
      status: "completed",
      input: { code: "await screen.app().click()" },
      output: {
        screenRun: {
          status: "completed",
          durationMs: 650,
          actionCount: 3,
          targets: [{ kind: "app", label: "Notes", bundleId: "com.apple.Notes", iconHash: "../invalid-hash" }],
          calls: [{ method: "click", verb: "click", outcome: "confirmed", durationMs: 80 }],
        },
      },
    } as unknown as Parameters<typeof parseScreenCellEntry>[0]);
    if (!appModel) throw new Error("Expected app model");
    expect(appModel.targetKind).toBe("app");
    expect(appModel.targetLabel).toBe("Notes");
    expect(appModel.iconHash).toBeNull();
    expect(appModel.activityLabel).toBe("Clicked");
    expect(screenCellSurfaceKind(appModel)).toBe("computer");
    expect(formatScreenCellInlineRow(appModel)).toEqual({
      primary: "Notes · Clicked",
      meta: "3 actions · 650ms",
    });
  });

  it("maps phone-capability to smartphone chip icon and serializes cleanly for server", () => {
    const pres = contextChipPresentation("phone-capability");
    expect(pres.icon).toBe("smartphone");

    const record = {
      version: 1 as const,
      kind: "phone-capability",
      contextId: ComposerContextId.make("capability_phone"),
      label: "Phone",
      payload: { capability: "phone" },
    };
    const context = { version: 1 as const, records: [record] };
    expect(Schema.is(OrchestrationMessageContext)(context)).toBe(true);

    const legacy = serializeComposerMessageForServer(
      "Check [Phone](goat-context://v1/phone-capability/capability_phone)",
      context,
      false,
    );
    expect(legacy.text).toContain("[@Phone](capability:phone)");
  });
});
