// Runs the page probe of sensitiveSurface.ts on small documents, and checks the world it is sent to.
import { readFileSync } from "node:fs";
import * as vm from "node:vm";
import { describe, expect, it } from "vitest";
import cases from "../../../../packages/secret-redaction/test/fieldLabelCases.json" with { type: "json" };
import { ISOLATED_WORLD_NAME } from "../controlBar.ts";
import { parseScriptCall } from "../protocol.ts";
import {
  assertSensitiveSurfaceAllowed,
  buildSensitiveSurfaceProbeExpression,
  type SensitiveSurfaceProbe,
} from "../sensitiveSurface.ts";

interface Spec {
  readonly tag?: string;
  readonly attrs?: Record<string, string>;
  readonly label?: string;
  readonly text?: string;
  readonly security?: string;
  readonly shadow?: readonly Spec[];
  readonly frame?: readonly Spec[];
  readonly children?: readonly Spec[];
  readonly focused?: boolean;
}

type Node = Record<string, unknown> & { readonly tagName: string; readonly all: () => Node[] };

/** Just enough DOM for the probe: attributes, labels, computed style, open shadow roots, frames and the focus. */
function root(specs: readonly Spec[], host?: Node): Record<string, unknown> & { readonly all: () => Node[] } {
  const own: Record<string, unknown> & { all: () => Node[] } = { all: () => [] };
  const matches = (node: Node, selector: string) => {
    if (selector === "*") return true;
    const attribute = /^\[([\w-]+)(?:=(\w+))?\]$/u.exec(selector);
    if (attribute === null) return node.tagName === selector.toUpperCase();
    const value = (node["getAttribute"] as (name: string) => string | null)(attribute[1] ?? "");
    return value !== null && (attribute[2] === undefined || value === attribute[2]);
  };
  const query = (nodes: () => Node[]) => (selector: string) => nodes().filter((node) => selector.split(",").some((one) => matches(node, one.trim())));
  const build = (spec: Spec, parent: Node | null): Node => {
    const attrs = spec.attrs ?? {};
    const kids: Node[] = [];
    const tagName = (spec.tag ?? "input").toUpperCase();
    const node: Node = {
      nodeType: 1,
      tagName,
      id: attrs["id"] ?? "",
      type: attrs["type"] ?? "text",
      parentElement: parent,
      isContentEditable: attrs["contenteditable"] === "true",
      labels: spec.label === undefined ? [] : [{ textContent: spec.label }],
      textContent: spec.text ?? "",
      security: spec.security ?? "none",
      getAttribute: (name: string) => attrs[name] ?? null,
      getRootNode: () => own,
      ownerDocument: { defaultView: { getComputedStyle: (el: Node) => ({ getPropertyValue: () => el["security"] }) } },
      getBoundingClientRect: () => ({ left: 0, top: 0 }),
      clientLeft: 0,
      clientTop: 0,
      all: () => [node, ...kids.flatMap((kid) => kid.all())],
    };
    kids.push(...(spec.children ?? []).map((child) => build(child, node)));
    if (spec.shadow !== undefined) node["shadowRoot"] = root(spec.shadow, node);
    if (spec.frame !== undefined) node["contentDocument"] = page(spec.frame);
    if (spec.focused === true) own["activeElement"] = node;
    return node;
  };
  const top = specs.map((spec) => build(spec, null));
  own.all = () => top.flatMap((node) => node.all());
  own["host"] = host;
  own["querySelectorAll"] = query(own.all);
  own["getElementById"] = (id: string) => own.all().find((node) => node["id"] === id) ?? null;
  own["activeElement"] ??= null;
  own["elementsFromPoint"] = () => own.all().slice(0, 1);
  return own;
}

function page(specs: readonly Spec[]) {
  return Object.assign(root(specs), { title: "", location: { pathname: "/", search: "" } });
}

function probe(specs: readonly Spec[], method = "Runtime.evaluate", params?: Record<string, unknown>, bar: boolean | "claimed" = false): SensitiveSurfaceProbe {
  const document = page(specs);
  // GOAT's control bar is the first element, on top of the rest.
  const named = { __goat2OverlayHost: bar ? document.all()[0] : undefined };
  // An element of the page with that id is found by name too, through the window's prototype.
  const context = vm.createContext(Object.assign(Object.create(bar === "claimed" ? named : null), { document, URLSearchParams }, bar === "claimed" ? {} : named));
  if (bar) document["elementsFromPoint"] = () => document.all();
  return vm.runInContext(buildSensitiveSurfaceProbeExpression(method, params), context) as SensitiveSurfaceProbe;
}

