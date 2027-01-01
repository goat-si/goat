import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

// discipline-allow: test-source-oracle executes the page script directly in a deterministic DOM harness
const script = readFileSync(new URL("./sensitive_blank.js", import.meta.url), "utf8");

function makeHarness(opts: { cspBlocksStyle?: boolean; overrideFilter?: string; stallRaf?: boolean; timeOrigin?: number } = {}) {
  let timeOrigin = opts.timeOrigin ?? 1_700_000_000_000;
  let nowMs = 50;
  const timers = new Map<number, { cb: () => void; ms: number }>();
  let nextTimer = 1;
  const rafQueue: Array<() => void> = [];

  class FakeSheet {
    disabled = false;
    cssRules: Array<{ cssText: string }> = [];
    replaceSync(text: string) { this.cssRules = text.split("\n").filter(Boolean).map((cssText) => ({ cssText })); }
  }

  const makeEl = (tagName: string, attrs: Record<string, string> = {}) => ({
    tagName, attrs, shadowRoot: null as unknown, parentNode: null as unknown, isConnected: true, textContent: "", sheet: null as FakeSheet | null,
    setAttribute(name: string, value: string) { attrs[name] = value; },
    getAttribute(name: string) { return attrs[name] ?? null; },
    matches(query: string) {
      if (attrs["data-sensitive"] !== undefined && attrs["data-sensitive"].toLowerCase() !== "false") return query.includes("data-sensitive");
      if (tagName === "INPUT" && (attrs["type"] ?? "").toLowerCase() === "password") return true;
      const ac = (attrs["autocomplete"] ?? "").toLowerCase().split(/\s+/);
      return ac.some((t) => ["current-password", "new-password", "one-time-code", "cc-number", "cc-csc", "cc-exp", "cc-exp-month", "cc-exp-year"].includes(t));
    },
  });

  const pwInput = makeEl("INPUT", { type: "password" });
  const otpInput = makeEl("INPUT", { type: "text", autocomplete: "one-time-code" });
  const ccInput = makeEl("INPUT", { type: "text", autocomplete: "billing cc-number" });
  const optOut = makeEl("DIV", { "data-sensitive": "false" });
  const shadowHost = makeEl("DIV", { "data-sensitive": "true" });
  const shadowPw = makeEl("INPUT", { type: "password" });

  const attachChild = (list: unknown[], parent: unknown, child: ReturnType<typeof makeEl>) => {
    child.parentNode = parent;
    list.push(child);
    if (!opts.cspBlocksStyle) {
      const sheet = new FakeSheet();
      sheet.replaceSync(child.textContent);
      child.sheet = sheet;
    }
    return child;
  };
  const detachChild = (list: unknown[], child: ReturnType<typeof makeEl>) => {
    const idx = list.indexOf(child);
    if (idx >= 0) list.splice(idx, 1);
    child.parentNode = null;
    child.isConnected = false;
  };

  const shadowChildren: unknown[] = [];
  const shadowRoot: Record<string, unknown> = {
    nodeType: 11, host: shadowHost, adoptedStyleSheets: [] as FakeSheet[], children: shadowChildren,
    appendChild: (c: ReturnType<typeof makeEl>) => attachChild(shadowChildren, shadowRoot, c),
    removeChild: (c: ReturnType<typeof makeEl>) => detachChild(shadowChildren, c),
    querySelectorAll: (q: string) => (q === "*" ? [shadowPw] : [shadowPw].filter((el) => el.matches(q))),
  };
  shadowHost.shadowRoot = shadowRoot;

  const headChildren: unknown[] = [];
  const head = {
    appendChild: (c: ReturnType<typeof makeEl>) => attachChild(headChildren, head, c),
    removeChild: (c: ReturnType<typeof makeEl>) => detachChild(headChildren, c),
  };
  const doc: Record<string, unknown> = {
    nodeType: 9, visibilityState: "visible", adoptedStyleSheets: [] as FakeSheet[], head,
    documentElement: { getBoundingClientRect: () => ({ width: 800, height: 600 }) },
    createElement: (tag: string) => makeEl(tag.toUpperCase()),
    querySelectorAll: (q: string) => {
      const all = [pwInput, otpInput, ccInput, optOut, shadowHost];
      return q === "*" ? all : all.filter((el) => el.matches(q));
    },
  };
  shadowRoot["ownerDocument"] = doc;

  const hasActiveSheet = (root: Record<string, unknown>): boolean =>
    (root["adoptedStyleSheets"] as FakeSheet[]).some((s) => !s.disabled && s.cssRules.length > 0) ||
    (root === doc ? headChildren : shadowChildren).some((c) => Boolean((c as ReturnType<typeof makeEl>).sheet?.cssRules.length));

  const win = {
    CSSStyleSheet: FakeSheet,
    getComputedStyle: (el: ReturnType<typeof makeEl>) => {
      const blanked = hasActiveSheet(el === shadowPw ? shadowRoot : doc) && el.matches("data-sensitive");
      return {
        filter: opts.overrideFilter ?? (blanked ? "brightness(0)" : "none"),
        backgroundColor: blanked ? "rgb(0, 0, 0)" : "rgba(0, 0, 0, 0)",
        color: blanked ? "rgba(0, 0, 0, 0)" : "rgb(0, 0, 0)",
        getPropertyValue: () => (blanked ? "rgba(0, 0, 0, 0)" : "rgb(0, 0, 0)"),
      };
    },
  };
  doc["defaultView"] = win;

  const stateHost: Record<string, unknown> = {};
  const fakePerf = { get timeOrigin() { return timeOrigin; }, now: () => (nowMs += 10) };
  const fakeSetTimeout = (cb: () => void, ms = 0) => { const id = nextTimer++; timers.set(id, { cb, ms }); return id; };
  const fakeClearTimeout = (id: number) => { timers.delete(id); };
  const fakeRaf = (cb: () => void) => {
    rafQueue.push(cb);
    if (!opts.stallRaf) queueMicrotask(() => { rafQueue.shift()?.(); });
    return rafQueue.length;
  };
  const fn = new Function(
    "globalThis", "window", "document", "performance", "setTimeout", "clearTimeout", "requestAnimationFrame", "cancelAnimationFrame",
    `return (${script});`,
  )(stateHost, win, doc, fakePerf, fakeSetTimeout, fakeClearTimeout, fakeRaf, () => { rafQueue.length = 0; }) as (arg: Record<string, unknown>) => unknown;

  return {
    run: (arg: Record<string, unknown>) => Promise.resolve(fn(arg)) as Promise<Record<string, unknown>>,
    doc, shadowRoot, headChildren,
    fireTimers: (maxMs = Infinity) => {
      const due = [...timers.entries()].filter(([, t]) => t.ms <= maxMs).sort((a, b) => a[1].ms - b[1].ms);
      for (const [id, t] of due) { if (timers.delete(id)) t.cb(); }
    },
    setTimeOrigin: (v: number) => { timeOrigin = v; },
  };
}

