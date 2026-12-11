// RED-first regression tests for Item 3:
// Logged-out public e-commerce/insurance pages with hidden empty #CustomerPassword login forms
// (display:none, visibility:hidden, opacity:0, 0x0, collapsed/offscreen) must NOT emit phantom
// redaction rects, mark the public page sensitive, or falsely fail screenshot/recording with
// redaction_refused, while ANY visible OR non-empty OR newly-revealed password field remains 100% fail-closed.
import assert from "node:assert/strict";
import { describe, it } from "node:test";
import * as NodeVm from "node:vm";
import { decideFrame, prepareCaptureRedaction } from "./CaptureRedaction.ts";
import { decideLive } from "./RecordingRedaction.ts";
import { captureRedactionPage, type CollectedFrame, type FrameDecision, type FrameVerification } from "./captureRedactionPage.ts";

function createHiddenPasswordHarness(live = false) {
  class MockNode {
    nodeType: number;
    isConnected = true;
    parentNode: MockNode | null = null;
    parentElement: MockElement | null = null;
    childNodes: MockNode[] = [];
    constructor(nodeType: number) {
      this.nodeType = nodeType;
    }
    appendChild<T extends MockNode>(child: T): T {
      child.parentNode = this;
      if (this instanceof MockElement) child.parentElement = this;
      this.childNodes.push(child);
      return child;
    }
  }
  class MockElement extends MockNode {
    tagName: string;
    id = "";
    type = "text";
    value = "";
    attrs = new Map<string, string>();
    computed: Record<string, string>;
    rect: { left: number; top: number; right: number; bottom: number };
    style: Record<string, unknown> = { getPropertyValue: () => "" };
    className = "";
    labels: MockElement[] = [];
    constructor(
      tagName: string,
      opts?: {
        id?: string;
        type?: string;
        value?: string;
        computed?: Record<string, string>;
        rect?: { left: number; top: number; right: number; bottom: number };
      },
    ) {
      super(1);
      this.tagName = tagName.toUpperCase();
      if (opts?.id) this.id = opts.id;
      if (opts?.type) {
        this.type = opts.type;
        this.attrs.set("type", opts.type);
      }
      if (opts?.value !== undefined) this.value = opts.value;
      this.computed = { display: "block", visibility: "visible", opacity: "1", overflow: "visible", overflowX: "visible", overflowY: "visible", ...(opts?.computed ?? {}) };
      this.rect = opts?.rect ?? { left: 20, top: 40, right: 220, bottom: 72 };
    }
    getAttribute(name: string) {
      return this.attrs.get(name) ?? null;
    }
    setAttribute(name: string, val: string) {
      this.attrs.set(name, val);
    }
    hasAttribute(name: string) {
      return this.attrs.has(name);
    }
    matches(selector: string) {
      const lower = this.tagName.toLowerCase();
      return selector.split(",").map((s) => s.trim().toLowerCase()).includes(lower);
    }
    getBoundingClientRect() {
      return this.rect;
    }
    getClientRects() {
      return [this.rect];
    }
    attachShadow() {
      return new MockElement("SHADOW");
    }
    removeChild(c: MockNode) {
      c.parentNode = null;
      c.isConnected = false;
      return c;
    }
  }
  class MockHTMLInputElement extends MockElement {
    constructor(opts?: ConstructorParameters<typeof MockElement>[1]) {
      super("INPUT", opts);
    }
  }
  const elements: MockElement[] = [];
  const docEl = new MockElement("HTML");
  class MockDocument extends MockNode {
    documentElement = docEl;
    constructor() {
      super(9);
    }
    createElement(tag: string) {
      return new MockElement(tag);
    }
    querySelectorAll(sel: string) {
      if (sel === ":modal, :popover-open") return [];
      return elements.filter((el) => el.matches(sel));
    }
    createTreeWalker() {
      return { nextNode: () => null };
    }
    addEventListener() {}
    removeEventListener() {}
  }

  let observerCb: ((records: Array<Record<string, unknown>>) => void) | undefined;
  const doc = new MockDocument();
  const sandbox: Record<string, unknown> = {
    document: doc,
    window: { innerWidth: 1280, innerHeight: 720, devicePixelRatio: 2, addEventListener() {}, removeEventListener() {} },
    Document: MockDocument,
    ShadowRoot: class extends MockNode {},
    DocumentFragment: class extends MockNode {},
    Element: MockElement,
    HTMLElement: MockElement,
    HTMLInputElement: MockHTMLInputElement,
    HTMLTextAreaElement: class extends MockElement {},
    HTMLSelectElement: class extends MockElement {},
    Node: Object.assign(MockNode, { TEXT_NODE: 3 }),
    NodeFilter: { SHOW_TEXT: 4 },
    TextEncoder,
    MutationObserver: class {
      constructor(cb: (records: Array<Record<string, unknown>>) => void) {
        observerCb = cb;
      }
      observe() {}
      disconnect() {}
      takeRecords() {
        return [];
      }
    },
    requestAnimationFrame: () => 1,
    cancelAnimationFrame: () => {},
    getComputedStyle: (el: MockElement) => ({
      ...el.computed,
      getPropertyValue: (prop: string) => el.computed[prop] ?? "",
    }),
  };
  sandbox["globalThis"] = sandbox;
  const installer = NodeVm.runInNewContext(`(${captureRedactionPage.toString()})`, sandbox) as (
    s: string,
    m: string,
    k: string,
    isLive: boolean,
  ) => boolean;
  assert.equal(installer("data-s", "data-m", "hpKey", live), true);
  const helper = sandbox["hpKey"] as {
    collect: (budget: number) => CollectedFrame;
    apply: (decision: FrameDecision, remask?: boolean) => boolean;
    verify: () => FrameVerification;
    liveCandidates: (budget: number) => Parameters<typeof decideLive>[0];
    clear: (decision: ReturnType<typeof decideLive>) => boolean;
    cleanup: () => boolean;
  };
  return { helper, elements, MockElement, MockHTMLInputElement, triggerMutation: (records: Array<Record<string, unknown>>) => observerCb?.(records) };
}