describe("sensitive fields the probe finds", () => {
  it("finds no label the host's page scripts would show", () => {
    const labels = [...cases.secret, ...cases.namePart];
    for (const script of ["parts/observe_fields", "sensitive_values", "match_value_by_id"]) {
      // discipline-allow: test-source-oracle the pattern lives inside a page script that exports nothing, and must match this one
      const source = readFileSync(new URL(`../../../../packages/browser-core/src/page-scripts/${script}.js`, import.meta.url), "utf8");
      const hint = new RegExp(/var SENSITIVE_HINT = \/(.*)\/i;/u.exec(source)?.[1] ?? "$^", "i");
      expect(labels.filter((label) => probe([{ label }]).hasSecretInputs && !hint.test(label)), script).toEqual([]);
    }
    expect(labels.filter((label) => !probe([{ label }]).hasSecretInputs)).toEqual([]);
    expect(cases.plain.filter((label) => probe([{ label }]).hasSecretInputs)).toEqual([]);
  });

  it("finds Korean, Chinese and Japanese labels wherever a field carries them", () => {
    for (const label of ["비밀번호", "비밀 번호 확인", "패스워드", "패스코드", "보안코드", "인증번호", "주민등록번호", "간편 비밀번호", "암호", "密码", "パスコード"]) {
      for (const field of [{ label }, { attrs: { placeholder: label } }, { attrs: { "aria-label": label } }, { attrs: { title: label } }] as const) {
        expect(probe([field]).hasSecretInputs, label).toBe(true);
        expect(probe([{ ...field, focused: true }], "Input.insertText").targetKind, label).toBe("secret_input");
      }
    }
    const labelledBy = (text: string) => probe([{ tag: "span", attrs: { id: "l" }, text }, { attrs: { "aria-labelledby": "l" } }]);
    expect([labelledBy("비밀번호").hasSecretInputs, labelledBy("이름").hasSecretInputs]).toEqual([true, false]);
    for (const label of ["카드번호", "카드 유효기간"]) expect(probe([{ label, focused: true }], "Input.insertText").targetKind, label).toBe("payment_input");
  });

  it("finds passcode and one-time code labels", () => {
    for (const label of ["패스코드", "Passcode", "One-time code", "Enter your one time code", "one_time_code", "One-time passcode"]) {
      for (const field of [{ label }, { attrs: { placeholder: label } }, { attrs: { "aria-label": label } }] as const) {
        expect.soft(probe([field]).hasSecretInputs, label).toBe(true);
        expect.soft(probe([{ ...field, focused: true }], "Input.insertText").targetKind, label).toBe("secret_input");
      }
    }
  });

  it("finds fields drawn as dots, and leaves ordinary ones alone", () => {
    expect(probe([{ attrs: { id: "x1" }, security: "disc" }]).hasSecretInputs).toBe(true);
    expect(probe([{ tag: "div", attrs: { contenteditable: "true" }, security: "circle", focused: true }], "Input.insertText").targetKind).toBe("secret_input");
    for (const ordinary of [{ label: "이름" }, { label: "City" }, { attrs: { type: "checkbox" }, label: "비밀번호 표시" }, { attrs: { type: "submit" }, label: "패스워드 찾기" }] as const) {
      expect(probe([ordinary]).hasSecretInputs, ordinary.label).toBe(false);
    }
  });

  it("looks through open shadow roots, however deep, and through frames inside them", () => {
    const secret: Spec = { attrs: { type: "password" } };
    const nested = (depth: number): Spec => (depth === 0 ? secret : { tag: "x-host", shadow: [{ tag: "div", children: [nested(depth - 1)] }] });
    for (const depth of [1, 2, 5]) expect(probe([nested(depth)]).hasSecretInputs, String(depth)).toBe(true);
    expect(probe([{ tag: "x-host", shadow: [{ tag: "iframe", frame: [secret] }] }]).hasSecretInputs).toBe(true);
    expect(probe([{ tag: "iframe", frame: [{ tag: "x-host", shadow: [secret] }] }]).hasSecretInputs).toBe(true);
    expect(probe([{ tag: "x-host", shadow: [{ label: "City" }] }]).hasSecretInputs).toBe(false);
    expect(probe([{ tag: "select", attrs: { autocomplete: "cc-exp-month" } }]).hasSecretInputs).toBe(true);
    // Deeper than the probe follows: it cannot say there is none.
    expect(probe([{ tag: "x-host", shadow: [nested(60)] }]).hasSecretInputs).toBe(true);
  });

  it("sees the field a press lands on inside a shadow root", () => {
    const params = { type: "mousePressed", x: 5, y: 5 };
    expect(probe([{ tag: "x-host", shadow: [{ attrs: { type: "password" } }] }], "Input.dispatchMouseEvent", params).targetKind).toBe("secret_input");
    expect(probe([{ tag: "x-host", shadow: [{ tag: "button" }] }], "Input.dispatchMouseEvent", params).targetKind).toBe(null);
    expect(probe([{ tag: "div" }, { tag: "iframe" }], "Input.dispatchMouseEvent", params, true).targetKind).toBe("unverifiable_frame");
    expect(probe([{ attrs: { type: "password", id: "__goat2OverlayHost" } }], "Input.dispatchMouseEvent", params, "claimed").targetKind).toBe("secret_input");
  });
});

