// discipline-allow: test-bloat-ratio covers page-scripts/challenge_probe.js and page-scripts/page_wait.js across directories
import { readdirSync, readFileSync } from "node:fs";
import { describe, expect, it, vi } from "vitest";

import {
  DOM_SETTLE_FUNCTION,
  FIXED_PASSWORD_MASK,
  PAGE_SCRIPT_FILES,
  PASSWORD_VALUE_MASK,
  maskPasswordBullets,
  omitEditableDerivedAxNames,
  redactAxTreePasswords,
} from "../index.ts";

describe("@goat2/browser-core", () => {
  it("catalogs every page script file once, each script under its file's name", () => {
    const files = readdirSync(new URL("../page-scripts", import.meta.url), { recursive: true }).map(String).filter((file) => file.endsWith(".js"));
    expect([...new Set(Object.values(PAGE_SCRIPT_FILES).flat())].sort()).toEqual(files.map((file) => file.replaceAll("\\", "/")).sort());
    for (const [id, own] of Object.entries(PAGE_SCRIPT_FILES)) expect(own.at(-1)).toBe(id + ".js");
  });

  it.each([
    ["Electron", DOM_SETTLE_FUNCTION],
    // discipline-allow: test-source-oracle runs the page script itself, which only exists as a file
    ["direct engine", readFileSync(new URL("../page-scripts/dom_settle.js", import.meta.url), "utf8")],
  ])("%s settles a hidden page from its quiet time alone, because it draws no frames", async (_engine, script) => {
    let frames = 0;
    let watching = false;
    class Observer {
      observe() { watching = true; }
      disconnect() { watching = false; }
      takeRecords() { return []; }
    }
    const settle = (visibilityState: string) => {
      const page = { readyState: "complete", visibilityState, nodeType: 9, createTreeWalker: () => ({ nextNode: () => null }) };
      const build = new Function("document", "MutationObserver", "requestAnimationFrame", "cancelAnimationFrame", `return ${script};`);
      return build(page, Observer, () => (frames += 1), () => undefined)({ quietMs: 20, noisyCeilingMs: 600, timeoutMs: 1_500 }) as Promise<unknown>;
    };
    expect(await settle("hidden")).toEqual({ status: "settled", mutations: 0 });
    expect(frames).toBe(0);
    // A visible page asks for a frame, and one that never comes does not hold the answer back.
    expect(await settle("visible")).toEqual({ status: "settled", mutations: 0 });
    expect(frames).toBe(1);
    expect(watching).toBe(false);
  });

  it.each([
    ["Electron", DOM_SETTLE_FUNCTION],
    // discipline-allow: test-source-oracle runs the page script itself, which only exists as a file
    ["direct engine", readFileSync(new URL("../page-scripts/dom_settle.js", import.meta.url), "utf8")],
  ])("%s watches same-origin iframe contentDocument trees and ignores cross-origin iframes", async (_engine, script) => {
    const observed: unknown[] = [];
    const callbacks: Array<(records: readonly { addedNodes: readonly unknown[] }[]) => void> = [];
    class Observer {
      constructor(cb: (records: readonly { addedNodes: readonly unknown[] }[]) => void) { callbacks.push(cb); }
      observe(target: unknown) { observed.push(target); }
      disconnect() {}
      takeRecords() { return []; }
    }
    const loads = new Set<() => void>();
    const makeDoc = () => ({ nodeType: 9, readyState: "complete", defaultView: { origin: "https://app.example" }, documentElement: { nodeType: 1 }, createTreeWalker: () => ({ nextNode: () => null }) });
    const innerDoc = makeDoc();
    const sameOriginIframe = { nodeType: 1, tagName: "IFRAME", contentDocument: innerDoc, addEventListener: (_e: string, fn: () => void) => { loads.add(fn); }, removeEventListener: (_e: string, fn: () => void) => { loads.delete(fn); } };
    const crossOriginIframe = { nodeType: 1, tagName: "IFRAME", get contentDocument(): never { throw new Error("SecurityError"); } };
    const nodes = [sameOriginIframe, crossOriginIframe];
    const page = { readyState: "complete", visibilityState: "hidden", nodeType: 9, createTreeWalker: () => { let i = 0; return { nextNode: () => nodes[i++] ?? null }; } };
    const run = new Function("window", "document", "MutationObserver", "requestAnimationFrame", "cancelAnimationFrame", `return ${script};`)({ origin: "https://app.example" }, page, Observer, () => 1, () => undefined)({ quietMs: 25, noisyCeilingMs: 400, timeoutMs: 1_000 }) as Promise<unknown>;
    expect(observed).toEqual([page, innerDoc]);
    for (const cb of callbacks) cb([{ addedNodes: [] }]);
    sameOriginIframe.contentDocument = makeDoc();
    for (const fn of loads) fn();
    expect(observed).toContain(sameOriginIframe.contentDocument);
    expect(await run).toEqual({ status: "settled", mutations: 2 });
    expect(loads.size).toBe(0);
  });

  it("applies fixed 8-character password bullet masking across AX trees", () => {
    expect(FIXED_PASSWORD_MASK.length).toBe(8);
    expect(maskPasswordBullets("••")).toBe(FIXED_PASSWORD_MASK);
    expect(maskPasswordBullets("•••")).toBe(FIXED_PASSWORD_MASK);
    expect(maskPasswordBullets("\u25CF".repeat(20))).toBe(FIXED_PASSWORD_MASK);
    // Single bullets in ordinary page text must not be corrupted.
    expect(maskPasswordBullets("Home • Docs")).toBe("Home • Docs");
    expect(maskPasswordBullets("3 min read • Dec 11")).toBe("3 min read • Dec 11");
    expect(maskPasswordBullets("● Live")).toBe("● Live");
    // Part 4-2 2.7: every run, mixed glyphs included, becomes the same eight bullets wherever it sits.
    expect(PASSWORD_VALUE_MASK).toBe("\u2022".repeat(8));
    expect(FIXED_PASSWORD_MASK).toBe(PASSWORD_VALUE_MASK);
    expect(maskPasswordBullets("\u2022\u25CF\u25E6\u25A0\u2219")).toBe(PASSWORD_VALUE_MASK);
    expect(maskPasswordBullets(`a${"\u2022".repeat(3)}b${"\u25CF".repeat(30)}c • d`)).toBe(
      `a${PASSWORD_VALUE_MASK}b${PASSWORD_VALUE_MASK}c • d`,
    );
    expect(maskPasswordBullets("\u2022".repeat(100_000))).toBe(PASSWORD_VALUE_MASK);

    const ax = {
      nodes: [
        {
          nodeId: "1",
          value: { type: "string", value: "\u25CF".repeat(14) },
          properties: [{ name: "protected", value: { value: true } }],
        },
        {
          nodeId: "2",
          value: { type: "string", value: "top-secret-pw" },
          properties: [{ name: "protected", value: { value: true } }],
        },
        {
          nodeId: "3",
          value: { type: "string", value: "•" },
          properties: [{ name: "protected", value: { value: true } }],
        },
        {
          nodeId: "4",
          name: { type: "string", value: "Home • Docs" },
          properties: [],
        },
      ],
    };
    redactAxTreePasswords(ax);
    expect(ax.nodes[0]?.value?.value).toBe(FIXED_PASSWORD_MASK);
    expect(ax.nodes[1]?.value?.value).toBe(FIXED_PASSWORD_MASK);
    expect(ax.nodes[2]?.value?.value).toBe(FIXED_PASSWORD_MASK);
    expect(ax.nodes[3]?.name?.value).toBe("Home • Docs");
  });

  it("masks every glyph Chromium uses for hidden passwords, in every AX payload shape", () => {
    // U+2219 matches the desktop observation (ObservationDraftBuilder MASK_GLYPH_RUN).
    for (const glyph of ["\u2022", "\u2219", "\u25A0", "\u25CF", "\u25E6"]) {
      for (const length of [2, 7, 9, 31]) {
        expect(maskPasswordBullets(glyph.repeat(length)), `${glyph} x${length}`).toBe(FIXED_PASSWORD_MASK);
      }
    }
    expect(maskPasswordBullets("a \u2219 b")).toBe("a \u2219 b");
    // Accessibility.getRootAXNode answers { node }, not { nodes }.
    const root = {
      node: {
        nodeId: "1",
        name: { type: "computedString", value: "\u2219".repeat(11) },
        value: { type: "string", value: "hunter2" },
        properties: [{ name: "protected", value: { value: true } }],
      },
    };
    redactAxTreePasswords(root);
    expect(root.node.value.value).toBe(FIXED_PASSWORD_MASK);
    expect(root.node.name.value).toBe(FIXED_PASSWORD_MASK);
    // A protected field holding a one-character password: every glyph run on it becomes the mask.
    const one = {
      nodes: [
        {
          nodeId: "7",
          name: { type: "computedString", value: "\u2022" },
          description: { type: "computedString", value: "Password \u25CF" },
          value: { type: "string", value: "\u2022" },
          properties: [
            { name: "protected", value: { value: true } },
            { name: "valuetext", value: { value: "\u2022" } },
          ],
        },
        { nodeId: "8", name: { type: "computedString", value: "Home \u2022 Docs" }, properties: [] },
      ],
    };
    redactAxTreePasswords(one);
    expect(one.nodes[0]?.name?.value).toBe(FIXED_PASSWORD_MASK);
    expect(one.nodes[0]?.description?.value).toBe(`Password ${FIXED_PASSWORD_MASK}`);
    expect(one.nodes[0]?.properties?.[1]?.value?.value).toBe(FIXED_PASSWORD_MASK);
    expect(one.nodes[1]?.name?.value).toBe("Home \u2022 Docs");
  });

  it("returns a redacted copy of a frozen AX payload without throwing or touching the original", () => {
    const deepFreeze = <T>(value: T): T => {
      if (value && typeof value === "object") {
        for (const child of Object.values(value)) deepFreeze(child);
        Object.freeze(value);
      }
      return value;
    };
    const ax = deepFreeze({
      nodes: [
        {
          nodeId: "1",
          value: { type: "string", value: "\u25CF".repeat(5) },
          properties: [
            { name: "roleDescription", value: { value: "Password field" } },
            { name: "valuetext", value: { value: "\u2022" } },
          ],
        },
        { nodeId: "2", name: { type: "computedString", value: "Home \u2022 Docs" }, properties: [] },
      ],
      node: { nodeId: "3", name: { type: "computedString", value: "\u2022\u2022\u2022" } },
    });
    const out = redactAxTreePasswords(ax);
    expect(out).not.toBe(ax);
    expect(out.nodes[0]?.value?.value).toBe(FIXED_PASSWORD_MASK);
    expect(out.nodes[0]?.properties?.[1]?.value?.value).toBe(FIXED_PASSWORD_MASK);
    // Untouched nodes are shared, never cloned.
    expect(out.nodes[1]).toBe(ax.nodes[1]);
    expect(out.node.name?.value).toBe(FIXED_PASSWORD_MASK);
    expect(ax.nodes[0]?.value?.value).toBe("\u25CF".repeat(5));
    expect(ax.node.name?.value).toBe("\u2022\u2022\u2022");

    // A mutable payload is still masked in place and returned as the same object.
    const mutable = { nodes: [{ value: { value: "\u2022\u2022" }, properties: [] }] };
    expect(redactAxTreePasswords(mutable)).toBe(mutable);
    expect(mutable.nodes[0]?.value?.value).toBe(FIXED_PASSWORD_MASK);
  });
});

