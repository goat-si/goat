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
});
