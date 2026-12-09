import { ComposerContextId, OrchestrationMessageContext } from "@goat/contracts";
import { Schema } from "effect";
import { describe, expect, it } from "vite-plus/test";
import { contextChipPresentation } from "../../lib/composerChipPresentation";
import { serializeComposerMessageForServer } from "../../lib/composerContext";
import { parseScreenCellEntry } from "./screenCellPresentation";

describe("Mobile ScreenCell 3-Use activity & @Phone capability", () => {
  it("parses GOAT 2 output.screenRun phone target and live tapping verb", () => {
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
          durationMs: 1200,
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
    expect(model?.targetKind).toBe("phone");
    expect(model?.targetLabel).toBe("GOAT Dev iPhone · Settings");
    expect(model?.status).toBe("running");
    expect(model?.activityLabel).toBe("Tapping");
  });

  it("parses GOAT 2 output.screenRun browser site and computer app targets", () => {
    const browserModel = parseScreenCellEntry({
      type: "dynamic_tool",
      id: "item-browser-1",
      toolName: "goat_screen_run",
      status: "completed",
      input: { code: "await screen.tab().navigate('https://github.com')" },
      output: {
        screenRun: {
          status: "completed",
          durationMs: 900,
          targets: [{ kind: "tab", label: "github.com", tabId: "tab-1" }],
          calls: [{ method: "navigate_tab", verb: "open", outcome: "confirmed", durationMs: 250 }],
        },
      },
    } as unknown as Parameters<typeof parseScreenCellEntry>[0]);
    expect(browserModel?.targetKind).toBe("site");
    expect(browserModel?.targetLabel).toBe("github.com");
    expect(browserModel?.activityLabel).toBe("Navigated");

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
          targets: [{ kind: "app", label: "Notes", bundleId: "com.apple.Notes" }],
          calls: [{ method: "click", verb: "click", outcome: "confirmed", durationMs: 80 }],
        },
      },
    } as unknown as Parameters<typeof parseScreenCellEntry>[0]);
    expect(appModel?.targetKind).toBe("app");
    expect(appModel?.targetLabel).toBe("Notes");
    expect(appModel?.activityLabel).toBe("Clicked");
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
