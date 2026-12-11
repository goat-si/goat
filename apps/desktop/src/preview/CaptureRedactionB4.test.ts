// B4 capture redaction hardening tests: [contenteditable], -webkit-text-security, and split text nodes.
import assert from "node:assert/strict";
import { describe, it } from "node:test";
import * as NodeVm from "node:vm";
import { decideFrame } from "./CaptureRedaction.ts";
import { captureRedactionPage, type CollectedFrame, type FrameDecision, type FrameVerification } from "./captureRedactionPage.ts";

describe("B4 CaptureRedaction hardening", () => {
  it("masks split text nodes across adjacent spans and -webkit-text-security fields/texts", () => {
    const decision = decideFrame(
      {
        fields: [
          { index: 0, type: "text", autocomplete: null, name: "pin", id: null, value: "plain-text", maskedByCss: true },
          { index: 1, type: "contenteditable", autocomplete: null, name: null, id: null, ariaLabel: "API Key", value: "not-a-pattern" },
          { index: 2, type: "contenteditable", autocomplete: null, name: null, id: null, ariaLabel: "Comment", value: "safe comment" },
        ],
        texts: [
          { index: 0, text: "Prefix ", groupId: 1 },
          { index: 1, text: "sk-", groupId: 1 },
          { index: 2, text: "live0123456789abcdefXYZ", groupId: 1 },
          { index: 3, text: " suffix", groupId: 1 },
          { index: 4, text: "my-split-", groupId: 2 },
          { index: 5, text: "secret-9988", groupId: 2 },
          { index: 6, text: "styled-pin-1234", groupId: 3, maskedByCss: true },
          { index: 7, text: "Unrelated safe paragraph", groupId: 4 },
        ],
        used: 0,
        overflow: false,
      },
      { filledSecrets: ["my-split-secret-9988"] },
    );
    assert.deepEqual(decision.show, [2]);
    assert.deepEqual(decision.mask, [1, 2, 4, 5, 6]);
  });

  it("collects [contenteditable] roots, flags -webkit-text-security, and groups inline split text nodes in-page", () => {
    class MockText {
      nodeType = 3;
      isConnected = true;
      parentElement: MockElement | null = null;
      parentNode: MockElement | null = null;
      nodeValue: string;
      constructor(value: string) {
        this.nodeValue = value;
      }
    }
    class MockElement {
      tagName: string;
      id = "";
      attrs: Record<string, string> = {};
      isConnected = true;
      parentElement: MockElement | null = null;
      parentNode: MockElement | null = null;
      childNodes: Array<MockElement | MockText> = [];
      _computed: Record<string, string> = {};
      _rects: Array<Record<string, number>> = [{ left: 0, top: 0, right: 100, bottom: 20 }];
      value = "";
      type = "text";
      style = { getPropertyValue: () => "" };
      constructor(tagName: string, opts?: { computed?: Record<string, string>; rects?: Array<Record<string, number>> }) {
        this.tagName = tagName;
        this._computed = { ...(opts?.computed ?? {}) };
        if (opts?.rects) this._rects = opts.rects;
      }
      get textContent(): string {
        return this.childNodes.map((c) => (c instanceof MockText ? c.nodeValue : c.textContent)).join("");
      }
      appendChild<T extends MockElement | MockText>(child: T): T {
        child.parentNode = this;
        child.parentElement = this;
        this.childNodes.push(child);
        return child;
      }
      getAttribute(name: string) {
        return name in this.attrs ? (this.attrs[name] ?? null) : null;
      }
      setAttribute(name: string, val: string) {
        this.attrs[name] = val;
      }
      hasAttribute(name: string) {
        return name in this.attrs;
      }
      matches(selector: string) {
        const lower = this.tagName.toLowerCase();
        return selector.split(",").map((s) => s.trim().toLowerCase()).includes(lower);
      }
      getClientRects() {
        return this._rects;
      }
      getBoundingClientRect() {
        return this._rects[0] ?? { left: 0, top: 0, right: 0, bottom: 0 };
      }
    }
    class MockHTMLElement extends MockElement {}
    class MockHTMLInputElement extends MockHTMLElement {}
    class MockHTMLTextAreaElement extends MockHTMLElement {}
    class MockHTMLSelectElement extends MockHTMLElement {}

    const docElements: MockElement[] = [];
    const docTextNodes: MockText[] = [];
    class MockDocument {
      querySelectorAll(sel: string) {
        if (sel.includes("input")) {
          return docElements.filter(
            (e) =>
              ["INPUT", "TEXTAREA", "SELECT"].includes(e.tagName.toUpperCase()) ||
              (sel.includes("[contenteditable]") && e.hasAttribute("contenteditable")),
          );
        }
        return [];
      }
      createTreeWalker(root: unknown) {
        const collected: MockText[] = [];
        const walk = (node: unknown) => {
          if (node instanceof MockText) collected.push(node);
          else if (node instanceof MockElement) for (const c of node.childNodes) walk(c);
          else if (node === doc) for (const t of docTextNodes) collected.push(t);
        };
        walk(root);
        let idx = 0;
        return { nextNode: () => collected[idx++] ?? null };
      }
      addEventListener() {}
      removeEventListener() {}
    }
    const doc = new MockDocument();
    const sandbox: Record<string, unknown> = {
      document: doc,
      Document: MockDocument,
      ShadowRoot: class {},
      DocumentFragment: class {},
      Element: MockElement,
      HTMLElement: MockHTMLElement,
      HTMLInputElement: MockHTMLInputElement,
      HTMLTextAreaElement: MockHTMLTextAreaElement,
      HTMLSelectElement: MockHTMLSelectElement,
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
      getComputedStyle: (el: MockElement) => ({
        display: el._computed["display"] ?? "block",
        visibility: "visible",
        opacity: "1",
        overflow: "visible",
        overflowX: "visible",
        overflowY: "visible",
        getPropertyValue: (name: string) => el._computed[name] ?? "",
      }),
    };
    sandbox["globalThis"] = sandbox;
    const installer = NodeVm.runInNewContext(`(${captureRedactionPage.toString()})`, sandbox) as (
      showAttr: string,
      maskAttr: string,
      key: string,
    ) => boolean;
    assert.equal(installer("data-show", "data-mask", "b4Key"), true);
    const helper = sandbox["b4Key"] as {
      collect: (budget: number) => CollectedFrame;
      apply: (decision: FrameDecision) => boolean;
      verify: () => FrameVerification;
      cleanup: () => boolean;
    };

    const editableRoot = new MockHTMLElement("DIV", { rects: [{ left: 10, top: 10, right: 210, bottom: 40 }] });
    editableRoot.setAttribute("contenteditable", "true");
    editableRoot.setAttribute("aria-label", "API Key");
    const nestedEditable = new MockHTMLElement("SPAN", { computed: { display: "inline" } });
    nestedEditable.setAttribute("contenteditable", "true");
    const editableText = new MockText("custom-opaque-val");
    nestedEditable.appendChild(editableText);
    editableRoot.appendChild(nestedEditable);

    const nonEditable = new MockHTMLElement("DIV");
    nonEditable.setAttribute("contenteditable", "false");

    const secInput = new MockHTMLInputElement("INPUT", {
      computed: { "-webkit-text-security": "disc" },
      rects: [{ left: 10, top: 50, right: 150, bottom: 80 }],
    });
    secInput.value = "1234";
    const secSpan = new MockHTMLElement("SPAN", {
      computed: { display: "inline", "-webkit-text-security": "circle" },
      rects: [{ left: 10, top: 90, right: 120, bottom: 110 }],
    });
    const secSpanText = new MockText("pin-9876");
    secSpan.appendChild(secSpanText);

    const para = new MockHTMLElement("P", { computed: { display: "block" } });
    const s1 = new MockHTMLElement("SPAN", {
      computed: { display: "inline" },
      rects: [{ left: 10, top: 120, right: 40, bottom: 140 }],
    });
    const t1 = new MockText("sk-");
    s1.appendChild(t1);
    const s2 = new MockHTMLElement("SPAN", {
      computed: { display: "inline" },
      rects: [{ left: 40, top: 120, right: 240, bottom: 140 }],
    });
    const t2 = new MockText("live0123456789abcdefXYZ");
    s2.appendChild(t2);
    para.appendChild(s1);
    para.appendChild(s2);

    docElements.push(editableRoot, nestedEditable, nonEditable, secInput, secSpan, para, s1, s2);
    docTextNodes.push(editableText, secSpanText, t1, t2);

    const collected = helper.collect(256 * 1024);
    assert.equal(collected.fields.length, 2);
    assert.equal(collected.fields[0]?.type, "contenteditable");
    assert.equal(collected.fields[0]?.value, "custom-opaque-val");
    assert.equal(collected.fields[1]?.maskedByCss, true);

    const tSec = collected.texts.find((t) => t.text === "pin-9876");
    const tPart1 = collected.texts.find((t) => t.text === "sk-");
    const tPart2 = collected.texts.find((t) => t.text === "live0123456789abcdefXYZ");
    assert.equal(tSec?.maskedByCss, true);
    assert.ok(tPart1 && tPart2 && tPart1.groupId === tPart2.groupId, "adjacent inline spans must share groupId");

    const decision = decideFrame(collected);
    assert.deepEqual([...decision.show], [], "API Key contenteditable and -webkit-text-security input must stay masked");
    assert.ok(tSec && decision.mask.includes(tSec.index));
    assert.ok(tPart1 && decision.mask.includes(tPart1.index));
    assert.ok(tPart2 && decision.mask.includes(tPart2.index));

    helper.apply(decision);
    const verified = helper.verify();
    assert.equal(verified.ok, true);
    assert.ok((verified.rects?.length ?? 0) >= 4);
    helper.cleanup();
  });
});