describe("Item 3: hidden empty #CustomerPassword on logged-out public pages", () => {
  it("allows genuinely hidden empty #CustomerPassword (display:none, visibility:hidden, opacity:0, 0x0, offscreen/collapsed) with 0 phantom rects while keeping visible or non-empty password fields 100% masked", () => {
    const h = createHiddenPasswordHarness(false);

    // 1. display:none container with empty #CustomerPassword
    const modalNone = new h.MockElement("DIV", { computed: { display: "none" } });
    const pwNone = modalNone.appendChild(new h.MockHTMLInputElement({ id: "CustomerPassword", type: "password", value: "", rect: { left: 0, top: 0, right: 0, bottom: 0 } }));
    // 2. visibility:hidden drawer with empty #CustomerPassword (still has non-zero layout box!)
    const pwVisHidden = new h.MockHTMLInputElement({
      id: "CustomerPasswordVis",
      type: "password",
      value: "",
      computed: { visibility: "hidden" },
      rect: { left: 100, top: 100, right: 300, bottom: 132 },
    });
    // 3. opacity:0 ancestor with empty #CustomerPassword
    const modalOpacity = new h.MockElement("DIV", { computed: { opacity: "0" } });
    const pwOpacity = modalOpacity.appendChild(
      new h.MockHTMLInputElement({ id: "CustomerPasswordOp", type: "password", value: "", rect: { left: 100, top: 150, right: 300, bottom: 182 } }),
    );
    // 4. 0x0 / collapsed container with empty #CustomerPassword
    const pwZero = new h.MockHTMLInputElement({
      id: "CustomerPasswordZero",
      type: "password",
      value: "",
      rect: { left: 50, top: 50, right: 50, bottom: 50 },
    });
    // 5. offscreen empty #CustomerPassword
    const pwOffscreen = new h.MockHTMLInputElement({
      id: "CustomerPasswordOffscreen",
      type: "password",
      value: "",
      rect: { left: -9999, top: 10, right: -9799, bottom: 42 },
    });

    h.elements.push(pwNone, pwVisHidden, pwOpacity, pwZero, pwOffscreen);

    const collected = h.helper.collect(256 * 1024);
    assert.equal(collected.fields.length, 5);
    const decision = decideFrame(collected);
    assert.deepEqual([...decision.show], [0, 1, 2, 3, 4], "all genuinely hidden & empty password inputs should be shown (no phantom mask)");
    h.helper.apply(decision);
    const verified = h.helper.verify();
    assert.equal(verified.ok, true);
    assert.equal(verified.rects?.length, 0, "logged-out page with only hidden empty password forms must emit 0 redaction rects");

    // Even if the visibility:hidden drawer shifts its box while staying hidden & empty, post-capture verify MUST NOT refuse!
    pwVisHidden.rect = { left: 140, top: 100, right: 340, bottom: 132 };
    const verified2 = h.helper.verify();
    assert.equal(verified2.ok, true, "shifting hidden empty password drawer must not trigger verification-mismatch/redaction_refused");
    h.helper.cleanup();
  });

  it("FAIL-CLOSED: keeps ANY visible empty password field and ANY hidden non-empty password field 100% masked, and refuses if a hidden empty password becomes visible or filled mid-capture", () => {
    // A. Visible empty password field -> MUST remain masked (1 rect)!
    const hVis = createHiddenPasswordHarness(false);
    const visibleEmptyPw = new hVis.MockHTMLInputElement({
      id: "CustomerPassword",
      type: "password",
      value: "",
      rect: { left: 20, top: 40, right: 220, bottom: 72 },
    });
    hVis.elements.push(visibleEmptyPw);
    const dVis = decideFrame(hVis.helper.collect(64 * 1024));
    assert.deepEqual([...dVis.show], [], "visible empty password field MUST stay masked");
    hVis.helper.apply(dVis);
    const vVis = hVis.helper.verify();
    assert.equal(vVis.ok, true);
    assert.equal(vVis.rects?.length, 1);
    hVis.helper.cleanup();

    // B. Hidden NON-EMPTY password field (e.g. autofilled in hidden modal) -> MUST remain masked!
    const hFilled = createHiddenPasswordHarness(false);
    const hiddenFilledPw = new hFilled.MockHTMLInputElement({
      id: "CustomerPassword",
      type: "password",
      value: "autofilled-secret",
      computed: { visibility: "hidden" },
      rect: { left: 20, top: 40, right: 220, bottom: 72 },
    });
    hFilled.elements.push(hiddenFilledPw);
    const dFilled = decideFrame(hFilled.helper.collect(64 * 1024));
    assert.deepEqual([...dFilled.show], [], "hidden NON-EMPTY password field MUST stay masked");
    hFilled.helper.apply(dFilled);
    const vFilled = hFilled.helper.verify();
    assert.equal(vFilled.ok, true);
    assert.equal(vFilled.rects?.length, 1);
    hFilled.helper.cleanup();

    // C. Hidden empty password field that BECOMES VISIBLE mid-capture -> post-capture verify MUST FAIL CLOSED!
    const hReveal = createHiddenPasswordHarness(false);
    const drawer = new hReveal.MockElement("DIV", { computed: { display: "none" } });
    const pwReveal = drawer.appendChild(
      new hReveal.MockHTMLInputElement({ id: "CustomerPassword", type: "password", value: "", rect: { left: 20, top: 40, right: 220, bottom: 72 } }),
    );
    hReveal.elements.push(pwReveal);
    const dRev = decideFrame(hReveal.helper.collect(64 * 1024));
    assert.deepEqual([...dRev.show], [0]);
    hReveal.helper.apply(dRev);
    assert.equal(hReveal.helper.verify().ok, true);
    // Mid-capture: modal opens (display changes to block)!
    drawer.computed["display"] = "block";
    const vAfterReveal = hReveal.helper.verify();
    assert.equal(vAfterReveal.ok, false, "hidden empty password revealed mid-capture MUST fail closed");
    assert.ok(vAfterReveal.failures > 0);
    hReveal.helper.cleanup();

    // D. Hidden empty password field that gets FILLED mid-capture -> post-capture verify MUST FAIL CLOSED!
    const hFillMid = createHiddenPasswordHarness(false);
    const pwFillMid = new hFillMid.MockHTMLInputElement({
      id: "CustomerPassword",
      type: "password",
      value: "",
      computed: { visibility: "hidden" },
      rect: { left: 20, top: 40, right: 220, bottom: 72 },
    });
    hFillMid.elements.push(pwFillMid);
    const dFm = decideFrame(hFillMid.helper.collect(64 * 1024));
    assert.deepEqual([...dFm.show], [0]);
    hFillMid.helper.apply(dFm);
    assert.equal(hFillMid.helper.verify().ok, true);
    pwFillMid.value = "late-autofill";
    const vAfterFill = hFillMid.helper.verify();
    assert.equal(vAfterFill.ok, false, "hidden empty password filled mid-capture MUST fail closed");
    hFillMid.helper.cleanup();
  });

  it("RecordingRedaction decideLive + live mode allows hidden empty #CustomerPassword and immediately re-masks if revealed", () => {
    const h = createHiddenPasswordHarness(true);
    const drawer = new h.MockElement("DIV", { computed: { display: "none" } });
    const pw = drawer.appendChild(
      new h.MockHTMLInputElement({ id: "CustomerPassword", type: "password", value: "", rect: { left: 20, top: 40, right: 220, bottom: 72 } }),
    );
    h.elements.push(pw);
    const cands = h.helper.liveCandidates(64 * 1024);
    const liveDec = decideLive(cands);
    assert.deepEqual([...liveDec.show], [0], "decideLive should clear genuinely hidden empty password field");
    h.helper.clear(liveDec);
    assert.equal(h.helper.verify().rects?.length, 0);

    // Drawer opens during live recording -> must immediately mask the newly visible password field!
    drawer.computed["display"] = "block";
    const afterOpen = h.helper.verify();
    assert.equal(afterOpen.ok, true);
    assert.equal(afterOpen.rects?.length, 1, "live recording must immediately paint mask box when hidden password opens");
    h.helper.cleanup();
  });

  it("prepareCaptureRedaction reports sensitive() === false for logged-out public page with only hiddenEmpty #CustomerPassword", async () => {
    const debuggee = {
      on() {},
      off() {},
      sendCommand: async (method: string, params?: Record<string, unknown>) => {
        if (method === "Page.getFrameTree") return { frameTree: { frame: { id: "top", url: "https://shop.example/" }, childFrames: [] } };
        if (method === "Page.createIsolatedWorld") return { executionContextId: 1 };
        if (method === "DOM.getDocument") return { root: { backendNodeId: 1 } };
        if (method === "Runtime.evaluate") {
          const expr = String(params?.["expression"] ?? "");
          if (expr.includes(".collect(")) {
            return {
              result: {
                value: {
                  fields: [
                    { index: 0, type: "password", autocomplete: "current-password", name: "customer[password]", id: "CustomerPassword", value: "", hiddenEmpty: true },
                  ],
                  texts: [{ index: 0, text: "Public Product Page" }],
                  used: 19,
                  overflow: false,
                },
              },
            };
          }
          if (expr.includes(".verify(")) {
            return { result: { value: { ok: true, forced: 0, failures: 0, rects: [], childFrameRects: {}, dpr: 2, viewportWidth: 1280, viewportHeight: 720 } } };
          }
          return { result: { value: true } };
        }
        return {};
      },
    };
    const redaction = await prepareCaptureRedaction({ debuggee, tabId: "tab-public", webContentsId: 1, log: () => {} });
    assert.equal(redaction.sensitive(), false, "logged-out page with only hidden empty #CustomerPassword must not be marked sensitive");
    await redaction.cleanup();
  });
});