describe("omitEditableDerivedAxNames", () => {
  const node = (id: number, role: string, childIds: readonly number[] = [], extra: object = {}) =>
    ({ nodeId: String(id), backendDOMNodeId: id, role: { value: role }, childIds: childIds.map(String), ...extra });
  const named = (value: string, source: object) => ({ name: { value, sources: [{ value: { value }, ...source }] } });
  const labelledBy = (value: string, ...ids: number[]) =>
    named(value, { type: "relatedElement", attributeValue: { relatedNodes: ids.map((backendDOMNodeId) => ({ backendDOMNodeId })) } });
  const text = (id: number, value: string) => node(id, "StaticText", [], { name: { value } });
  const result = (...args: Parameters<typeof omitEditableDerivedAxNames>) =>
    Object.fromEntries(omitEditableDerivedAxNames(...args).map((each) => [each.backendDOMNodeId, [each.role?.value, each.name?.value ?? ""]]));

  it("drops names built from a field in another part of the tree, and keeps the others", () => {
    const seen = result([
      node(1, "generic", [2]),
      node(2, "textbox", [], { value: { value: "secret" } }),
      node(3, "button", [], labelledBy("Code secret", 1)),
      node(4, "group", [], labelledBy("Code secret", 3)),
      node(5, "button", [2], named("Send secret", { type: "contents" })),
      node(6, "button", [], labelledBy("secret", 99)),
      node(7, "button", [], labelledBy("secret")),
      node(8, "generic", [9]),
      text(9, "Go"),
      node(10, "button", [], labelledBy("Go", 8)),
      node(11, "button", [2], named("Save", { type: "attribute" })),
      node(12, "link", [], labelledBy("dots", 13)),
      text(13, "dots"),
      node(14, "button", [15, 9], named("Close Go", { type: "contents" })),
      node(15, "image", [], named("Close", { type: "relatedElement", nativeSource: "title" })),
      node(16, "button", [], labelledBy("inner", 17)),
      node(17, "textbox", [18]), node(18, "none", [19], { ignored: true }), text(19, "inner"),
      node(20, "button", [], labelledBy("inner", 18)),
      node(21, "none", [22], { ignored: true }), node(22, "none", [], { ignored: true }), node(23, "button", [], labelledBy("hidden", 22)),
    ], (each) => each.backendDOMNodeId === 13 || each.backendDOMNodeId === 21);
    for (const id of [3, 4, 5, 6, 7, 12, 16, 20, 23]) expect(seen[id]?.[1], String(id)).toBe("");
    expect([10, 11, 14, 15].map((id) => seen[id]?.[1])).toEqual(["Go", "Save", "Close Go", "Close"]);
  });

  it("keeps the name from a label that holds fields only when the text around them is all the name holds", () => {
    const wrapped = (value: string, more = false) => result([
      node(1, "LabelText", more ? [2, 3, 4] : [2, 3]),
      text(2, "Email"),
      node(3, "textbox", [], named(value, { type: "relatedElement", nativeSource: "labelwrapped", nativeSourceValue: { relatedNodes: [{ backendDOMNodeId: 1 }] } })),
      node(4, "textbox"),
    ])[3];
    expect([wrapped("Email"), wrapped("Email secret"), wrapped("Email", true), wrapped("Email secret", true)].map((each) => each?.[1])).toEqual(["Email", "", "Email", ""]);
  });

  it("calls the outermost rich editor a textbox", () => {
    const editable = (value: unknown) => ({ properties: [{ name: "editable", value: { value } }] });
    const seen = result([
      node(1, "generic", [2], editable("richtext")), node(2, "generic", [3], { ignored: true }), node(3, "generic", [], editable("richtext")),
      node(4, "generic", [], editable(true)), node(5, "heading", [], editable("richtext")), node(6, "generic"),
    ]);
    expect([1, 2, 3, 4, 5, 6].map((id) => seen[id]?.[0])).toEqual(["textbox", "generic", "generic", "textbox", "heading", "generic"]);
  });

  it("tracks filled inputs across frames and password->text reveals for 60s then disarms while keeping the WeakSet", () => {
    // discipline-allow: test-source-oracle runs the page script itself, which only exists as a file
    const watcherSrc = readFileSync(new URL("../page-scripts/filled_input_watcher.js", import.meta.url), "utf8");
    // discipline-allow: test-source-oracle runs the page script itself, which only exists as a file
    const sweepSrc = readFileSync(new URL("../page-scripts/sensitive_values.js", import.meta.url), "utf8");
    vi.useFakeTimers();
    try {
      vi.setSystemTime(new Date("2027-01-01T00:00:00Z"));
      class Obs {
        root: Doc | null = null; cb: (r: unknown[]) => void;
        constructor(cb: (r: unknown[]) => void) { this.cb = cb; }
        observe(r: Doc) { this.root = r; r.obs.add(this); } disconnect() { this.root?.obs.delete(this); }
      }
      class Doc {
        nodeType = 9; defaultView = { MutationObserver: Obs }; els: El[] = []; ls = new Map<string, Set<(e: { target: El }) => void>>(); obs = new Set<Obs>();
        addEventListener(t: string, f: (e: { target: El }) => void) { (this.ls.get(t) ?? this.ls.set(t, new Set()).get(t)!).add(f); }
        removeEventListener(t: string, f: (e: { target: El }) => void) { this.ls.get(t)?.delete(f); }
        querySelectorAll(s: string) { return s === "*" ? this.els : this.els.filter((e) => e.tagName === "INPUT"); }
      }
      class El {
        nodeType = 1; contentDocument: Doc | null = null; ownerDocument: Doc; tagName: string; attrs: Record<string, string>; value: string;
        constructor(ownerDocument: Doc, tagName: string, attrs: Record<string, string> = {}, value = "") { this.ownerDocument = ownerDocument; this.tagName = tagName; this.attrs = attrs; this.value = value; }
        getAttribute(k: string) { return this.attrs[k] ?? null; } getRootNode() { return this.ownerDocument; } get type() { return this.attrs.type ?? "text"; }
        set type(next: string) { const oldValue = this.attrs.type ?? ""; this.attrs.type = next; for (const o of this.ownerDocument.obs) o.cb([{ type: "attributes", target: this, attributeName: "type", oldValue }]); }
      }
      const top = new Doc(), frame = new Doc(), iframe = new El(top, "IFRAME");
      const pw = new El(top, "INPUT", { type: "password" }, "TopSecretPass!"), plain = new El(top, "INPUT", { type: "text" }, "482913"), frameField = new El(frame, "INPUT", { type: "text" }, "FrameSecret99");
      iframe.contentDocument = frame; frame.els.push(frameField); top.els.push(pw, plain, iframe);
      const w = new Function("document", "MutationObserver", "setTimeout", "clearTimeout", `return ${watcherSrc};`)(top, Obs, setTimeout, clearTimeout);
      expect([w.DEFAULT_WINDOW_MS, w.arm(pw, 60000)]).toEqual([60000, true]); pw.type = "text";
      for (const f of [...(frame.ls.get("input") ?? [])]) f({ target: frameField });
      const swept = new Function("document", `return (${sweepSrc})();`)(top) as { values: string[]; complete: boolean };
      expect(swept.complete).toBe(true); expect(swept.values).toEqual(expect.arrayContaining(["TopSecretPass!", "FrameSecret99"])); expect(swept.values).not.toContain("482913");
      vi.advanceTimersByTime(60005);
      for (const f of [...(top.ls.get("input") ?? [])]) f({ target: plain });
      expect([w.isActive(), top.obs.size + frame.obs.size + (top.ls.get("input")?.size ?? 0) + (frame.ls.get("input")?.size ?? 0), w.isFilledSecret(pw), w.isFilledSecret(frameField), w.isFilledSecret(plain)]).toEqual([false, 0, true, true, false]);
    } finally { vi.useRealTimers(); delete (globalThis as Record<string, unknown>).__goat2_filled_input_watcher__; }
  });
});

