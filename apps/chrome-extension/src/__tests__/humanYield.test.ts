import * as vm from "node:vm";
import { describe, expect, it, vi } from "vitest";
import { buildOverlayInstallScript, buildOverlayRemoveScript, buildOverlayVisibilityScript } from "../controlBar.ts";
import { HumanYieldManager } from "../humanYield.ts";
import { buildAgentInputWindowScript, buildTrustedInputWatcherScript } from "../takeoverGuards.ts";
import type { HumanResumeFrame, HumanYieldFrame } from "../protocol.ts";
import { FakeClock, makeDebuggerHarness } from "./testHelpers.ts";

describe("humanYield: user_in_control refusal, Hand back mustLookAgain, and CSP/Trusted-Types safe overlay", () => {
  it("blocks commands with user_in_control after yield, then blocks mutations with stale_generation after Hand back until observe()", async () => {
    const yields: HumanYieldFrame[] = [];
    const resumes: HumanResumeFrame[] = [];
    const detachSpy = vi.fn(async (_tabId: number) => {});

    const mgr = new HumanYieldManager({ emitYield: (f) => yields.push(f), emitResume: (f) => resumes.push(f), detachTabOnYield: detachSpy }, new FakeClock());

    const refuses = (method: string, code: string) => expect(() => mgr.assertCommandAllowed(10, method)).toThrow(expect.objectContaining({ code, nothingSent: true }));

    // Initially allowed
    expect(() => mgr.assertCommandAllowed(10, "Input.dispatchMouseEvent")).not.toThrow();

    // User clicks Take over -> detaches debugger, emits human.yield, blocks everything with user_in_control
    await mgr.triggerYield(10, "take_over_button");
    expect(detachSpy).toHaveBeenCalledWith(10);
    expect(yields).toHaveLength(1);
    expect(yields[0]?.reason).toBe("take_over_button");
    expect(mgr.isPaused(10)).toBe(true);

    refuses("Input.dispatchMouseEvent", "user_in_control");
    refuses("Accessibility.getFullAXTree", "user_in_control");

    // User clicks Hand back -> emits human.resume, arms mustLookAgain = true
    mgr.handBack(10);
    expect(resumes).toEqual([{ v: 1, t: "human.resume", tabId: 10 }]);
    expect(mgr.isPaused(10)).toBe(false);
    expect(mgr.isMustLookAgain(10)).toBe(true);

    // Mutations blocked with stale_generation until observe() / screenshot() completes
    refuses("Input.dispatchMouseEvent", "stale_generation");
    refuses("DOM.focus", "stale_generation");

    // Observation commands ARE permitted
    expect(() => mgr.assertCommandAllowed(10, "Accessibility.getFullAXTree")).not.toThrow();
    expect(() => mgr.assertCommandAllowed(10, "Page.captureScreenshot")).not.toThrow();

    expect(() => mgr.assertCommandAllowed(10, "Runtime.callFunctionOn", {}, "read")).not.toThrow();
    expect(() => mgr.assertCommandAllowed(10, "Page.navigateToHistoryEntry")).toThrow(expect.objectContaining({ code: "stale_generation" }));

    // Only the agent's own look clears mustLookAgain: no read, and no snapshot the host takes to resolve a selector
    mgr.recordObservationCompleted(10, "Runtime.callFunctionOn", "read");
    mgr.recordObservationCompleted(10, "DOMSnapshot.captureSnapshot");
    expect(mgr.isMustLookAgain(10)).toBe(true);
    mgr.recordObservationCompleted(10, "Runtime.callFunctionOn", "observe");
    expect(mgr.isMustLookAgain(10)).toBe(false);
    expect(() => mgr.assertCommandAllowed(10, "Input.dispatchMouseEvent")).not.toThrow();
  });

  it("lets go of what the agent still holds in the page before the debugger leaves, and waits 500 ms for it at most", async () => {
    const [key, press, answer] = [{ key: "w", code: "KeyW", windowsVirtualKeyCode: 87 }, { x: 20, y: 30, button: "left", clickCount: 1, modifiers: 2 }, { frameTree: { frame: { id: "main" } }, executionContextId: 1, result: { value: { pageKind: null, targetKind: null, hasSecretInputs: false } } }];
    const [drag, keyUp] = [{ x: 1, y: 1, data: { items: [], dragOperationsMask: 1 } }, { ...key, type: "keyUp" }];
    const released = [{ ...press, buttons: 0, type: "mouseReleased" }, keyUp];
    for (const [ending, expected] of [["stuck", released], ["none", released], ["dragEnter", [{ ...drag, type: "dragCancel" }, keyUp]], ["drop", [keyUp]], ["page", []], ["lost", []]] as const) {
      const h = makeDebuggerHarness({ sendCommandImpl: (_target, _method, params) => (ending === "stuck" && params?.["type"] === "keyUp" ? new Promise(() => {}) : Promise.resolve(answer)) });
      const send = (method: string, params: Record<string, unknown>) => h.dbg.sendCommand(10, method, params);
      for (const type of ["mousePressed", "mouseReleased"]) await send("Input.dispatchMouseEvent", { ...press, button: "right", type });
      await send("Input.dispatchKeyEvent", { ...key, type: "rawKeyDown" });
      await send("Input.dispatchMouseEvent", { ...press, type: "mousePressed" });
      for (const type of ["dragEnter", "dragOver", "drop"].slice(0, ending === "drop" ? 3 : ending === "dragEnter" ? 2 : 0)) await send("Input.dispatchDragEvent", { ...drag, type });
      if (ending === "page") h.humanYield.resetOverlayForNavigation(10);
      if (ending === "lost") {
        const back = h.dbg.handleDebuggerDetach({ tabId: 10 }, "target_closed");
        await h.clock.advanceAsync(500);
        await back;
      }
      h.sent.length = 0;
      const taken = h.humanYield.triggerYield(10, "take_over_button");
      await vi.waitFor(() => expect(h.sent.map((call) => call.params)).toEqual(expected));
      if (ending === "stuck") {
        await h.clock.advanceAsync(499);
        expect(h.detachSpy).toHaveBeenCalledTimes(0);
        h.clock.advance(1);
      }
      await taken;
      expect(h.detachSpy).toHaveBeenCalledTimes(1);
      expect(h.sent).toHaveLength(expected.length);
    }
  });

  it("counts a page as unused only when nobody used it, it has no frames and it has been watched since", async () => {
    const cases: [boolean, { active?: unknown; frameless?: unknown; restored?: boolean; after?: (mgr: HumanYieldManager) => unknown }][] = [
      [true, {}],
      [false, { active: true }],
      [false, { active: undefined }],
      [false, { frameless: false }],
      [false, { frameless: undefined }],
      [false, { restored: true }],
      [false, { after: (mgr) => mgr.triggerYield(10, "trusted_click") }],
      [false, { after: (mgr) => mgr.resetOverlayForNavigation(10) }],
      [false, { after: (mgr) => mgr.removeOverlay(10) }],
    ];
    for (const [unused, page] of cases) {
      const { active = "active" in page ? undefined : false, frameless = "frameless" in page ? undefined : true, restored, after } = page;
      const sendIsolatedEval = (_tabId: number, script: string, waits: boolean): Promise<unknown> =>
        waits ? new Promise(() => {}) : Promise.resolve({ result: { value: script.includes("userActivation") ? active : script.includes("window.length") ? frameless : null } });
      const mgr = new HumanYieldManager({ emitYield: () => {}, emitResume: () => {}, detachTabOnYield: async () => {}, sendIsolatedEval }, new FakeClock());
      await mgr.mountOverlayAndWatch(10, restored);
      await after?.(mgr);
      expect(await mgr.isUnusedByPerson(10), JSON.stringify(page)).toBe(unused);
    }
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
    // Nothing on the element tells a page whose it is.
    expect(installScript).not.toMatch(/host\.(?:id|className|setAttribute)|getElementById/u);
    expect(installScript).toContain("attachShadow");
    expect(installScript).toContain("CSSStyleSheet");
    expect(installScript).toContain(".animate(");

    expect(buildAgentInputWindowScript(false)).toContain("Math.max(0, cur - 1)");
    // Zero innerHTML / outerHTML / insertAdjacentHTML across all scripts
    for (const s of [installScript, hideScript, showScript, removeScript, watcherScript]) {
      expect(s).not.toMatch(/innerHTML|outerHTML|insertAdjacentHTML/u);
    }
  });

  it("leaves one bar, whichever world put up the one before, and touches no element of the page", () => {
    const children: object[] = [];
    const element = (localName: string) => {
      const style: object = Object.defineProperty({}, "cssText", { get(this: object) { return JSON.stringify(this); } });
      return { localName, style, setAttribute: () => {}, addEventListener: () => {}, appendChild: () => {}, attachShadow: () => element("shadow"), remove() { children.splice(children.indexOf(this), 1); } };
    };
    const document = { createElement: element, documentElement: { children, appendChild: (child: object) => children.push(child) } };
    const world = () => vm.createContext({ document, CSSStyleSheet: class { replaceSync(): void {} }, setTimeout: () => 1, clearTimeout: () => {} });
    const [first, second] = [world(), world()];
    const page = [element("body"), element("div"), { localName: "div" }];
    children.push(...page);
    for (const each of [first, first, second]) vm.runInContext(buildOverlayInstallScript(), each);
    expect(children).toHaveLength(4);
    vm.runInContext(buildOverlayRemoveScript(), second);
    expect(children).toEqual(page);
  });

  it("P1-7: rehydrates mustLookAgainTabs across SW restarts", () => {
    const mgr = makeDebuggerHarness().humanYield;
    mgr.rehydrateMustLookAgainTabs([42]);
    expect(mgr.getMustLookAgainTabIds()).toEqual([42]);
    expect(() => mgr.assertCommandAllowed(42, "Input.dispatchMouseEvent")).toThrow(expect.objectContaining({ code: "stale_generation", nothingSent: true }));
  });
});
