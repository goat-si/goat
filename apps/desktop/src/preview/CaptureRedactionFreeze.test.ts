import assert from "node:assert/strict";
import { describe, it } from "node:test";
import NodeVm from "node:vm";

import { prepareCaptureRedaction } from "./CaptureRedaction.ts";
import { PreviewCaptureRedactionError } from "./ManagerErrors.ts";
import { captureRedactionPage, type CollectedFrame, type FrameVerification } from "./captureRedactionPage.ts";

describe("P1-1: CaptureRedaction geometry freeze across delayed capture", () => {
  it("rejects fail-closed when a password field moves or disappears between pre-capture verify and post-capture verify", () => {
    let pwLeft = 20;
    let pwConnected = true;
    class MockElement {
      tagName = "INPUT";
      type = "password";
      id = "pw";
      value = "super-secret";
      parentNode: unknown = null;
      parentElement: unknown = null;
      get isConnected() {
        return pwConnected;
      }
      getAttribute(k: string) {
        return k === "type" ? "password" : null;
      }
      hasAttribute() {
        return false;
      }
      matches(sel: string) {
        return sel.includes("input");
      }
      getBoundingClientRect() {
        return { left: pwLeft, top: 40, right: pwLeft + 200, bottom: 72 };
      }
    }
    class MockHTMLInputElement extends MockElement {}
    const pw = new MockHTMLInputElement();
    const docEl = { tagName: "HTML", isConnected: true, parentNode: null };
    class MockDocument {
      documentElement = docEl;
      querySelectorAll(sel: string) {
        if (!pwConnected) return [];
        return sel.includes("input") ? [pw] : [];
      }
      createTreeWalker() {
        return { nextNode: () => null };
      }
      addEventListener() {}
      removeEventListener() {}
    }
    let scrollCb: (() => void) | undefined;
    const sandbox: Record<string, unknown> = {
      document: new MockDocument(),
      window: {
        innerWidth: 800,
        innerHeight: 600,
        devicePixelRatio: 2,
        addEventListener(ev: string, cb: () => void) {
          if (ev === "scroll") scrollCb = cb;
        },
        removeEventListener() {},
      },
      Document: MockDocument,
      ShadowRoot: class {},
      DocumentFragment: class {},
      Element: MockElement,
      HTMLElement: MockElement,
      HTMLInputElement: MockHTMLInputElement,
      HTMLTextAreaElement: class {},
      HTMLSelectElement: class {},
      Node: { TEXT_NODE: 3 },
      NodeFilter: { SHOW_TEXT: 4 },
      TextEncoder,
      MutationObserver: class {
        observe() {}
        disconnect() {}
        takeRecords() {
          return [];
        }
      },
      getComputedStyle: () => ({
        display: "block",
        visibility: "visible",
        opacity: "1",
        overflowX: "visible",
        overflowY: "visible",
        overflow: "visible",
      }),
    };
    sandbox["globalThis"] = sandbox;
    const installer = NodeVm.runInNewContext(`(${captureRedactionPage.toString()})`, sandbox) as (
      showAttr: string,
      maskAttr: string,
      key: string,
      live: boolean,
    ) => boolean;
    assert.equal(installer("data-s", "data-m", "freezeKey", false), true);
    const helper = sandbox["freezeKey"] as {
      collect: (budget: number) => CollectedFrame;
      apply: (d: { show: number[]; mask: number[]; maskAllText: boolean }) => boolean;
      verify: () => FrameVerification;
      cleanup: () => boolean;
    };

    helper.collect(64 * 1024);
    helper.apply({ show: [], mask: [], maskAllText: false });
    const pre = helper.verify();
    assert.equal(pre.ok, true);
    assert.equal(pre.rects?.length, 1);

    // 1) Password element moves during capture: post-capture verify MUST fail closed.
    pwLeft = 240;
    const moved = helper.verify();
    assert.equal(moved.ok, false, "moved password field during capture must fail verify");

    // Reset freeze, then verify disappearance fails closed.
    pwLeft = 20;
    helper.apply({ show: [], mask: [], maskAllText: false });
    assert.equal(helper.verify().ok, true);
    pwConnected = false;
    const vanished = helper.verify();
    assert.equal(vanished.ok, false, "disappeared password field during capture must fail verify");

    // Reset freeze, then verify scroll event during capture fails closed.
    pwConnected = true;
    helper.apply({ show: [], mask: [], maskAllText: false });
    assert.equal(helper.verify().ok, true);
    scrollCb?.();
    const scrolled = helper.verify();
    assert.equal(scrolled.ok, false, "scroll shift during capture must fail verify");
    helper.cleanup();
  });

  it("host-side CaptureRedaction.verify refuses when post-capture rects drift from pre-capture rects", async () => {
    let verifyCount = 0;
    const listeners: Array<(_event: unknown, method: string, params: Record<string, unknown>) => void> = [];
    const debuggee = {
      isAttached: () => true,
      on: (_ev: string, fn: (_event: unknown, method: string, params: Record<string, unknown>) => void) => {
        listeners.push(fn);
      },
      off: () => {},
      sendCommand: async (method: string, params?: Record<string, unknown>) => {
        if (method === "Page.getFrameTree") {
          return { frameTree: { frame: { id: "top" }, childFrames: [] } };
        }
        if (method === "Page.createIsolatedWorld") {
          return { executionContextId: 101 };
        }
        if (method === "Runtime.evaluate") {
          const expr = String(params?.["expression"] ?? "");
          if (expr.includes(".collect(")) {
            return {
              result: {
                value: {
                  fields: [{ index: 0, type: "password", autocomplete: null, name: "pw", id: "pw", ariaLabel: null, placeholder: null, title: null, label: null, value: "secret" }],
                  texts: [],
                  used: 16,
                  overflow: false,
                },
              },
            };
          }
          if (expr.includes(".apply(") || expr.includes(".cleanup(")) {
            return { result: { value: true } };
          }
          if (expr.includes(".verify(")) {
            verifyCount += 1;
            const rect = verifyCount <= 2
              ? { x: 10, y: 20, width: 120, height: 32 }
              : { x: 150, y: 20, width: 120, height: 32 };
            return {
              result: {
                value: {
                  ok: true,
                  forced: 0,
                  failures: 0,
                  rects: [rect],
                  childFrameRects: {},
                  dpr: 2,
                  viewportWidth: 800,
                  viewportHeight: 600,
                },
              },
            };
          }
          return { result: { value: true } };
        }
        return {};
      },
    };
    const redaction = await prepareCaptureRedaction({
      debuggee,
      tabId: "t-freeze",
      webContentsId: 1,
      log: () => {},
    });
    try {
      await redaction.verify();
      await assert.rejects(
        () => redaction.verify(),
        (err: unknown) => err instanceof PreviewCaptureRedactionError && err.reason === "verification-mismatch",
      );
    } finally {
      await redaction.cleanup();
    }
  });

  it("P1-1 R2: A->B->A CSS animation/transform drift mid-capture (zero DOM mutation) and running Web Animations fail closed", () => {
    let pwLeft = 20;
    const rafQueue: Array<() => void> = [];
    const existingAnim = {
      playState: "running" as string,
      currentTime: 42,
      pause() { this.playState = "paused"; },
      play() { this.playState = "running"; },
    };
    const anims: Array<typeof existingAnim> = [existingAnim];
    class MockElement {
      tagName = "INPUT";
      type = "password";
      id = "pw";
      value = "super-secret";
      isConnected = true;
      parentNode: unknown = null;
      parentElement: unknown = null;
      getAttribute(k: string) { return k === "type" ? "password" : null; }
      hasAttribute() { return false; }
      matches(sel: string) { return sel.includes("input"); }
      getBoundingClientRect() { return { left: pwLeft, top: 40, right: pwLeft + 200, bottom: 72 }; }
    }
    class MockHTMLInputElement extends MockElement {}
    const pw = new MockHTMLInputElement();
    class MockDocument {
      documentElement = { tagName: "HTML", isConnected: true, parentNode: null };
      querySelectorAll(sel: string) { return sel.includes("input") ? [pw] : []; }
      createTreeWalker() { return { nextNode: () => null }; }
      getAnimations() { return anims; }
      addEventListener() {}
      removeEventListener() {}
    }
    let nextRaf = 1;
    const sandbox: Record<string, unknown> = {
      document: new MockDocument(),
      window: { innerWidth: 800, innerHeight: 600, devicePixelRatio: 2, addEventListener() {}, removeEventListener() {} },
      Document: MockDocument,
      ShadowRoot: class {},
      DocumentFragment: class {},
      Element: MockElement,
      HTMLInputElement: MockHTMLInputElement,
      HTMLTextAreaElement: class {},
      HTMLSelectElement: class {},
      Node: { TEXT_NODE: 3 },
      NodeFilter: { SHOW_TEXT: 4 },
      TextEncoder,
      MutationObserver: class { observe() {} disconnect() {} takeRecords() { return []; } },
      getComputedStyle: () => ({ overflow: "visible", overflowX: "visible", overflowY: "visible", display: "block", visibility: "visible", opacity: "1" }),
      requestAnimationFrame: (cb: () => void) => { rafQueue.push(cb); return nextRaf++; },
      cancelAnimationFrame: () => {},
    };
    sandbox.globalThis = sandbox;
    NodeVm.runInNewContext(`(${captureRedactionPage.toString()})("s", "m", "__r2_aba", false)`, sandbox);
    const api = sandbox.__r2_aba as {
      collect: (budget: number) => CollectedFrame;
      apply: (d: { show: number[]; mask: number[]; maskAllText: boolean }) => boolean;
      verify: () => FrameVerification;
      cleanup: () => boolean;
    };
    // Case A: A->B->A motion on a mid-capture rAF tick with zero DOM mutation & zero scroll/resize.
    api.collect(100_000);
    api.apply({ show: [], mask: [], maskAllText: false });
    assert.equal(api.verify().ok, true);
    assert.equal(existingAnim.playState, "paused", "running animations must pause at pre-capture freeze");
    pwLeft = 260;
    const tick = rafQueue.shift();
    assert.ok(tick, "capture watch rAF must be armed");
    tick();
    pwLeft = 20; // returned to original A before post-capture verify!
    const afterAba = api.verify();
    assert.equal(afterAba.ok, false, "A->B->A mid-capture motion must fail closed even when back at A");
    assert.ok(afterAba.failures > 0);
    api.cleanup();
    assert.equal(existingAnim.playState, "running", "cleanup must resume paused animations");

    // Case B: Newly started Web Animation running during capture must fail closed.
    NodeVm.runInNewContext(`(${captureRedactionPage.toString()})("s", "m", "__r2_anim", false)`, sandbox);
    const api2 = sandbox.__r2_anim as typeof api;
    api2.collect(100_000);
    api2.apply({ show: [], mask: [], maskAllText: false });
    assert.equal(api2.verify().ok, true);
    anims.push({ playState: "running", currentTime: 5, pause() {}, play() {} });
    assert.equal(api2.verify().ok, false, "newly started running animation mid-capture must fail closed");
    api2.cleanup();
  });

  it("P1-2 R2: mid-recording modal/popover forces hidePopover+showPopover re-promotion and fails closed if promotion throws", () => {
    const topLayerStack: unknown[] = [];
    let failNextShow = false;
    class MockEl {
      tagName: string;
      type = "";
      id = "";
      value = "";
      isConnected = true;
      parentNode: unknown = null;
      parentElement: unknown = null;
      style: Record<string, string> = {};
      className = "";
      textContent = "";
      children: MockEl[] = [];
      constructor(tag: string) { this.tagName = tag.toUpperCase(); }
      getAttribute(k: string) { return k === "type" ? this.type || null : null; }
      setAttribute() {}
      hasAttribute() { return false; }
      appendChild(c: MockEl) { c.parentNode = this; c.parentElement = this; c.isConnected = true; this.children.push(c); return c; }
      removeChild(c: MockEl) { c.parentNode = null; c.isConnected = false; return c; }
      attachShadow() {
        const s = new MockEl("SHADOW");
        return s;
      }
      showPopover() {
        if (failNextShow) throw new Error("popover blocked");
        const idx = topLayerStack.indexOf(this);
        if (idx >= 0) topLayerStack.splice(idx, 1);
        topLayerStack.push(this);
      }
      hidePopover() {
        const idx = topLayerStack.indexOf(this);
        if (idx >= 0) topLayerStack.splice(idx, 1);
      }
      matches(sel: string) {
        if (sel === ":popover-open") return topLayerStack.includes(this);
        return sel.includes("input") && this.tagName === "INPUT";
      }
      getBoundingClientRect() { return { left: 10, top: 20, right: 130, bottom: 48 }; }
    }
    class MockInput extends MockEl {
      constructor() { super("INPUT"); this.type = "password"; this.value = "secret"; }
    }
    const pw = new MockInput();
    const dlg = new MockEl("DIALOG");
    const docEl = new MockEl("HTML");
    class MockDocument {
      documentElement = docEl;
      createElement(tag: string) { return new MockEl(tag); }
      querySelectorAll(sel: string) {
        if (sel === ":modal, :popover-open") return [...topLayerStack];
        return sel.includes("input") ? [pw] : [];
      }
      createTreeWalker() { return { nextNode: () => null }; }
      addEventListener() {}
      removeEventListener() {}
    }
    const sandbox: Record<string, unknown> = {
      document: new MockDocument(),
      window: { innerWidth: 800, innerHeight: 600, devicePixelRatio: 2, addEventListener() {}, removeEventListener() {} },
      Document: MockDocument,
      ShadowRoot: class {},
      DocumentFragment: class {},
      Element: MockEl,
      HTMLInputElement: MockInput,
      HTMLTextAreaElement: class {},
      HTMLSelectElement: class {},
      Node: { TEXT_NODE: 3 },
      NodeFilter: { SHOW_TEXT: 4 },
      TextEncoder,
      MutationObserver: class { observe() {} disconnect() {} takeRecords() { return []; } },
      getComputedStyle: () => ({ overflow: "visible", overflowX: "visible", overflowY: "visible", display: "block", visibility: "visible", opacity: "1" }),
      requestAnimationFrame: () => 1,
      cancelAnimationFrame: () => {},
    };
    sandbox.globalThis = sandbox;
    NodeVm.runInNewContext(`(${captureRedactionPage.toString()})("s", "m", "__r2_top", true)`, sandbox);
    const api = sandbox.__r2_top as { verify: () => FrameVerification; cleanup: () => boolean };
    assert.equal(api.verify().ok, true);
    assert.equal(topLayerStack.length, 1);
    const overlayEl = topLayerStack[0];
    assert.ok(overlayEl);

    // Mid-recording: <dialog>.showModal() opens ABOVE already-open overlay!
    topLayerStack.push(dlg);
    assert.equal(topLayerStack[topLayerStack.length - 1], dlg);
    assert.equal(api.verify().ok, true);
    assert.equal(topLayerStack[topLayerStack.length - 1], overlayEl, "overlay must re-promote strictly above mid-recording dialog");

    // Mid-recording: another popover opens and re-promotion throws -> verify MUST fail closed!
    failNextShow = true;
    topLayerStack.push(new MockEl("DIV"));
    const failed = api.verify();
    assert.equal(failed.ok, false, "failed top-layer re-promotion must fail closed");
    assert.ok(failed.failures > 0);
    api.cleanup();
  });
});
