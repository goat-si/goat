import * as NodeVm from "node:vm";
import { describe, expect, it, vi } from "vitest";
import {
  isSensitiveField,
  redactText,
  redactUnknownValue,
  REDACTION_REPLACEMENT,
} from "../src/observation.ts";
import { evaluateExpressionWithTermination } from "../src/pageAdapter.ts";
import { decideScreenshotFrame } from "../src/screenshotRedaction.ts";
import {
  SCREENSHOT_REDACTION_PAGE_SCRIPT,
  type CollectedFrame,
} from "../src/screenshotRedactionPage.ts";
import { executeTabOp, fitsValueBudget } from "../src/tabActions.ts";
import { createManager } from "./fakeBrowserFixture.ts";

describe("Wave 6 P0-1: browser-helper evaluate & JSON redaction", () => {
  it("delegates to @goat2/secret-redaction for extended token patterns (xAI, Google, GitLab, PEM)", () => {
    const xai = ["xa", "i-", "abcdefghijklmnopqrstuvwxyz1234567890"].join("");
    const google = ["AI", "za", "SyD-1234567890abcdefghijklmnopqrstu"].join("");
    const gitlab = ["gl", "pat-", "abcdefghij1234567890"].join("");
    const pemHeader = ["-----BE", "GIN RSA PRI", "VATE KEY-----"].join("");
    const pemFooter = ["-----E", "ND RSA PRI", "VATE KEY-----"].join("");
    const pem = `${pemHeader}\nMIIEpAIBAAKCAQEA\n${pemFooter}`;

    expect(redactText(xai)).toBe(REDACTION_REPLACEMENT);
    expect(redactText(google)).toBe(REDACTION_REPLACEMENT);
    expect(redactText(gitlab)).toBe(REDACTION_REPLACEMENT);
    expect(redactText(pem)).toBe(REDACTION_REPLACEMENT);
  });

  it("redacts BOTH JSON object keys and values and preserves collision suffixes", () => {
    const keySecretA = ["sk-", "live-", "aaaaaaaaaaaaaaaaaaaa1234"].join("");
    const keySecretB = ["sk-", "live-", "bbbbbbbbbbbbbbbbbbbb5678"].join("");
    const nestedKey = ["xa", "i-", "secretkeyvalue1234567890abcdef"].join("");
    const nestedVal = ["AI", "za", "SyD-1234567890abcdefghijklmnopqrstu"].join("");
    const input = {
      [keySecretA]: "ok-a",
      [keySecretB]: "ok-b",
      nested: {
        [nestedKey]: nestedVal,
      },
    };
    const out = redactUnknownValue(input) as Record<string, unknown>;
    const serialized = JSON.stringify(out);
    expect(serialized).not.toContain(keySecretA);
    expect(serialized).not.toContain(keySecretB);
    expect(serialized).not.toContain(nestedKey);
    expect(serialized).not.toContain(nestedVal);
    expect(out[REDACTION_REPLACEMENT]).toBe("ok-a");
    expect(out[`${REDACTION_REPLACEMENT}#2`]).toBe("ok-b");
    expect((out["nested"] as Record<string, unknown>)[REDACTION_REPLACEMENT]).toBe(REDACTION_REPLACEMENT);
  });

  it("handles BigInt safely in fitsValueBudget and evaluate without throwing TypeError", async () => {
    expect(() => fitsValueBudget(1n)).not.toThrow();
    expect(fitsValueBudget(1n)).toBe(false);

    const { manager, harness } = createManager();
    const opened = await manager.handleTabRequest({
      id: "open-bigint",
      threadKey: "env:t-bigint",
      request: { op: "open", url: "https://example.test/" },
    });
    expect(opened.outcome.kind).toBe("ok");
    const tabRef = opened.outcome.kind === "ok" ? opened.outcome.tabRef! : undefined;
    expect(tabRef).toBeDefined();

    const page = harness.pages[0]!;
    page.evaluateHook = async () => ({ ok: true, value: { count: 9007199254740993n, flag: true } });

    const res = await manager.handleTabRequest({
      id: "eval-bigint",
      threadKey: "env:t-bigint",
      request: { op: "evaluate", tabRef, expression: "({ count: 9007199254740993n, flag: true })" },
    });
    expect(res.outcome.kind).toBe("ok");
    if (res.outcome.kind === "ok") {
      const value = res.outcome.value as { result: { count: string; flag: boolean } };
      expect(value.result.count).toBe("9007199254740993");
      expect(value.result.flag).toBe(true);
    }
    await manager.shutdown();
  });

  it("redacts dynamic page-secret values and tab cookies in evaluate keys and values", async () => {
    const { manager, harness } = createManager();
    const opened = await manager.handleTabRequest({
      id: "open-dyn",
      threadKey: "env:t-dyn",
      request: { op: "open", url: "https://shop.example.kr/account" },
    });
    const tabRef = opened.outcome.kind === "ok" ? opened.outcome.tabRef! : undefined;
    expect(tabRef).toBeDefined();

    const page = harness.pages[0]!;
    const dynPassword = "MyUniquePassword!7788";
    const dynCookie = "sess_9f8e7d6c5b4a3210fedcba";
    (page as unknown as {
      collectDynamicSecrets?: () => Promise<{
        readonly sensitiveValues: ReadonlyArray<string>;
        readonly cookies: ReadonlyArray<{ readonly name: string; readonly value: string; readonly httpOnly?: boolean }>;
      }>;
    }).collectDynamicSecrets = async () => ({
      sensitiveValues: [dynPassword],
      cookies: [{ name: "sid", value: dynCookie, httpOnly: true }],
    });
    page.evaluateHook = async () => ({
      ok: true,
      value: {
        [dynCookie]: `cookie=${dynCookie}`,
        leakedPwd: `pw=${dynPassword}`,
        encodedPwd: encodeURIComponent(dynPassword),
        benign: "hello world",
      },
    });

    const res = await manager.handleTabRequest({
      id: "eval-dyn",
      threadKey: "env:t-dyn",
      request: { op: "evaluate", tabRef, expression: "leak()" },
    });
    expect(res.outcome.kind).toBe("ok");
    const serialized = JSON.stringify(res.outcome);
    expect(serialized).not.toContain(dynPassword);
    expect(serialized).not.toContain(encodeURIComponent(dynPassword));
    expect(serialized).not.toContain(dynCookie);
    expect(serialized).toContain("hello world");
    await manager.shutdown();
  });
});

