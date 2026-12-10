import { describe, expect, it, vi } from "vitest";
import type { DesktopPermissionGuideTarget } from "../env.d.ts";
import { allowComputerUsePane, promptGuideTarget } from "./computerUsePermissionRequest.ts";

const HELPER = "/Applications/GOAT 2 (Nightly).app/Contents/Helpers/GOAT 2 Computer Use (Nightly).app";
const requested = (accessibility: boolean, screenRecording: boolean) => ({
  outcome: "requested",
  bundleId: "si.goat.desktop.nightly.computer-use",
  helperPath: HELPER,
  accessibility,
  screenRecording,
  otherCopies: [],
});

describe("allowComputerUsePane", () => {
  it("asks the helper first, then opens the pane pointed at the helper (never the main app)", async () => {
    const calls: string[] = [];
    const desktop = {
      requestComputerUsePermission: vi.fn(async () => {
        calls.push("prompt");
        return requested(false, true);
      }),
      openSystemSettings: vi.fn(async (pane: string, target?: DesktopPermissionGuideTarget) => {
        calls.push(`open:${pane}:${target?.bundlePath ?? "none"}`);
        return true;
      }),
      openPermissionGuide: vi.fn(async () => true),
    };
    const result = await allowComputerUsePane("accessibility", desktop, { via: "settings" });
    expect(calls).toEqual(["prompt", `open:accessibility:${HELPER}`]);
    expect(result.opened).toBe(true);
    expect(result.outcome?.outcome).toBe("requested");
  });

  it("opens nothing when the helper's prompt shows the pane is already allowed", async () => {
    const openSystemSettings = vi.fn(async () => true);
    const result = await allowComputerUsePane(
      "screen-recording",
      { requestComputerUsePermission: async () => requested(false, true), openSystemSettings },
      { via: "settings" },
    );
    expect(openSystemSettings).not.toHaveBeenCalled();
    expect(result.opened).toBe(false);
  });

  it("dock guide: uses the helper target from the prompt, and falls back to the guide alone on an older desktop", async () => {
    const openPermissionGuide = vi.fn(async (_pane: string, _target?: DesktopPermissionGuideTarget) => true);
    await allowComputerUsePane("screen-recording", { requestComputerUsePermission: async () => requested(true, false), openPermissionGuide }, { via: "guide" });
    expect(openPermissionGuide).toHaveBeenLastCalledWith("screen-recording", { bundlePath: HELPER });
    const result = await allowComputerUsePane("accessibility", { openPermissionGuide }, { via: "guide" });
    expect(result.outcome).toBeNull();
    expect(openPermissionGuide).toHaveBeenLastCalledWith("accessibility");
  });

  it("a standalone host with somewhere better to go opens nothing", async () => {
    const openSystemSettings = vi.fn(async () => true);
    const result = await allowComputerUsePane(
      "accessibility",
      { requestComputerUsePermission: async () => ({ outcome: "no_helper", standaloneHost: true }), openSystemSettings },
      { via: "settings", openWithoutHelper: false },
    );
    expect(result).toEqual({ outcome: { outcome: "no_helper", standaloneHost: true }, opened: false });
    expect(openSystemSettings).not.toHaveBeenCalled();
  });

  it("keeps the helper's display name from the fallback target", () => {
    expect(promptGuideTarget(requested(false, false) as never, { bundlePath: "/x.app", name: "GOAT 2 Computer Use" })).toEqual({
      bundlePath: HELPER,
      name: "GOAT 2 Computer Use",
    });
  });
});