describe("sensitive_blank page script", () => {
  it("falls back to root.adoptedStyleSheets when CSP blocks inline style, covers shadow DOM, and ref-counts leaseMs", async () => {
    const h = makeHarness({ cspBlocksStyle: true });
    const a1 = await h.run({ action: "acquire", holdId: "h1", leaseMs: 500, preferStyle: true });
    expect(a1["ok"]).toBe(true);
    expect(a1["injectionModes"]).toEqual(["adopted"]);
    expect(a1["shadowRootCount"]).toBe(1);
    expect((h.doc["adoptedStyleSheets"] as unknown[]).length).toBe(1);
    expect((h.shadowRoot["adoptedStyleSheets"] as unknown[]).length).toBe(1);
    expect(h.headChildren.length).toBe(0);

    const a2 = await h.run({ action: "acquire", holdId: "h2", leaseMs: 500 });
    expect(a2["holdCount"]).toBe(2);
    expect((await h.run({ action: "release", holdId: "h1" }))["unrolled"]).toBe(false);
    expect((h.doc["adoptedStyleSheets"] as unknown[]).length).toBe(1);

    h.fireTimers();
    expect((h.doc["adoptedStyleSheets"] as unknown[]).length).toBe(0);
    expect((h.shadowRoot["adoptedStyleSheets"] as unknown[]).length).toBe(0);
  });

  it("fails closed on tampered computed filter, timeOrigin shift, or rAF paint settle timeout", async () => {
    expect((await makeHarness({ overrideFilter: "none" }).run({ action: "acquire", holdId: "t1" }))["reason"]).toBe("computed_filter_not_blanked");

    const nav = makeHarness({ timeOrigin: 1_700_000_000_000 });
    const ok = await nav.run({ action: "acquire", holdId: "n1" });
    expect(ok["ok"]).toBe(true);
    nav.setTimeOrigin(1_700_000_009_999);
    const verified = await nav.run({ action: "verify", holdId: "n1", expectedTimeOrigin: ok["timeOrigin"] });
    expect(verified["ok"]).toBe(false);
    expect(verified["reason"]).toBe("time_origin_changed");

    const stalled = makeHarness({ stallRaf: true });
    const pending = stalled.run({ action: "acquire", holdId: "s1", leaseMs: 10_000, settleTimeoutMs: 100 });
    stalled.fireTimers(100);
    expect((await pending)["reason"]).toBe("paint_settle_timeout");
  });
});