describe("Wave 6 P0-1: evaluateExpression timeout terminates execution via CDP", () => {
  it("invokes Runtime.terminateExecution when evaluation times out", async () => {
    const terminate = vi.fn(async () => undefined);
    const result = await evaluateExpressionWithTermination({
      evaluate: () => new Promise(() => undefined),
      terminate,
      timeoutMs: 60,
    });
    expect(result).toEqual({ ok: false, reason: "expired" });
    expect(terminate).toHaveBeenCalledTimes(1);

    const terminateOk = vi.fn(async () => undefined);
    const okResult = await evaluateExpressionWithTermination({
      evaluate: async () => "fast",
      terminate: terminateOk,
      timeoutMs: 500,
    });
    expect(okResult).toEqual({ ok: true, value: "fast" });
    expect(terminateOk).not.toHaveBeenCalled();
  });
});

describe("Wave 6 P0-1: post-BD-203 screenshotRedaction Korean labels, label/aria-labelledby/title, and Luhn card masking", () => {
  it("masks Korean sensitive fields via placeholder, title, labelTexts, and Luhn-valid card numbers in decideScreenshotFrame", () => {
    const frame: CollectedFrame = {
      fields: [
        {
          index: 0,
          type: "text",
          autocomplete: null,
          name: "f0",
          id: "f0",
          ariaLabel: null,
          placeholder: "주민등록번호 입력",
          title: null,
          labelTexts: [],
          maskedByCss: false,
          value: "900101-1234567",
        },
        {
          index: 1,
          type: "text",
          autocomplete: null,
          name: "f1",
          id: "f1",
          ariaLabel: null,
          placeholder: null,
          title: "결제비밀번호",
          labelTexts: [],
          maskedByCss: false,
          value: "123456",
        },
        {
          index: 2,
          type: "text",
          autocomplete: null,
          name: "f2",
          id: "f2",
          ariaLabel: "입력창",
          placeholder: null,
          title: null,
          labelTexts: ["SMS 인증번호"],
          maskedByCss: false,
          value: "481516",
        },
        {
          index: 3,
          type: "text",
          autocomplete: null,
          name: "f3",
          id: "f3",
          ariaLabel: null,
          placeholder: null,
          title: null,
          labelTexts: [],
          maskedByCss: false,
          value: "4111-1111-1111-1111",
        },
        {
          index: 4,
          type: "text",
          autocomplete: null,
          name: "search",
          id: "search",
          ariaLabel: "검색어",
          placeholder: "검색어를 입력하세요",
          title: "검색",
          labelTexts: ["검색"],
          maskedByCss: false,
          value: "4111-1111-1111-1112",
        },
        {
          index: 5,
          type: "text",
          autocomplete: null,
          name: "pin",
          id: "pin",
          ariaLabel: null,
          placeholder: null,
          title: null,
          labelTexts: [],
          maskedByCss: true,
          value: "0421",
        },
      ],
      texts: [
        { index: 0, text: "Card: 4111-1111-1111-1111" },
        { index: 1, text: "Order: 4111-1111-1111-1112" },
      ],
      used: 64,
      overflow: false,
    };

    const decision = decideScreenshotFrame(frame);
    expect(decision.show).toEqual([4]);
    expect(decision.mask).toEqual([0]);
    expect(isSensitiveField({ type: "text", title: "계좌번호" })).toBe(true);
    expect(isSensitiveField({ type: "text", labelTexts: ["생년월일"] })).toBe(true);
    expect(isSensitiveField({ type: "checkbox", name: "show_password", labelTexts: ["비밀번호 표시"] })).toBe(false);
  });

  it("collects <label>, label[for], closest('label'), aria-labelledby, title, and -webkit-text-security in SCREENSHOT_REDACTION_PAGE_SCRIPT", () => {
    class MockElement {
      tagName: string;
      id: string;
      attrs: Record<string, string>;
      value: string;
      type: string;
      labels: Array<{ textContent: string }>;
      closestLabel: { textContent: string } | null;
      textContent: string;
      isContentEditable = false;
      isConnected = true;
      _style: Record<string, string>;
      constructor(init: {
        tagName: string;
        id?: string;
        attrs?: Record<string, string>;
        value?: string;
        type?: string;
        labels?: Array<{ textContent: string }>;
        closestLabel?: { textContent: string } | null;
        style?: Record<string, string>;
      }) {
        this.tagName = init.tagName.toUpperCase();
        this.id = init.id ?? "";
        this.attrs = { ...(init.attrs ?? {}) };
        if (this.id && !("id" in this.attrs)) this.attrs["id"] = this.id;
        this.value = init.value ?? "";
        this.type = init.type ?? "text";
        this.labels = init.labels ?? [];
        this.closestLabel = init.closestLabel ?? null;
        this.textContent = "";
        this._style = init.style ?? {};
      }
      getAttribute(name: string) {
        return name in this.attrs ? this.attrs[name]! : null;
      }
      setAttribute(name: string, val: string) {
        this.attrs[name] = val;
      }
      removeAttribute(name: string) {
        delete this.attrs[name];
      }
      hasAttribute(name: string) {
        return name in this.attrs;
      }
      closest(sel: string) {
        return sel === "label" ? this.closestLabel : null;
      }
      getRootNode() {
        return doc;
      }
      matches() {
        return false;
      }
      querySelectorAll() {
        return [];
      }
    }
    class MockHTMLInputElement extends MockElement {}
    class MockHTMLTextAreaElement extends MockElement {}
    class MockHTMLSelectElement extends MockElement {}
    class MockHTMLElement extends MockElement {}
    class MockDocument {
      adoptedStyleSheets: unknown[] = [];
      querySelectorAll(sel: string) {
        if (sel.includes("input")) return mockFields;
        return [];
      }
      querySelector(sel: string) {
        return selectorMap[sel] ?? null;
      }
      getElementById(id: string) {
        return byIdMap[id] ?? null;
      }
      createTreeWalker() {
        return { nextNode: () => null };
      }
      addEventListener() {}
      removeEventListener() {}
    }

    const mockFields = [
      new MockHTMLInputElement({
        tagName: "input",
        id: "f-for",
        value: "900101-1234567",
      }),
      new MockHTMLInputElement({
        tagName: "input",
        id: "f-closest",
        closestLabel: { textContent: "카드번호" },
        value: "4111-1111-1111-1111",
      }),
      new MockHTMLInputElement({
        tagName: "input",
        id: "f-labelled",
        attrs: { "aria-labelledby": "lbl-otp" },
        value: "654321",
      }),
      new MockHTMLInputElement({
        tagName: "input",
        id: "f-title",
        attrs: { title: "보안코드" },
        value: "999",
      }),
      new MockHTMLInputElement({
        tagName: "input",
        id: "f-labels-prop",
        labels: [{ textContent: "간편비밀번호" }],
        value: "0421",
      }),
      new MockHTMLInputElement({
        tagName: "input",
        id: "f-css-mask",
        style: { "-webkit-text-security": "disc" },
        value: "secret-pin",
      }),
    ];

    const byIdMap: Record<string, { textContent: string }> = {
      "lbl-otp": { textContent: "인증번호 입력" },
    };
    const selectorMap: Record<string, { textContent: string }> = {
      'label[for="f-for"]': { textContent: "주민등록번호" },
    };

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
      CSS: { escape: (s: string) => s.replace(/["\\]/g, "\\$&") },
      CSSStyleSheet: class {
        cssRules = [{}, {}, {}];
        disabled = false;
        replaceSync() {}
      },
      MutationObserver: class {
        observe() {}
        disconnect() {}
        takeRecords() {
          return [];
        }
      },
      getComputedStyle: (el: MockElement) => ({
        getPropertyValue: (prop: string) => el._style[prop] ?? "",
        webkitTextSecurity: el._style["-webkit-text-security"] ?? "",
      }),
    };
    sandbox["globalThis"] = sandbox;

    const installer = NodeVm.runInNewContext(SCREENSHOT_REDACTION_PAGE_SCRIPT, sandbox) as (
      showAttr: string,
      maskAttr: string,
      key: string,
    ) => boolean;
    expect(installer("data-show", "data-mask", "testKey")).toBe(true);

    const helper = sandbox["testKey"] as { collect: (budget: number) => CollectedFrame };
    const collected = helper.collect(64 * 1024);
    expect(collected.fields).toHaveLength(6);

    const decision = decideScreenshotFrame(collected);
    expect(decision.show).toEqual([]);
  });

  it("A1-A5: handles transitions, detached shadow roots, non-flat-tree elements, and lowercase SVG metadata/descendants while failing closed on real secrets", () => {
    const appliedCss: string[] = [];
    const observerCallbacks: Array<(records: unknown[]) => void> = [];
    class MockElement {
      tagName: string;
      id = "";
      attrs: Record<string, string> = {};
      isConnected = true;
      isContentEditable = false;
      parentElement: MockElement | null = null;
      parentNode: MockElement | MockShadowRoot | null = null;
      childNodes: Array<MockElement | MockText> = [];
      _descendants: MockElement[] = [];
      _computed: Record<string, string> = {};
      _inlineStyle: Record<string, { value: string; priority: string }> = {};
      _rects: Array<unknown> = [{}];
      _transitionLocked = false;
      value = "";
      type = "text";
      style: { setProperty: (name: string, val: string, priority?: string) => void };
      constructor(tagName: string, opts?: { computed?: Record<string, string>; rects?: Array<unknown>; transitionLocked?: boolean; isConnected?: boolean }) {
        this.tagName = tagName;
        this._computed = { ...(opts?.computed ?? {}) };
        if (opts?.rects !== undefined) this._rects = opts.rects;
        if (opts?.transitionLocked !== undefined) this._transitionLocked = opts.transitionLocked;
        if (opts?.isConnected !== undefined) this.isConnected = opts.isConnected;
        this.style = {
          setProperty: (name: string, val: string, priority = "") => {
            this._inlineStyle[name] = { value: val, priority };
          },
        };
      }
      appendChild<T extends MockElement | MockText>(child: T): T {
        child.parentNode = this;
        if (child instanceof MockElement) {
          child.parentElement = this;
          this._descendants.push(child);
        }
        this.childNodes.push(child);
        return child;
      }
      getAttribute(name: string) {
        return name in this.attrs ? this.attrs[name]! : null;
      }
      setAttribute(name: string, val: string) {
        this.attrs[name] = val;
      }
      removeAttribute(name: string) {
        delete this.attrs[name];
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
      querySelectorAll(sel: string): MockElement[] {
        if (sel === "*") {
          const out: MockElement[] = [];
          const walk = (el: MockElement) => {
            for (const c of el._descendants) {
              out.push(c);
              walk(c);
            }
          };
          walk(this);
          return out;
        }
        return [];
      }
    }
    class MockHTMLElement extends MockElement {}
    class MockHTMLInputElement extends MockHTMLElement {}
    class MockHTMLTextAreaElement extends MockHTMLElement {}
    class MockHTMLSelectElement extends MockHTMLElement {}
    class MockSVGElement extends MockElement {}
    class MockText {
      nodeType = 3;
      nodeValue: string;
      parentNode: MockElement | MockShadowRoot | null = null;
      constructor(value: string) {
        this.nodeValue = value;
      }
    }
    class MockShadowRoot {
      host: MockElement;
      adoptedStyleSheets: unknown[] = [];
      elements: MockElement[] = [];
      constructor(host: MockElement) {
        this.host = host;
      }
      querySelectorAll(sel: string) {
        return queryList(this.elements, sel);
      }
      addEventListener() {}
      removeEventListener() {}
    }
    const queryList = (elements: MockElement[], sel: string): MockElement[] => {
      if (sel.includes("input")) return elements.filter((e) => ["INPUT", "TEXTAREA", "SELECT"].includes(e.tagName.toUpperCase()));
      if (sel.includes("iframe")) return elements.filter((e) => ["IFRAME", "FRAME", "OBJECT", "EMBED"].includes(e.tagName.toUpperCase()));
      const attrMatch = /^\[([^\]]+)\]$/.exec(sel);
      if (attrMatch) return elements.filter((e) => e.hasAttribute(attrMatch[1]!));
      return [];
    };
    const docElements: MockElement[] = [];
    const docTextNodes: MockText[] = [];
    class MockDocument {
      adoptedStyleSheets: unknown[] = [];
      querySelectorAll(sel: string) {
        return queryList(docElements, sel);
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
      ShadowRoot: MockShadowRoot,
      DocumentFragment: class {},
      Element: MockElement,
      HTMLElement: MockHTMLElement,
      HTMLInputElement: MockHTMLInputElement,
      HTMLTextAreaElement: MockHTMLTextAreaElement,
      HTMLSelectElement: MockHTMLSelectElement,
      SVGElement: MockSVGElement,
      Node: { TEXT_NODE: 3 },
      NodeFilter: { SHOW_TEXT: 4 },
      TextEncoder,
      CSSStyleSheet: class {
        cssRules = [{}, {}, {}];
        disabled = false;
        replaceSync(text: string) {
          appliedCss.push(text);
        }
      },
      MutationObserver: class {
        constructor(cb: (records: unknown[]) => void) {
          observerCallbacks.push(cb);
        }
        observe() {}
        disconnect() {}
        takeRecords() {
          return [];
        }
      },
      getComputedStyle: (el: MockElement) => {
        const prop = (name: string): string => {
          if (el._transitionLocked && el._inlineStyle["transition"]?.value !== "none") {
            return el._computed[name] ?? "";
          }
          if (el._inlineStyle[name]?.value === "transparent") return "rgba(0, 0, 0, 0)";
          if (el._inlineStyle[name]?.value !== undefined) return el._inlineStyle[name]!.value;
          return el._computed[name] ?? "";
        };
        return {
          get display() {
            return el._computed["display"] ?? "block";
          },
          get visibility() {
            return prop("visibility") || "visible";
          },
          get textShadow() {
            return prop("text-shadow") || "none";
          },
          get fill() {
            return prop("fill");
          },
          get stroke() {
            return prop("stroke");
          },
          getPropertyValue: (name: string) => prop(name),
          webkitTextSecurity: "",
        };
      },
    };
    sandbox["globalThis"] = sandbox;
    const installer = NodeVm.runInNewContext(SCREENSHOT_REDACTION_PAGE_SCRIPT, sandbox) as (
      showAttr: string,
      maskAttr: string,
      key: string,
    ) => boolean;
    expect(installer("data-show", "data-mask", "testKey")).toBe(true);
    // B033 zero-DOM-mutation invariant: capture mode never injects CSSStyleSheets or mutates DOM attributes/styles.
    expect(appliedCss).toHaveLength(0);

    const helper = sandbox["testKey"] as {
      addRoot: (root: unknown) => string;
      collect: (budget: number) => CollectedFrame;
      apply: (decision: { show: number[]; mask: number[]; maskAllText: boolean }) => boolean;
      verify: () => {
        ok: boolean;
        forced: number;
        failures: number;
        unshown: number;
        mutations: number;
        rects?: ReadonlyArray<{ x: number; y: number; width: number; height: number }>;
      };
    };

    // Unshown field + iframe + detached shadow root + SVG secrets (<defs><text> & <text>)
    const maskedInput = new MockHTMLInputElement("INPUT", {
      rects: [{ left: 10, top: 20, right: 110, bottom: 50 }],
    });
    const maskedIframe = new MockHTMLElement("IFRAME", {
      rects: [{ left: 200, top: 20, right: 400, bottom: 120 }],
    });
    // Detached shadow root with an unmasked input is pruned cleanly.
    const detachedHost = new MockHTMLElement("DIV", { isConnected: false });
    const detachedShadow = new MockShadowRoot(detachedHost);
    detachedShadow.elements.push(
      new MockHTMLInputElement("INPUT", { isConnected: false }),
    );
    helper.addRoot(detachedShadow);
    // Non-flat-tree element with 0 client rects contributes no visible pixels and does not fail.
    const nonFlatInput = new MockHTMLInputElement("INPUT", { computed: { display: "" }, rects: [] });
    // P0-2: <svg> containing <defs><text>secret</text></defs>, lowercase <style>, and real <text>
    const svgRoot = new MockSVGElement("svg");
    const defs = svgRoot.appendChild(new MockSVGElement("defs"));
    const defsSecretText = defs.appendChild(new MockSVGElement("text", { rects: [{ left: 5, top: 5, right: 55, bottom: 20 }] }));
    const defsSecretNode = defsSecretText.appendChild(new MockText("sk-live-defs-use-secret-1234"));
    const svgStyle = svgRoot.appendChild(new MockSVGElement("style"));
    const svgStyleText = svgStyle.appendChild(new MockText(".s{fill:red}"));
    const svgText = svgRoot.appendChild(new MockSVGElement("text", { rects: [{ left: 10, top: 80, right: 160, bottom: 100 }] }));
    const svgSecretNode = svgText.appendChild(new MockText("sk-live-secret-value-999999"));

    docElements.push(maskedInput, maskedIframe, nonFlatInput, svgRoot);
    docTextNodes.push(svgStyleText, defsSecretNode, svgSecretNode);

    const collected = helper.collect(64 * 1024);
    expect(collected.texts.map((t) => t.text)).toEqual([
      "sk-live-defs-use-secret-1234",
      "sk-live-secret-value-999999",
    ]);
    helper.apply({ show: [], mask: [0, 1], maskAllText: false });

    // MutationObserver on <style> must not mutate any attribute or style.
    observerCallbacks[0]?.([{ type: "characterData", target: svgStyleText, addedNodes: [] }]);
    expect(svgStyle.hasAttribute("data-mask")).toBe(false);
    expect(svgText.hasAttribute("data-mask")).toBe(false);
    expect(Object.keys(svgText._inlineStyle)).toHaveLength(0);
    expect(Object.keys(maskedInput._inlineStyle)).toHaveLength(0);

    const res = helper.verify();
    expect(res.ok).toBe(true);
    expect(res.failures).toBe(0);
    expect(detachedShadow.adoptedStyleSheets).toHaveLength(0);
    expect(res.rects?.length).toBeGreaterThanOrEqual(4);

    // Negative security check: unreadable/non-finite geometry on a sensitive element MUST fail closed.
    const brokenInput = new MockHTMLInputElement("INPUT", {
      rects: [{ left: Number.NaN, top: 0, right: 100, bottom: 20 }],
    });
    (brokenInput as unknown as { getBoundingClientRect: () => unknown }).getBoundingClientRect = () => ({
      left: Number.NaN,
      top: 0,
      right: 100,
      bottom: 20,
    });
    docElements.push(brokenInput);
    const failRes = helper.verify();
    expect(failRes.ok).toBe(false);
    expect(failRes.failures).toBe(1);
  });

  it("B033: contenteditable innerHTML has zero mask attributes and secret canary is masked in host PNG without DOM mutation", async () => {
    const { decodePngRgba, encodePngRgba, redactPngBuffer } = await import("../src/pngRedaction.ts");
    // Pure host PNG redaction test: 100x60 solid white PNG, redact CSS rect (10, 10, 30, 15) at DPR 2 -> (20..80)x(20..50)
    const rgba = new Uint8Array(100 * 60 * 4);
    rgba.fill(255);
    const rawPng = encodePngRgba(100, 60, rgba);
    const redactedPng = redactPngBuffer(rawPng, [{ x: 10, y: 10, width: 30, height: 15 }], {
      cssWidth: 50,
      cssHeight: 30,
      marginPx: 0,
    });
    const decoded = decodePngRgba(redactedPng);
    expect(decoded.width).toBe(100);
    expect(decoded.height).toBe(60);
    // Inside masked rect -> opaque #808080
    const insideOff = (30 * 100 + 40) * 4;
    expect([decoded.rgba[insideOff], decoded.rgba[insideOff + 1], decoded.rgba[insideOff + 2], decoded.rgba[insideOff + 3]]).toEqual([
      0x80, 0x80, 0x80, 0xff,
    ]);
    // Outside masked rect -> untouched white
    const outsideOff = (5 * 100 + 5) * 4;
    expect([decoded.rgba[outsideOff], decoded.rgba[outsideOff + 1], decoded.rgba[outsideOff + 2], decoded.rgba[outsideOff + 3]]).toEqual([
      255, 255, 255, 255,
    ]);
    // Fail-closed on corrupt PNG when rects are non-empty
    expect(() => redactPngBuffer(new Uint8Array([1, 2, 3, 4]), [{ x: 0, y: 0, width: 10, height: 10 }])).toThrow();
    // Verify [contenteditable] is NOT in FIELDS selector in SCREENSHOT_REDACTION_PAGE_SCRIPT
    expect(SCREENSHOT_REDACTION_PAGE_SCRIPT).not.toContain("[contenteditable]");
  });

  it("BR-N1: browser-helper tags subframe-navigated vs top-frame-navigated, keeps churning ad subframes opaquely masked on keepHiddenFrameIds retry, and maps transient navigation cleanly", async () => {
    const mod = await import("../src/screenshotRedaction.ts");
    const { prepareScreenshotRedaction, ScreenshotRedactionError } = mod;
    const makeFakeSession = (frames: Array<{ id: string; parentId?: string; url?: string }>) => {
      const listeners = new Map<string, Set<(params: unknown) => void>>();
      let showOwnerCount = 0;
      let nextCtx = 10;
      const send = async (method: string, params: Record<string, unknown> = {}) => {
        if (method === "Page.getFrameTree") {
          const top = frames.find((f) => !f.parentId)!;
          return {
            frameTree: {
              frame: { id: top.id, url: top.url },
              childFrames: frames
                .filter((f) => f.parentId === top.id)
                .map((f) => ({ frame: { id: f.id, parentId: f.parentId, url: f.url }, childFrames: [] })),
            },
          };
        }
        if (method === "Page.createIsolatedWorld") return { executionContextId: nextCtx++ };
        if (method === "DOM.getDocument") return { root: { backendNodeId: 1, children: [] } };
        if (method === "DOM.getFrameOwner") return { backendNodeId: 500 };
        if (method === "DOM.resolveNode") return { object: { objectId: "obj-1" } };
        if (method === "Runtime.callFunctionOn") {
          if (String(params["functionDeclaration"] ?? "").includes("showOwner")) {
            showOwnerCount += 1;
            return { result: { value: true } };
          }
          return { result: { value: "kept" } };
        }
        if (method === "Runtime.evaluate") {
          const expr = String(params["expression"] ?? "");
          if (expr.includes(".collect(")) {
            return { result: { value: { fields: [], texts: [], used: 0, overflow: false } } };
          }
          if (expr.includes(".verify(")) {
            return { result: { value: { ok: true, forced: 0, failures: 0, unshown: 0, mutations: 0 } } };
          }
          return { result: { value: true } };
        }
        return {};
      };
      return {
        session: {
          send,
          on: (event: string, fn: (p: unknown) => void) => {
            if (!listeners.has(event)) listeners.set(event, new Set());
            listeners.get(event)!.add(fn);
          },
          off: (event: string, fn: (p: unknown) => void) => listeners.get(event)?.delete(fn),
          detach: async () => undefined,
        },
        emit: (event: string, params: unknown) => {
          for (const fn of listeners.get(event) ?? []) fn(params);
        },
        showOwnerCount: () => showOwnerCount,
      };
    };

    const page = { mainFrame: () => ({}), frames: () => [{}] } as never;
    const context = { newCDPSession: async () => null } as never;
    const fakeFrames = [
      { id: "top", url: "https://www.naver.com/" },
      { id: "ad-1", parentId: "top", url: "https://siape.veta.naver.com/ad" },
    ];

    // 1. Subframe navigation tags subreason="subframe-navigated" and navigatedFrameIds=["ad-1"]
    const s1 = makeFakeSession(fakeFrames);
    const r1 = await prepareScreenshotRedaction({ page, context, mainSession: s1.session as never, token: "bh1" });
    try {
      expect(s1.showOwnerCount()).toBe(1);
      s1.emit("Page.frameNavigated", { frame: { id: "ad-1" } });
      await expect(r1.verify({ postCapture: true })).rejects.toSatisfy(
        (err: unknown) =>
          err instanceof ScreenshotRedactionError &&
          (err as { subreason?: string }).subreason === "subframe-navigated" &&
          (err as { navigatedFrameIds?: readonly string[] }).navigatedFrameIds?.includes("ad-1") === true,
      );
    } finally {
      await r1.cleanup();
    }

    // 2. Retry with keepHiddenFrameIds skips showOwner and succeeds even while ad-1 keeps navigating
    const s2 = makeFakeSession(fakeFrames);
    const r2 = await prepareScreenshotRedaction({
      page,
      context,
      mainSession: s2.session as never,
      token: "bh2",
      keepHiddenFrameIds: ["ad-1"],
    } as never);
    try {
      expect(s2.showOwnerCount()).toBe(0);
      s2.emit("Page.frameNavigated", { frame: { id: "ad-1" } });
      await expect(r2.verify({ postCapture: true })).resolves.toBeUndefined();
    } finally {
      await r2.cleanup();
    }

    // 3. Top-frame navigation always fails closed with subreason="top-frame-navigated"
    const s3 = makeFakeSession(fakeFrames);
    const r3 = await prepareScreenshotRedaction({ page, context, mainSession: s3.session as never, token: "bh3" });
    try {
      s3.emit("Page.frameNavigated", { frame: { id: "top" } });
      await expect(r3.verify({ postCapture: true })).rejects.toSatisfy(
        (err: unknown) =>
          err instanceof ScreenshotRedactionError &&
          (err as { subreason?: string }).subreason === "top-frame-navigated",
      );
    } finally {
      await r3.cleanup();
    }

    // 4. executeTabOp maps transient navigation ScreenshotRedactionError to transient_frame_navigation
    //    and runWithSubframeSettleRetry retries once after settle on subframe-navigated only.
    const { runWithSubframeSettleRetry } = mod;
    let attempts = 0;
    const retryRes = await runWithSubframeSettleRetry(
      async (keepHidden) => {
        attempts += 1;
        if (attempts === 1) {
          throw new ScreenshotRedactionError("verification-mismatch", "ad navigated", {
            subreason: "subframe-navigated",
            navigatedFrameIds: ["ad-1"],
          });
        }
        return keepHidden;
      },
      { settleDelayMs: 5 },
    );
    expect(attempts).toBe(2);
    expect(retryRes).toEqual(["ad-1"]);

    const { manager, harness } = createManager();
    const opened = await manager.handleTabRequest({
      id: "open-brn1",
      threadKey: "env:t-brn1",
      request: { op: "open", url: "https://www.naver.com/" },
    });
    const tabRef = opened.outcome.kind === "ok" ? opened.outcome.tabRef! : undefined;
    expect(tabRef).toBeDefined();
    harness.pages[0]!.screenshotPng = async () => {
      throw new ScreenshotRedactionError("verification-mismatch", "top frame navigated", {
        subreason: "top-frame-navigated",
      });
    };
    const shot = await manager.handleTabRequest({
      id: "shot-brn1",
      threadKey: "env:t-brn1",
      request: { op: "screenshot", tabRef },
    });
    expect(shot.outcome).toEqual({ kind: "refused", reason: "transient_frame_navigation" });
    await manager.shutdown();
  });
});

// Keep executeTabOp import verified for direct typecheck usage
void executeTabOp;
