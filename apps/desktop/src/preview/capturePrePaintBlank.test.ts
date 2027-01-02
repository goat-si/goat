import assert from "node:assert/strict";
import { describe, it } from "node:test";
import * as NodeVm from "node:vm";
import {
  applyPrePaintRoot,
  capturePrePaintBlank,
  PREPAINT_CSS_CONFIG,
  shouldAdmitScreencastFrame,
  verifyPrePaintElementStyle,
  verifyPrePaintRoots,
} from "./capturePrePaintBlank.ts";

describe("capturePrePaintBlank and blankSince admission", () => {
  it("drops pre-blankSince screencast frames and rejects missing or NaN timestamps", () => {
    assert.equal(shouldAdmitScreencastFrame(undefined, undefined), true);
    assert.equal(shouldAdmitScreencastFrame(undefined, 1700.5), false);
    assert.equal(shouldAdmitScreencastFrame(Number.NaN, 1700.5), false);
    assert.equal(shouldAdmitScreencastFrame(1700.499, 1700.5), false);
    assert.equal(shouldAdmitScreencastFrame(1700.5, 1700.5), true);
    assert.equal(shouldAdmitScreencastFrame(1700.9, 1700.5), true);
  });

  it("verifies opaque background or transparent text alongside brightness(0)", () => {
    assert.equal(verifyPrePaintElementStyle({ filter: "brightness(0)", backgroundColor: "rgb(0, 0, 0)", color: "rgb(255, 255, 255)" } as CSSStyleDeclaration), true);
    assert.equal(verifyPrePaintElementStyle({ filter: "brightness(0)", backgroundColor: "rgba(0, 0, 0, 0)", color: "rgba(0, 0, 0, 0)" } as CSSStyleDeclaration), true);
    assert.equal(verifyPrePaintElementStyle({ filter: "brightness(0)", backgroundColor: "rgba(0, 0, 0, 0)", color: "rgb(255, 255, 255)" } as CSSStyleDeclaration), false);
    assert.equal(verifyPrePaintElementStyle({ filter: "none", backgroundColor: "rgb(0, 0, 0)", color: "rgba(0, 0, 0, 0)" } as CSSStyleDeclaration), false);
  });

  it("enforces computed brightness(0), CSP adoptedStyleSheets, and ref-counted lease cleanup", () => {
    const timers = new Map<number, () => void>();
    let nextId = 1;
    class FakeSheet {
      disabled = false;
      cssRules: Array<{ cssText: string }> = [];
      replaceSync(text: string) { this.cssRules = text.split("\n").filter(Boolean).map((cssText) => ({ cssText })); }
    }
    let filterValue = "brightness(0)";
    const pw = { matches: () => true };
    const doc = {
      nodeType: 9,
      adoptedStyleSheets: [] as FakeSheet[],
      defaultView: { CSSStyleSheet: FakeSheet, getComputedStyle: () => ({ filter: filterValue, backgroundColor: "rgb(0, 0, 0)", color: "rgba(0, 0, 0, 0)" }) },
      querySelectorAll: () => [pw],
    };
    const sandbox: Record<string, unknown> = {
      document: doc,
      window: doc.defaultView,
      setTimeout: (cb: () => void) => { const id = nextId++; timers.set(id, cb); return id; },
      clearTimeout: (id: number) => { timers.delete(id); },
    };
    const factory = NodeVm.runInNewContext(`(${capturePrePaintBlank.toString()})`, sandbox) as typeof capturePrePaintBlank;
    const applyFn = NodeVm.runInNewContext(`(${applyPrePaintRoot.toString()})`, sandbox) as typeof applyPrePaintRoot;
    const verifyFn = NodeVm.runInNewContext(`(${verifyPrePaintRoots.toString()})`, sandbox) as typeof verifyPrePaintRoots;
    const styleFn = NodeVm.runInNewContext(`(${verifyPrePaintElementStyle.toString()})`, sandbox) as typeof verifyPrePaintElementStyle;
    const h1 = factory("hold-a", 500, PREPAINT_CSS_CONFIG, applyFn, verifyFn, styleFn);
    const h2 = factory("hold-b", 500, PREPAINT_CSS_CONFIG, applyFn, verifyFn, styleFn);
    assert.equal(h1.applyToRoot(doc as unknown as Document), true);
    assert.equal(h2.applyToRoot(doc as unknown as Document), true);
    assert.equal(doc.adoptedStyleSheets.length, 1);
    const roots = new Set([doc as unknown as Document]);
    assert.equal(h1.verify(roots), true);
    filterValue = "none";
    assert.equal(h1.verify(roots), false);
    filterValue = "brightness(0)";
    h1.release();
    assert.equal(doc.adoptedStyleSheets.length, 1);
    for (const cb of [...timers.values()]) cb();
    assert.equal(doc.adoptedStyleSheets.length, 0);
  });
});