describe("where the probe runs", () => {
  const clean = { result: { value: { pageKind: null, targetKind: null, hasSecretInputs: false } } };
  /** A page whose top frame is `frame`; a context stops working once its document is replaced. */
  function page(frame: string) {
    const state = { frame, document: 1, sent: [] as Array<[string, Record<string, unknown>]>, onWorld: () => {} };
    const send = async (method: string, params: Record<string, unknown>) => {
      state.sent.push([method, params]);
      if (method === "Page.getFrameTree") return { frameTree: { frame: { id: state.frame } } };
      if (method === "Page.createIsolatedWorld") {
        if (params["frameId"] !== state.frame) throw new Error("No frame for given id found");
        const executionContextId = state.document;
        state.onWorld();
        return { executionContextId };
      }
      if (params["contextId"] !== state.document) throw new Error("Cannot find context with specified id");
      return clean;
    };
    const check = (frameId: string | null) => assertSensitiveSurfaceAllowed(send, "https://example.test/", "Input.insertText", undefined, frameId);
    return { state, check, methods: () => state.sent.map(([method]) => method) };
  }

  it("is the extension's own world of the frame, never the page's", async () => {
    const { state, check, methods } = page("main");
    await check("main");
    expect(methods()).toEqual(["Page.createIsolatedWorld", "Runtime.evaluate"]);
    expect(state.sent[0]?.[1]).toMatchObject({ frameId: "main", worldName: ISOLATED_WORLD_NAME });
    expect(state.sent[1]?.[1]["contextId"]).toBe(1);
  });

  it("follows the page to another frame or document", async () => {
    for (const known of [null, "", "old"]) {
      const { state, check } = page("main");
      await check(known);
      expect(state.sent.at(-1)?.[1]["contextId"]).toBe(1);
    }
    const { state, check } = page("main");
    state.onWorld = () => {
      state.document = 2;
    };
    await check("main");
    expect(state.sent.at(-1)?.[1]["contextId"]).toBe(2);
  });

  it("lets the host's reading scripts through, and no other command that names an effect", async () => {
    const send = async () => Promise.reject(new Error("probed"));
    const check = (method: string, effect: unknown) => assertSensitiveSurfaceAllowed(send, "https://shop.test/checkout", method, {}, "main", parseScriptCall(method, { effect }).effect);
    for (const effect of ["read", "observe", "hit_test"]) {
      await check("Runtime.callFunctionOn", effect);
      for (const method of ["Input.insertText", "Runtime.evaluate", "DOM.setAttributeValue"]) await expect(check(method, effect), method).rejects.toMatchObject({ code: "sensitive_surface" });
    }
    for (const effect of [undefined, "act", "write"]) await expect(check("Runtime.callFunctionOn", effect)).rejects.toMatchObject({ code: "sensitive_surface" });
  });

  it("protects unrelated secrets during scripts and live views", async () => {
    const send = (hasSecretInputs: boolean) => async (method: string) => (method === "Page.createIsolatedWorld" ? { executionContextId: 1 } : { result: { value: { pageKind: null, targetKind: null, hasSecretInputs } } });
    const start = (hasSecretInputs: boolean) => assertSensitiveSurfaceAllowed(send(hasSecretInputs), "https://example.test/login", "Page.startScreencast", {}, "main");
    await expect(start(false)).resolves.toBeUndefined();
    await expect(start(true)).rejects.toMatchObject({ code: "sensitive_surface" });
    const evaluate = (expression: string) => assertSensitiveSurfaceAllowed(send(true), "https://example.test/login", "Runtime.evaluate", { expression }, "main");
    await expect(evaluate("1+1")).resolves.toBeUndefined();
    for (const code of ["document.title", "1+1;submit()", "1 + field.value", "1/*x*/+1"]) {
      await expect(evaluate(code)).rejects.toMatchObject({ code: "sensitive_surface", nothingSent: true });
    }
  });

  it("refuses with nothing sent when there is no such world", async () => {
    const send = async (method: string) => (method === "Page.getFrameTree" ? { frameTree: { frame: { id: "main" } } } : clean);
    await expect(assertSensitiveSurfaceAllowed(send, "https://example.test/", "Input.insertText", undefined, "main")).rejects.toMatchObject({
      code: "sensitive_surface",
      nothingSent: true,
    });
  });
});
