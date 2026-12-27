import { describe, expect, it, vi } from "vitest";
import {
  HumanYieldManager,
  OVERLAY_HOST_ID,
  buildAgentInputWindowScript,
  buildOverlayInstallScript,
  buildOverlayRemoveScript,
  buildOverlayVisibilityScript,
  buildTrustedInputWatcherScript,
} from "../humanYield.ts";
import type { HumanResumeFrame, HumanYieldFrame } from "../protocol.ts";
import { FakeClock } from "./testHelpers.ts";

describe("humanYield: user_in_control refusal, Hand back mustLookAgain, and CSP/Trusted-Types safe overlay", () => {
  it("blocks commands with user_in_control after yield, then blocks mutations with stale_generation after Hand back until observe()", async () => {
    const clock = new FakeClock();
    const yields: HumanYieldFrame[] = [];
    const resumes: HumanResumeFrame[] = [];
    const detachSpy = vi.fn(async (_tabId: number) => {});

    const mgr = new HumanYieldManager(
      {
        emitYield: (f) => yields.push(f),
        emitResume: (f) => resumes.push(f),
        detachTabOnYield: detachSpy,
      },
      clock,
    );

    // Initially allowed
    expect(() => mgr.assertCommandAllowed(10, "Input.dispatchMouseEvent")).not.toThrow();

    // User clicks Take over -> detaches debugger, emits human.yield, blocks everything with user_in_control
    await mgr.triggerYield(10, "take_over_button");
    expect(detachSpy).toHaveBeenCalledWith(10);
    expect(yields).toHaveLength(1);
    expect(yields[0]?.reason).toBe("take_over_button");
    expect(mgr.isPaused(10)).toBe(true);

    expect(() => mgr.assertCommandAllowed(10, "Input.dispatchMouseEvent")).toThrow(
      expect.objectContaining({ code: "user_in_control", nothingSent: true }),
    );
    expect(() => mgr.assertCommandAllowed(10, "Accessibility.getFullAXTree")).toThrow(
      expect.objectContaining({ code: "user_in_control", nothingSent: true }),
    );

    // User clicks Hand back -> emits human.resume, arms mustLookAgain = true
    mgr.handBack(10);
    expect(resumes).toEqual([{ v: 1, t: "human.resume", tabId: 10 }]);
    expect(mgr.isPaused(10)).toBe(false);
    expect(mgr.isMustLookAgain(10)).toBe(true);

    // Mutations blocked with stale_generation until observe() / screenshot() completes
    expect(() => mgr.assertCommandAllowed(10, "Input.dispatchMouseEvent")).toThrow(
      expect.objectContaining({ code: "stale_generation", nothingSent: true }),
    );
    expect(() => mgr.assertCommandAllowed(10, "DOM.focus")).toThrow(
      expect.objectContaining({ code: "stale_generation", nothingSent: true }),
    );

    // Observation commands ARE permitted
    expect(() => mgr.assertCommandAllowed(10, "Accessibility.getFullAXTree")).not.toThrow();
    expect(() => mgr.assertCommandAllowed(10, "Page.captureScreenshot")).not.toThrow();

    // Completing observe() clears mustLookAgain and re-enables mutations
    mgr.recordObservationCompleted(10, "Accessibility.getFullAXTree");
    expect(mgr.isMustLookAgain(10)).toBe(false);
    expect(() => mgr.assertCommandAllowed(10, "Input.dispatchMouseEvent")).not.toThrow();
  });

  it("builds CSP & Trusted Types safe <html> Shadow DOM CSSOM + WAAPI overlay scripts with zero innerHTML", () => {
    const installScript = buildOverlayInstallScript(120_000);
    const hideScript = buildOverlayVisibilityScript(true);
    const showScript = buildOverlayVisibilityScript(false);
    const removeScript = buildOverlayRemoveScript();
    const watcherScript = buildTrustedInputWatcherScript();

    // Mounts on document.documentElement (<html>), NEVER document.body
    expect(installScript).toContain("document.documentElement");
    expect(installScript).not.toContain("document.body");
    expect(installScript).toContain(OVERLAY_HOST_ID);
    expect(installScript).toContain("attachShadow");
    expect(installScript).toContain("CSSStyleSheet");
    expect(installScript).toContain(".animate(");

    // Zero innerHTML / outerHTML / insertAdjacentHTML across all scripts
    for (const s of [installScript, hideScript, showScript, removeScript, watcherScript]) {
      expect(s).not.toMatch(/innerHTML|outerHTML|insertAdjacentHTML/u);
    }

    // Screenshot visibility toggle hides/shows host element
    expect(hideScript).toContain('"none"');
    expect(showScript).toContain('"block"');

    // Trusted input watcher checks event.isTrusted === true and agent input window
    expect(watcherScript).toContain("event.isTrusted !== true");
    expect(watcherScript).toContain("__goat2AgentInputActive");
    expect(watcherScript).toContain("pointerdown");
    expect(watcherScript).toContain("keydown");
    expect(watcherScript).not.toContain("wheel");

    // P1-5: Recreates existing closed shadow host cleanly so Take over rebinds in fresh isolated worlds
    expect(installScript).toContain("existingHost.remove()");

    // P1-4: Ref-counted agent input window prevents nested input clobbering
    expect(buildAgentInputWindowScript(true)).toContain("__goat2AgentInputCount");
    expect(buildAgentInputWindowScript(false)).toContain("Math.max(0, cur - 1)");
  });

  it("P1-7: rehydrates mustLookAgainTabs across SW restarts", () => {
    const mgr = new HumanYieldManager({
      emitYield: () => {},
      emitResume: () => {},
      detachTabOnYield: async () => {},
    });
    mgr.rehydrateMustLookAgainTabs([42]);
    expect(mgr.getMustLookAgainTabIds()).toEqual([42]);
    expect(() => mgr.assertCommandAllowed(42, "Input.dispatchMouseEvent")).toThrow(
      expect.objectContaining({ code: "stale_generation", nothingSent: true }),
    );
  });
});
