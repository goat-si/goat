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