describe("challenge_probe detect-only signatures", () => {
  // discipline-allow: test-source-oracle executes the standalone page script directly against synthetic DOM fixtures
  const CHALLENGE_PROBE = readFileSync(new URL("../page-scripts/challenge_probe.js", import.meta.url), "utf8").trim();

  type Spec = { tag: string; id?: string; cls?: string[]; attrs?: Record<string, string>; value?: string; visible?: boolean; w?: number; h?: number; children?: Spec[] };
  interface NodeLike {
    nodeType: 1; tagName: string; id: string; classes: readonly string[]; attrs: Record<string, string>; value: string; src: string;
    visible: boolean; rect: { width: number; height: number; right: number; bottom: number }; parentElement: NodeLike | null;
    children: NodeLike[]; ownerDocument: DocLike; baseURI: string; isConnected: boolean;
    checkVisibility(): boolean; getBoundingClientRect(): { width: number; height: number; right: number; bottom: number };
    getRootNode(): DocLike; getAttribute(name: string): string | null; querySelector(s: string): NodeLike | null; querySelectorAll(s: string): NodeLike[];
  }
  interface DocLike {
    nodeType: 9; baseURI: string; defaultView: { scrollX: number; scrollY: number }; children: NodeLike[];
    createTreeWalker(root: DocLike | NodeLike): { nextNode(): NodeLike | null }; querySelector(s: string): NodeLike | null; querySelectorAll(s: string): NodeLike[];
  }
  function matchesSimple(el: NodeLike, sel: string): boolean {
    const s = sel.trim();
    if (!s) return false;
    if (s.includes(",")) return s.split(",").some((p) => matchesSimple(el, p));
    if (s.includes(" ")) {
      const parts = s.split(/\s+/), last = parts.pop()!;
      if (!matchesSimple(el, last)) return false;
      for (let cur = el.parentElement; cur; cur = cur.parentElement) if (matchesSimple(cur, parts.join(" "))) return true;
      return false;
    }
    const tm = /^[a-z][a-z0-9-]*/i.exec(s);
    if (tm && el.tagName !== tm[0].toUpperCase()) return false;
    for (const m of s.matchAll(/#([a-z0-9_-]+)/gi)) if (el.id !== m[1]) return false;
    for (const m of s.matchAll(/\.([a-z0-9_-]+)/gi)) if (!el.classes.includes(m[1]!)) return false;
    for (const m of s.matchAll(/\[([a-z0-9_-]+)(?:([\^*$|~]?)=["']?([^"'\]]*)["']?)?\]/gi)) {
      const v = el.getAttribute(m[1]!);
      if (v === null) return false;
      if (m[2] === "" && v !== m[3]) return false;
      if (m[2] === "*" && !v.includes(m[3]!)) return false;
      if (m[2] === "^" && !v.startsWith(m[3]!)) return false;
      if (m[2] === "$" && !v.endsWith(m[3]!)) return false;
    }
    return true;
  }
  function allUnder(root: DocLike | NodeLike): NodeLike[] {
    const out: NodeLike[] = [];
    const walk = (kids: readonly NodeLike[]) => { for (const k of kids) { out.push(k); walk(k.children); } };
    walk(root.children);
    return out;
  }
  function probe(specs: Spec[]): unknown {
    const baseURI = "https://shop.example/";
    const doc: DocLike = {
      nodeType: 9, baseURI, defaultView: { scrollX: 0, scrollY: 0 }, children: [],
      createTreeWalker(root) { const list = allUnder(root); let i = 0; return { nextNode: () => list[i++] ?? null }; },
      querySelector(s) { return allUnder(this).find((n) => matchesSimple(n, s)) ?? null; },
      querySelectorAll(s) { return allUnder(this).filter((n) => matchesSimple(n, s)); },
    };
    const build = (sp: Spec, parent: NodeLike | null): NodeLike => {
      const attrs: Record<string, string> = { ...(sp.attrs ?? {}), ...(sp.id ? { id: sp.id } : {}) };
      const w = sp.w ?? 300, h = sp.h ?? 75;
      const n: NodeLike = {
        nodeType: 1, tagName: sp.tag.toUpperCase(), id: sp.id ?? "", classes: sp.cls ?? [], attrs, value: sp.value ?? "", src: attrs["src"] ?? "",
        visible: sp.visible ?? true, rect: { width: w, height: h, right: w, bottom: h }, parentElement: parent, children: [], ownerDocument: doc, baseURI, isConnected: true,
        checkVisibility() { return this.visible; }, getBoundingClientRect() { return this.rect; }, getRootNode() { return doc; },
        getAttribute(k) { return this.attrs[k] ?? null; },
        querySelector(s) { return allUnder(this).find((x) => matchesSimple(x, s)) ?? null; },
        querySelectorAll(s) { return allUnder(this).filter((x) => matchesSimple(x, s)); },
      };
      for (const c of sp.children ?? []) n.children.push(build(c, n));
      return n;
    };
    for (const s of specs) doc.children.push(build(s, null));
    return new Function("document", "Element", `return (${CHALLENGE_PROBE})();`)(doc, { prototype: { matches(this: NodeLike, s: string) { return matchesSimple(this, s); } } });
  }

  it("detects AWS WAF, GeeTest, FriendlyCaptcha, and Akamai interstitials while rejecting negatives", () => {
    // AWS WAF CAPTCHA widgets, interstitials, and negatives (undersized, passive jsapi, spoofed host).
    expect(probe([{ tag: "awswaf-captcha" }])).toEqual({ vendor: "awswaf", kind: "widget" });
    expect(probe([{ tag: "button", id: "amzn-captcha-verify-button" }])).toEqual({ vendor: "awswaf", kind: "widget" });
    expect(probe([{ tag: "div", cls: ["amzn-captcha-modal"] }])).toEqual({ vendor: "awswaf", kind: "widget" });
    expect(probe([{ tag: "iframe", attrs: { src: "https://us-east-1.captcha.awswaf.com/render" } }])).toEqual({ vendor: "awswaf", kind: "widget" });
    expect(probe([{ tag: "script", attrs: { src: "https://abc.captcha.awswaf.com/abc/captcha.js" } }])).toEqual({ vendor: "awswaf", kind: "page" });
    expect(probe([{ tag: "script", attrs: { src: "https://abc.token.awswaf.com/abc/challenge.js" } }, { tag: "div", id: "captcha-container" }])).toEqual({ vendor: "awswaf", kind: "page" });
    expect(probe([{ tag: "awswaf-captcha", w: 16, h: 16 }])).toBe(false);
    expect(probe([{ tag: "script", attrs: { src: "https://abc.edge.sdk.awswaf.com/abc/jsapi.js" } }])).toBe(false);
    expect(probe([{ tag: "iframe", attrs: { src: "https://captcha.awswaf.com.evil.test/frame" } }])).toBe(false);
    expect(probe([{ tag: "form", attrs: { action: "https://awswaf.com.evil.test/verify" } }])).toBe(false);

    // GeeTest v3/v4 widgets, popups, DOM completion markers, nested holder, neighbor isolation, spoofed host, and zero value reads.
    expect(probe([{ tag: "div", cls: ["geetest_widget"] }])).toEqual({ vendor: "geetest", kind: "widget" });
    expect(probe([{ tag: "iframe", attrs: { src: "https://gcaptcha4.geetest.com/load" } }])).toEqual({ vendor: "geetest", kind: "widget" });
    expect(probe([{ tag: "div", cls: ["geetest_holder", "geetest_success"], children: [{ tag: "div", cls: ["geetest_widget"] }] }])).toBe(false);
    expect(probe([{ tag: "div", cls: ["geetest_captcha"], children: [{ tag: "div", cls: ["geetest_lock_success"] }] }])).toBe(false);
    expect(probe([{ tag: "div", cls: ["geetest_holder"], children: [{ tag: "div", cls: ["geetest_widget"], children: [{ tag: "div", cls: ["geetest_success_radar_tip"], visible: false, w: 0, h: 0 }] }] }])).toEqual({ vendor: "geetest", kind: "widget" });
    expect(probe([{ tag: "div", cls: ["geetest_holder"], children: [{ tag: "div", cls: ["geetest_success_box"], w: 0, h: 0 }] }])).toEqual({ vendor: "geetest", kind: "widget" });
    expect(probe([{ tag: "div", children: [{ tag: "div", cls: ["geetest_panel_box"] }, { tag: "div", cls: ["geetest_holder", "geetest_success"] }] }])).toEqual({ vendor: "geetest", kind: "widget" });
    expect(probe([{ tag: "form", children: [{ tag: "div", cls: ["geetest_holder", "geetest_success"] }, { tag: "div", cls: ["geetest_holder"] }] }])).toEqual({ vendor: "geetest", kind: "widget" });
    expect(probe([{ tag: "iframe", attrs: { src: "https://geetest.com.evil.test/load" } }])).toBe(false);
    let gtReads = 0;
    const gtDoc = {
      nodeType: 9, baseURI: "https://example.test/", children: [] as unknown[],
      createTreeWalker() {
        const inpV3 = { nodeType: 1, tagName: "INPUT", id: "", attrs: { name: "geetest_validate" }, children: [], parentElement: null as unknown, get value() { gtReads += 1; return "v3-tok"; }, isConnected: true, ownerDocument: { defaultView: { scrollX: 0, scrollY: 0 } }, checkVisibility: () => true, getBoundingClientRect: () => ({ width: 200, height: 60, right: 200, bottom: 60 }), getRootNode() { return gtDoc; }, getAttribute(k: string) { return (this.attrs as Record<string, string>)[k] ?? null; }, querySelector: () => null, querySelectorAll: () => [] };
        const inpV4 = { nodeType: 1, tagName: "INPUT", id: "", attrs: { name: "captcha_output" }, children: [], parentElement: null as unknown, get value() { gtReads += 1; return "v4-tok"; }, isConnected: true, ownerDocument: { defaultView: { scrollX: 0, scrollY: 0 } }, checkVisibility: () => true, getBoundingClientRect: () => ({ width: 200, height: 60, right: 200, bottom: 60 }), getRootNode() { return gtDoc; }, getAttribute(k: string) { return (this.attrs as Record<string, string>)[k] ?? null; }, querySelector: () => null, querySelectorAll: () => [] };
        const box = { nodeType: 1, tagName: "DIV", id: "", cls: ["geetest_holder"], attrs: {}, children: [inpV3, inpV4], parentElement: null, isConnected: true, ownerDocument: { defaultView: { scrollX: 0, scrollY: 0 } }, checkVisibility: () => true, getBoundingClientRect: () => ({ width: 200, height: 60, right: 200, bottom: 60 }), getRootNode() { return gtDoc; }, getAttribute: () => null, querySelector: () => null, querySelectorAll: () => [] };
        inpV3.parentElement = box; inpV4.parentElement = box;
        const list = [box, inpV3, inpV4]; let idx = 0;
        return { nextNode: () => list[idx++] ?? null };
      },
      querySelector: () => null, querySelectorAll: () => [],
    };
    expect(new Function("document", "Element", `return (${CHALLENGE_PROBE})();`)(gtDoc, { prototype: { matches(this: { cls?: string[]; tagName: string }, s: string) { return s.split(",").some((p) => p.trim() === ".geetest_holder" && (this.cls ?? []).includes("geetest_holder")); } } })).toEqual({ vendor: "geetest", kind: "widget" });
    expect(gtReads).toBe(0);

    // FriendlyCaptcha v1/v2 widgets, DOM completion markers, iframe, and strict zero-reads of token value getters.
    expect(probe([{ tag: "div", cls: ["frc-captcha"] }])).toEqual({ vendor: "friendlycaptcha", kind: "widget" });
    for (const [name, val] of [["frc-captcha-solution", ".UNSTARTED"], ["frc-captcha-solution", ".SOLVING"], ["frc-captcha-response", ".EXPIRED"]] as const) {
      expect(probe([{ tag: "div", cls: ["frc-captcha"], children: [{ tag: "input", attrs: { name }, value: val }] }])).toEqual({ vendor: "friendlycaptcha", kind: "widget" });
    }
    expect(probe([{ tag: "div", cls: ["frc-captcha"], attrs: { "data-state": "completed" } }])).toBe(false);
    expect(probe([{ tag: "div", cls: ["frc-captcha"], children: [{ tag: "div", cls: ["frc-success"] }] }])).toBe(false);
    expect(probe([{ tag: "div", cls: ["frc-captcha"], children: [{ tag: "div", cls: ["frc-success"], visible: false, w: 0, h: 0 }] }])).toEqual({ vendor: "friendlycaptcha", kind: "widget" });
    expect(probe([{ tag: "div", cls: ["frc-captcha"], children: [{ tag: "div", cls: ["frc-success"], w: 0, h: 0 }] }])).toEqual({ vendor: "friendlycaptcha", kind: "widget" });
    expect(probe([{ tag: "form", children: [{ tag: "div", cls: ["frc-captcha"], attrs: { "data-state": "completed" } }, { tag: "div", cls: ["frc-captcha"] }] }])).toEqual({ vendor: "friendlycaptcha", kind: "widget" });
    expect(probe([{ tag: "iframe", attrs: { src: "https://global.frcapi.com/widget" } }])).toEqual({ vendor: "friendlycaptcha", kind: "widget" });
    expect(probe([{ tag: "div", cls: ["frc-captcha"], attrs: { "data-state": "completed" }, children: [{ tag: "iframe", attrs: { src: "https://global.frcapi.com/widget" } }] }])).toBe(false);
    // FriendlyCaptcha response value getter is NEVER read (zero token reads).
    let frcReads = 0;
    const frcDoc = {
      nodeType: 9, baseURI: "https://example.test/", children: [] as unknown[],
      createTreeWalker() {
        const inp = { nodeType: 1, tagName: "INPUT", id: "", attrs: { name: "frc-captcha-response" }, children: [], parentElement: null as unknown, get value() { frcReads += 1; return "v2-token"; }, isConnected: true, ownerDocument: { defaultView: { scrollX: 0, scrollY: 0 } }, checkVisibility: () => true, getBoundingClientRect: () => ({ width: 200, height: 60, right: 200, bottom: 60 }), getRootNode() { return frcDoc; }, getAttribute(k: string) { return (this.attrs as Record<string, string>)[k] ?? null; }, querySelector: () => null, querySelectorAll: () => [] };
        const box = { nodeType: 1, tagName: "DIV", id: "", cls: ["frc-captcha"], attrs: {}, children: [inp], parentElement: null, isConnected: true, ownerDocument: { defaultView: { scrollX: 0, scrollY: 0 } }, checkVisibility: () => true, getBoundingClientRect: () => ({ width: 200, height: 60, right: 200, bottom: 60 }), getRootNode() { return frcDoc; }, getAttribute: () => null, querySelector: () => null, querySelectorAll: () => [] };
        inp.parentElement = box;
        const list = [box, inp]; let idx = 0;
        return { nextNode: () => list[idx++] ?? null };
      },
      querySelector: () => null, querySelectorAll: () => [],
    };
    expect(new Function("document", "Element", `return (${CHALLENGE_PROBE})();`)(frcDoc, { prototype: { matches(this: { cls?: string[]; tagName: string }, s: string) { return s === ".frc-captcha" && (this.cls ?? []).includes("frc-captcha"); } } })).toEqual({ vendor: "friendlycaptcha", kind: "widget" });
    expect(frcReads).toBe(0);

    // Akamai Bot Manager interstitials, visible overlays, and negatives (hidden, query-string path, unrelated, passive sensor).
    expect(probe([{ tag: "script", attrs: { src: "/_sec/cp_challenge/sec-cpt.js" } }])).toEqual({ vendor: "akamai", kind: "page" });
    expect(probe([{ tag: "form", id: "sec-cpt-form" }])).toEqual({ vendor: "akamai", kind: "page" });
    expect(probe([{ tag: "div", id: "sec-if-cpt-container" }])).toEqual({ vendor: "akamai", kind: "widget" });
    expect(probe([{ tag: "iframe", id: "sec-cpt-if" }])).toEqual({ vendor: "akamai", kind: "widget" });
    expect(probe([{ tag: "iframe", id: "sec-cpt-if", visible: false }])).toBe(false);
    expect(probe([{ tag: "script", attrs: { src: "https://example.test/app.js?next=/_sec/verify" } }])).toBe(false);
    expect(probe([{ tag: "div", id: "sec-overlay", children: [{ tag: "div", id: "sec-text-container" }] }])).toEqual({ vendor: "akamai", kind: "widget" });
    expect(probe([{ tag: "div", id: "sec-overlay", visible: false, children: [{ tag: "div", id: "sec-text-container" }] }])).toBe(false);
    expect(probe([{ tag: "div", id: "sec-overlay", children: [{ tag: "p" }] }])).toBe(false);
    expect(probe([{ tag: "script", attrs: { src: "/_bm/sensor.js" } }])).toBe(false);
  });
});

describe("page_wait admitted cross-origin OOPIF support", () => {
  // discipline-allow: test-source-oracle executes page_wait.js directly against cross-origin iframe fixtures
  const PAGE_WAIT = readFileSync(new URL("../page-scripts/page_wait.js", import.meta.url), "utf8").trim();
  const rect = (left: number, top: number, width: number, height: number) => ({ left, top, right: left + width, bottom: top + height, width, height });

  interface WaitNode {
    nodeType: 1 | 3; tagName?: string; id?: string; attrs?: Record<string, string>; childNodes: WaitNode[];
    parentNode: WaitNode | null; parentElement: WaitNode | null; nodeValue?: string; ownerDocument?: unknown;
    isConnected: boolean; isContentEditable: boolean; value: string; contentDocument?: unknown; readonly innerText?: string;
    getAttribute?(k: string): string | null; checkVisibility?(): boolean; getBoundingClientRect?(): ReturnType<typeof rect>;
  }
  const txt = (v: string): WaitNode => ({ nodeType: 3, nodeValue: v, childNodes: [], parentNode: null, parentElement: null, isConnected: true, isContentEditable: false, value: "" });
  function h(tag: string, attrs: Record<string, string>, kids: Array<WaitNode | string>): WaitNode {
    const n: WaitNode = {
      nodeType: 1, tagName: tag.toUpperCase(), id: attrs["id"] ?? "", attrs, childNodes: [], parentNode: null, parentElement: null,
      isConnected: true, isContentEditable: false, value: "", getAttribute: (k) => attrs[k] ?? null,
      checkVisibility: () => true, getBoundingClientRect: () => rect(10, 10, 80, 20),
      get innerText() { return this.childNodes.map((c) => c.nodeType === 3 ? c.nodeValue ?? "" : c.innerText ?? "").join(" "); },
    };
    for (const k of kids) {
      const c = typeof k === "string" ? txt(k) : k;
      c.parentNode = n; c.parentElement = n; n.childNodes.push(c);
    }
    return n;
  }
  function makeDoc(origin: string, url: string, body: WaitNode, frameEl: WaitNode | null, w: number, hh: number, throwFrame = false) {
    const all = (n: WaitNode): WaitNode[] => [n, ...n.childNodes.filter((c) => c.nodeType === 1).flatMap(all)];
    const defaultView = {
      origin, innerWidth: w, innerHeight: hh,
      getComputedStyle: () => ({ display: "block", visibility: "visible", getPropertyValue: () => "" }),
      get frameElement() { if (throwFrame) throw new Error("SecurityError"); return frameEl; },
    };
    const doc = {
      URL: url, baseURI: url, body, documentElement: body, visibilityState: "hidden", defaultView,
      createRange: () => ({ setStart() {}, setEnd() {}, getBoundingClientRect: () => rect(10, 10, 80, 20) }),
      querySelectorAll: (sel: string) => all(body).filter((e) => sel === "*" ? true : sel.startsWith("#") ? e.id === sel.slice(1) : sel.includes("aria-label") ? e.attrs?.["aria-label"] !== undefined : e.tagName === sel.toUpperCase()),
    };
    const bind = (n: WaitNode) => { n.ownerDocument = doc; for (const c of n.childNodes) bind(c); };
    bind(body);
    return doc;
  }
  const runWait = (doc: ReturnType<typeof makeDoc>, args: Record<string, unknown>) =>
    new Function("document", "window", "innerWidth", "innerHeight", "getComputedStyle", "MutationObserver", "Element", `return ${PAGE_WAIT}(${JSON.stringify({ timeoutMs: 0, ...args })});`)(
      doc, { origin: doc.defaultView.origin, innerWidth: 800, innerHeight: 600 }, 800, 600,
      doc.defaultView.getComputedStyle, class { observe() {} disconnect() {} }, { prototype: { matches: () => false } },
    ) as Promise<{ met: boolean; reason?: string; selectorMatched?: boolean }>;

  it("fences unadmitted cross-origin frames and supports admitted frames and direct OOPIF clip geometry", async () => {
    const frame = h("iframe", { id: "partner", name: "partner", src: "https://widget.other.example/panel" }, []);
    const blocked = h("iframe", { id: "opaque", src: "https://blocked.other.example/frame" }, []);
    const mainDoc = makeDoc("https://app.example", "https://app.example/", h("body", {}, [h("p", {}, ["Outer"]), blocked, frame]), null, 800, 600);
    frame.getBoundingClientRect = () => rect(20, 40, 300, 200);
    Object.defineProperty(blocked, "contentDocument", { get() { throw new Error("SecurityError"); } });
    const otpInput = h("input", { type: "text", "aria-label": "One-time code" }, []);
    otpInput.value = "998877";
    frame.contentDocument = makeDoc("https://widget.other.example", "https://widget.other.example/panel", h("body", {}, [
      h("button", { id: "confirm", "aria-label": "Confirm partner" }, ["Partner ready"]),
      h("div", { role: "textbox", "aria-label": "password" }, ["secret-in-frame"]),
      otpInput,
    ]), frame, 300, 200);

    expect(await runWait(mainDoc, { selector: "#confirm" })).toMatchObject({ met: false, reason: "selector_not_found" });
    expect(await runWait(mainDoc, { text: "Partner ready" })).toMatchObject({ met: false, reason: "text_not_found" });
    const admitted = { admittedOrigins: ["https://widget.other.example"] };
    expect(await runWait(mainDoc, { ...admitted, selector: "#confirm", state: "enabled" })).toMatchObject({ met: true, selectorMatched: true });
    expect(await runWait(mainDoc, { ...admitted, text: "Partner ready" })).toMatchObject({ met: true });
    expect(await runWait(mainDoc, { ...admitted, text: "Confirm partner" })).toMatchObject({ met: true });
    expect(await runWait(mainDoc, { ...admitted, text: "secret-in-frame" })).toMatchObject({ met: false, reason: "text_not_found" });
    expect(await runWait(mainDoc, { ...admitted, text: "998877" })).toMatchObject({ met: false, reason: "text_not_found" });
    expect(await runWait(mainDoc, { ...admitted, text: "One-time code" })).toMatchObject({ met: false, reason: "text_not_found" });
    expect(await runWait(mainDoc, { admittedFrames: [{ origin: "https://widget.other.example", id: "partner" }], text: "Partner ready" })).toMatchObject({ met: true });
    // Scaled iframe (2x): local y=10 maps to top=580+20=600 (outside 600px viewport).
    Object.assign(frame, { offsetWidth: 300, offsetHeight: 200, clientLeft: 0, clientTop: 0 });
    frame.getBoundingClientRect = () => rect(20, 580, 600, 400);
    expect(await runWait(mainDoc, { ...admitted, text: "Partner ready" })).toMatchObject({ met: false, reason: "text_offscreen" });
    frame.getBoundingClientRect = () => rect(20, 1200, 300, 200);
    expect(await runWait(mainDoc, { ...admitted, text: "Partner ready" })).toMatchObject({ met: false, reason: "text_offscreen" });

    // Direct execution inside an admitted OOPIF world with clip geometry, SecurityError on frameElement, and fenced same-origin descendant.
    const checkoutSub = h("iframe", { id: "pay", src: "https://widget.other.example/checkout" }, []);
    checkoutSub.getBoundingClientRect = () => rect(0, 0, 200, 100);
    checkoutSub.contentDocument = makeDoc("https://widget.other.example", "https://widget.other.example/checkout", h("body", {}, [h("button", { id: "pay-btn" }, ["Pay now"])]), checkoutSub, 200, 100);
    const oopifDoc = makeDoc("https://widget.other.example", "https://widget.other.example/panel", h("body", {}, [h("p", { id: "ok" }, ["Widget loaded"]), checkoutSub]), null, 300, 200, true);
    expect(await runWait(oopifDoc, { allowSameOriginFrames: false, selector: "#ok", text: "Widget loaded", offsetX: 100, offsetY: 100, scale: 1, clip: { left: 100, top: 100, right: 400, bottom: 300 } })).toMatchObject({ met: true, selectorMatched: true });
    expect(await runWait(oopifDoc, { allowSameOriginFrames: false, text: "Pay now", offsetX: 100, offsetY: 100, scale: 1, clip: { left: 100, top: 100, right: 400, bottom: 300 } })).toMatchObject({ met: false, reason: "text_not_found" });
    expect(await runWait(oopifDoc, { allowSameOriginFrames: false, text: "Widget loaded", offsetX: 100, offsetY: 900, scale: 1, clip: { left: 0, top: 0, right: 800, bottom: 600 } })).toMatchObject({ met: false, reason: "text_offscreen" });
  });
});
