import * as NodeVm from "node:vm";
import { describe, expect, it } from "vitest";
import { DOM_OBSERVE_SCRIPT } from "../src/domScripts.ts";

interface MockElementInit {
  readonly tagName: string;
  readonly attrs?: Record<string, string>;
  readonly value?: string;
  readonly checked?: boolean;
  readonly textContent?: string;
  readonly isContentEditable?: boolean;
  readonly style?: Record<string, string>;
  readonly labels?: ReadonlyArray<{ readonly textContent: string }>;
  readonly closestLabel?: { readonly textContent: string } | null;
}

function runDomObserve(
  elementsInit: ReadonlyArray<MockElementInit>,
  byIdMap: Record<string, { readonly textContent: string }> = {},
  selectorMap: Record<string, { readonly textContent: string }> = {},
  opts: Record<string, unknown> = { maxElements: 200 },
) {
  const nodes = elementsInit.map((init) => {
    const attrs = init.attrs ?? {};
    const styleMap = init.style ?? {};
    const el = {
      nodeType: 1,
      tagName: init.tagName.toUpperCase(),
      isConnected: true,
      isContentEditable: init.isContentEditable ?? false,
      value: init.value ?? "",
      checked: init.checked ?? false,
      disabled: attrs["disabled"] !== undefined,
      required: attrs["required"] !== undefined,
      tabIndex: -1,
      childNodes: init.textContent ? [{ nodeType: 3, nodeValue: init.textContent }] : [],
      textContent: init.textContent ?? "",
      parentElement: null as unknown,
      labels: init.labels ?? [],
      getAttribute(name: string) {
        return name in attrs ? attrs[name]! : null;
      },
      hasAttribute(name: string) {
        return name in attrs;
      },
      closest(sel: string) {
        if (sel === "label") return init.closestLabel ?? null;
        return null;
      },
      getBoundingClientRect() {
        return { left: 10, top: 10, right: 210, bottom: 40, width: 200, height: 30 };
      },
      _style: {
        display: styleMap["display"] ?? "block",
        visibility: styleMap["visibility"] ?? "visible",
        opacity: styleMap["opacity"] ?? "1",
        cursor: styleMap["cursor"] ?? "auto",
        webkitTextSecurity: styleMap["-webkit-text-security"] ?? styleMap["webkitTextSecurity"] ?? "",
        getPropertyValue(prop: string) {
          return styleMap[prop] ?? "";
        },
      },
    };
    return el;
  });

  const body = {
    nodeType: 1,
    tagName: "BODY",
    isConnected: true,
    isContentEditable: false,
    tabIndex: -1,
    childNodes: [],
    textContent: "",
    parentElement: null,
    getAttribute: () => null,
    hasAttribute: () => false,
    closest: () => null,
    getBoundingClientRect: () => ({ left: 0, top: 0, right: 1280, bottom: 720, width: 1280, height: 720 }),
    _style: {
      display: "block",
      visibility: "visible",
      opacity: "1",
      cursor: "auto",
      webkitTextSecurity: "",
      getPropertyValue: () => "",
    },
  };
  for (const node of nodes) node.parentElement = body;

  const walkOrder = [...nodes];
  let walkIdx = 0;

  const documentObj = {
    title: "Korean Form Test",
    body,
    documentElement: body,
    activeElement: null,
    getElementById(id: string) {
      return byIdMap[id] ?? null;
    },
    querySelector(sel: string) {
      return selectorMap[sel] ?? null;
    },
    createTreeWalker() {
      return {
        nextNode() {
          if (walkIdx >= walkOrder.length) return null;
          const next = walkOrder[walkIdx];
          walkIdx += 1;
          return next;
        },
      };
    },
  };

  const windowObj = {
    innerWidth: 1280,
    innerHeight: 720,
    getComputedStyle(el: { _style: unknown }) {
      return el._style;
    },
  };

  const sandbox = {
    window: windowObj,
    document: documentObj,
    location: { href: "https://shop.example.kr/pay" },
    NodeFilter: { SHOW_ELEMENT: 1 },
    CSS: { escape: (s: string) => s.replace(/["\\]/g, "\\$&") },
    globalThis: {} as Record<string, unknown>,
  };
  sandbox.globalThis = sandbox;

  const fn = NodeVm.runInNewContext(DOM_OBSERVE_SCRIPT, sandbox) as (opts: { maxElements: number }) => {
    readonly elements: ReadonlyArray<{
      readonly name?: string;
      readonly sensitive?: boolean;
      readonly field?: { readonly kind: string; readonly filled: boolean };
    }>;
  };
  return fn(opts as { maxElements: number });
}

describe("BD-203: DOM_OBSERVE_SCRIPT Korean sensitive fields, CSS masking, label/aria-labelledby, Luhn, and checkbox/radio exclusion", () => {
  it("classifies Korean sensitive labels across placeholder, aria-label, <label>, and aria-labelledby", () => {
    const koreanTerms = [
      "비밀번호",
      "패스워드",
      "암호",
      "인증번호",
      "보안문자",
      "보안코드",
      "주민등록번호",
      "주민번호",
      "카드번호",
      "유효기간",
      "간편비밀번호",
      "결제비밀번호",
      "계좌번호",
      "생년월일",
    ];
    const result = runDomObserve(
      [
        ...koreanTerms.map((term, idx) => ({
          tagName: "input",
          attrs: { type: "text", id: `ko-${idx}`, placeholder: `${term} 입력` },
          value: "secret-val",
        })),
        {
          tagName: "input",
          attrs: { type: "text", id: "by-label" },
          labels: [{ textContent: "결제 비밀번호" }],
          value: "123456",
        },
        {
          tagName: "input",
          attrs: { type: "text", id: "by-aria-labelledby", "aria-labelledby": "lbl-otp" },
          value: "654321",
        },
        {
          tagName: "input",
          attrs: { type: "text", id: "by-for-label" },
          value: "990101",
        },
        {
          tagName: "input",
          attrs: { type: "text", id: "by-parent-label" },
          closestLabel: { textContent: "계좌번호" },
          value: "110-123-456789",
        },
      ],
      { "lbl-otp": { textContent: "SMS 인증번호" } },
      { 'label[for="by-for-label"]': { textContent: "생년월일 6자리" } },
    );

    expect(result.elements.length).toBe(koreanTerms.length + 4);
    for (const el of result.elements) {
      expect(el.sensitive).toBe(true);
      expect(el.name).toBeUndefined();
    }
  });

  it("detects language-agnostic CSS -webkit-text-security !== none (custom PIN/keypad fields)", () => {
    const result = runDomObserve([
      {
        tagName: "input",
        attrs: { type: "text", id: "keypad-pin" },
        style: { "-webkit-text-security": "disc" },
        value: "0421",
      },
      {
        tagName: "input",
        attrs: { type: "text", id: "keypad-circle" },
        style: { webkitTextSecurity: "circle" },
        value: "9988",
      },
      {
        tagName: "input",
        attrs: { type: "text", id: "normal-search", placeholder: "검색어" },
        style: { "-webkit-text-security": "none" },
        value: "경복궁",
      },
    ]);

    expect(result.elements[0]?.sensitive).toBe(true);
    expect(result.elements[1]?.sensitive).toBe(true);
    expect(result.elements[2]?.sensitive).toBeUndefined();
    expect(result.elements[2]?.name).toBe("검색어");
  });

  it("detects Luhn-valid payment card numbers in unlabeled text/contenteditable fields (Stage 4) without flagging non-Luhn numbers", () => {
    const result = runDomObserve([
      {
        tagName: "input",
        attrs: { type: "text", id: "unlabeled-card" },
        value: "4111-1111-1111-1111",
      },
      {
        tagName: "div",
        attrs: { id: "editable-card" },
        isContentEditable: true,
        textContent: "5555 5555 5555 4444",
      },
      {
        tagName: "input",
        attrs: { type: "text", id: "order-number", placeholder: "주문번호" },
        value: "4111-1111-1111-1112", // fails Luhn
      },
    ]);

    expect(result.elements[0]?.sensitive).toBe(true);
    expect(result.elements[1]?.sensitive).toBe(true);
    expect(result.elements[2]?.sensitive).toBeUndefined();
  });

  it("BD-216 guard: explicitly excludes checkbox, radio, button, submit, reset, image, range, color, file from sensitive classification", () => {
    const result = runDomObserve([
      {
        tagName: "input",
        attrs: { type: "checkbox", name: "show_password", "aria-label": "비밀번호 표시" },
        value: "on",
        checked: true,
      },
      {
        tagName: "input",
        attrs: { type: "radio", name: "auth_method", "aria-label": "간편비밀번호" },
        value: "on",
      },
      {
        tagName: "input",
        attrs: { type: "range", name: "pin_slider", "aria-label": "보안코드 강도" },
        value: "5",
      },
      {
        tagName: "input",
        attrs: { type: "file", name: "password_cert", "aria-label": "인증번호 파일" },
        value: "",
      },
    ]);

    expect(result.elements.length).toBe(4);
    for (const el of result.elements) {
      expect(el.sensitive).toBeUndefined();
    }
  });

  it("R2 P1: generic aria-label NEVER masks sensitive <label for>, enclosing <label>, el.labels, or aria-labelledby", () => {
    const result = runDomObserve(
      [
        {
          tagName: "input",
          attrs: { type: "text", id: "pw-for", "aria-label": "입력창" },
          value: "hunter2",
        },
        {
          tagName: "input",
          attrs: { type: "text", id: "otp-wrap", "aria-label": "입력" },
          closestLabel: { textContent: "인증번호" },
          value: "481516",
        },
        {
          tagName: "input",
          attrs: { type: "text", id: "pin-aria", "aria-label": "입력창", "aria-labelledby": "lbl-pin" },
          value: "0421",
        },
        {
          tagName: "input",
          attrs: { type: "text", id: "card-el-labels", "aria-label": "필드" },
          labels: [{ textContent: "카드번호" }],
          value: "9999-9999",
        },
      ],
      { "lbl-pin": { textContent: "간편비밀번호" } },
      { 'label[for="pw-for"]': { textContent: "비밀번호" } },
    );

    expect(result.elements.length).toBe(4);
    for (const el of result.elements) {
      expect(el.sensitive).toBe(true);
      expect(el.name).toBeUndefined();
    }
  });
});

describe("observe({ query }): filtered inside the page", () => {
  const page = [
    { tagName: "button", textContent: "Sign in" },
    { tagName: "button", textContent: "Sign up" },
    { tagName: "a", attrs: { href: "/help" }, textContent: "Sign in help" },
    { tagName: "p", textContent: "Welcome back" },
    { tagName: "input", attrs: { type: "password", placeholder: "Sign in password" }, value: "pw-123" },
  ];
  it("keeps only elements matching every given field, case-insensitively", () => {
    const names = (opts: Record<string, unknown>) => runDomObserve(page, {}, {}, opts).elements.map((e) => e.name ?? null);
    expect(names({ maxElements: 200 })).toHaveLength(5);
    expect(names({ maxElements: 200, query: { text: "sign IN" } })).toEqual(["Sign in", "Sign in help"]);
    expect(names({ maxElements: 200, query: { role: "button", text: "sign" } })).toEqual(["Sign in", "Sign up"]);
    expect(names({ maxElements: 200, query: { name: "welcome" } })).toEqual([]);
    expect(runDomObserve(page, {}, {}, { maxElements: 200, query: { text: "welcome" } }).elements).toHaveLength(1);
  });
  it("never matches a sensitive field by its withheld name, and caps only matching elements", () => {
    const sensitive = runDomObserve(page, {}, {}, { maxElements: 200, query: { text: "password" } });
    expect(sensitive.elements).toEqual([]);
    const capped = runDomObserve(page, {}, {}, { maxElements: 1, query: { role: "button" } }) as unknown as { elements: unknown[]; omittedCap: number };
    expect(capped.elements).toHaveLength(1);
    expect(capped.omittedCap).toBe(1);
  });
});

