// RED-first regression tests for Item 3:
// Logged-out public e-commerce/insurance pages with hidden empty #CustomerPassword login forms
// (display:none, visibility:hidden, opacity:0, 0x0, collapsed/offscreen) must NOT emit phantom
// redaction rects, mark the public page sensitive, or falsely fail screenshot/recording with
// redaction_refused, while ANY visible OR non-empty OR newly-revealed password field remains 100% fail-closed.
import assert from "node:assert/strict";
import { describe, it } from "node:test";
import * as NodeVm from "node:vm";
import { decideFrame } from "./CaptureRedaction.ts";
import { captureRedactionPage, type CollectedFrame, type FrameDecision, type FrameVerification } from "./captureRedactionPage.ts";

function createHiddenPasswordHarness() {
  class MockNode {
    nodeType: number;
    isConnected = true;
    parentNode: MockNode | null = null;
    parentElement: MockElement | null = null;
    childNodes: MockNode[] = [];
    constructor(nodeType: number) { this.nodeType = nodeType; }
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
    constructor(tagName: string, opts?: { id?: string; type?: string; value?: string; computed?: Record<string, string>; rect?: { left: number; top: number; right: number; bottom: number } }) {
      super(1);
      this.tagName = tagName.toUpperCase();
      if (opts?.id) this.id = opts.id;
      if (opts?.type) { this.type = opts.type; this.attrs.set("type", opts.type); }
      if (opts?.value !== undefined) this.value = opts.value;
      this.computed = { display: "block", visibility: "visible", opacity: "1", overflow: "visible", overflowX: "visible", overflowY: "visible", ...(opts?.computed ?? {}) };
      this.rect = opts?.rect ?? { left: 20, top: 40, right: 220, bottom: 72 };
    }
    getAttribute(name: string) { return this.attrs.get(name) ?? null; }
    setAttribute(name: string, val: string) { this.attrs.set(name, val); }
    hasAttribute(name: string) { return this.attrs.has(name); }
    matches(selector: string) { return selector.split(",").map((s) => s.trim().toLowerCase()).includes(this.tagName.toLowerCase()); }
    getBoundingClientRect() { return this.rect; }
    getClientRects() { return [this.rect]; }
  }
  class MockHTMLInputElement extends MockElement {
    constructor(opts?: ConstructorParameters<typeof MockElement>[1]) { super("INPUT", opts); }
  }
  const elements: MockElement[] = [];
  class MockDocument extends MockNode {
    documentElement = new MockElement("HTML");
    constructor() { super(9); }
    createElement(tag: string) { return new MockElement(tag); }
    querySelectorAll(sel: string) { return sel === ":modal, :popover-open" ? [] : elements.filter((el) => el.matches(sel)); }
    createTreeWalker() { return { nextNode: () => null }; }
    addEventListener() {}
    removeEventListener() {}
  }
  const sandbox: Record<string, unknown> = {
    document: new MockDocument(),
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
    MutationObserver: class { observe() {} disconnect() {} takeRecords() { return []; } },
    requestAnimationFrame: () => 1,
    cancelAnimationFrame: () => {},
    getComputedStyle: (el: MockElement) => ({ ...el.computed, getPropertyValue: (prop: string) => el.computed[prop] ?? "" }),
  };
  sandbox["globalThis"] = sandbox;
  const installer = NodeVm.runInNewContext(`(${captureRedactionPage.toString()})`, sandbox) as (s: string, m: string, k: string, isLive: boolean) => boolean;
  assert.equal(installer("data-s", "data-m", "hpKey", false), true);
  const helper = sandbox["hpKey"] as {
    collect: (budget: number) => CollectedFrame;
    apply: (decision: FrameDecision) => boolean;
    verify: () => FrameVerification;
    cleanup: () => boolean;
  };
  return { helper, elements, MockElement, MockHTMLInputElement };
}

describe("Item 3: hidden empty password fail-closed guards", () => {
  it("keeps visible empty and hidden non-empty passwords masked, and fails closed if revealed or filled mid-capture", () => {
    for (const [label, opts] of [
      ["visible empty", { value: "" }],
      ["hidden non-empty", { value: "autofilled-secret", computed: { visibility: "hidden" } }],
    ] as const) {
      const h = createHiddenPasswordHarness();
      h.elements.push(new h.MockHTMLInputElement({ id: "CustomerPassword", type: "password", ...opts }));
      const dec = decideFrame(h.helper.collect(64 * 1024));
      assert.deepEqual([...dec.show], [], label);
      h.helper.apply(dec);
      assert.equal(h.helper.verify().rects?.length, 1, label);
      h.helper.cleanup();
    }

    const hReveal = createHiddenPasswordHarness();
    const drawer = new hReveal.MockElement("DIV", { computed: { display: "none" } });
    hReveal.elements.push(drawer.appendChild(new hReveal.MockHTMLInputElement({ id: "CustomerPassword", type: "password", value: "" })));
    hReveal.helper.apply(decideFrame(hReveal.helper.collect(64 * 1024)));
    assert.equal(hReveal.helper.verify().ok, true);
    drawer.computed["display"] = "block";
    assert.equal(hReveal.helper.verify().ok, false, "revealed mid-capture must fail closed");
    hReveal.helper.cleanup();

    const hFill = createHiddenPasswordHarness();
    const pw = new hFill.MockHTMLInputElement({ id: "CustomerPassword", type: "password", value: "", computed: { visibility: "hidden" } });
    hFill.elements.push(pw);
    hFill.helper.apply(decideFrame(hFill.helper.collect(64 * 1024)));
    assert.equal(hFill.helper.verify().ok, true);
    pw.value = "late-autofill";
    assert.equal(hFill.helper.verify().ok, false, "filled mid-capture must fail closed");
    hFill.helper.cleanup();
  });
});
