// The main-world hook of the live recording mask (lane P3-B plan 2b Revision A1 (b), A2): run here against a minimal
// stand-in for the DOM classes it patches (Document, ShadowRoot, Element, CSSStyleSheet). The Electron smoke
// (record.mjs) runs it on a real page.
import assert from "node:assert/strict";
import { afterEach, beforeEach, describe, it } from "node:test";
import { recordingMainWorldHook } from "./recordingMainWorld.ts";

class FakeSheet {
  rules: Array<{ readonly selectorText: string }> = [];
  replaceSync(css: string) {
    this.rules = css
      .split("}")
      .map((part) => part.trim())
      .filter(Boolean)
      .map((part) => ({ selectorText: part.split("{")[0]!.trim() }));
  }
  get cssRules() {
    return this.rules;
  }
}
const sheetsAccessor = {
  configurable: true,
  enumerable: true,
  get(this: { _sheets?: FakeSheet[] }) {
    return this._sheets ?? [];
  },
  set(this: { _sheets?: FakeSheet[] }, value: unknown) {
    const list = Array.from(value as Iterable<unknown>);
    if (!list.every((sheet) => sheet instanceof FakeSheet)) throw new TypeError("Failed to convert value to 'CSSStyleSheet'.");
    this._sheets = list as FakeSheet[];
  },
};
class FakeDocument {}
class FakeShadowRoot {}
class FakeElement {
  attachShadow(_init: { mode: string }) {
    return new FakeShadowRoot();
  }
}
Object.defineProperty(FakeDocument.prototype, "adoptedStyleSheets", sheetsAccessor);
Object.defineProperty(FakeShadowRoot.prototype, "adoptedStyleSheets", sheetsAccessor);

const KEY = "goat2CaptureRedactiont0";
const MASK_CSS = `input:not(#${KEY}a) { color: transparent }`;
const PENDING_CSS = `:host { color: transparent }
*:not(#${KEY}p) { color: transparent }`;
const names = ["Document", "ShadowRoot", "Element", "CSSStyleSheet"] as const;
const scope = globalThis as unknown as Record<string, unknown>;
let saved: Record<string, unknown> = {};
let reports: string[] = [];
const descriptor = (target: object, name: string) => Object.getOwnPropertyDescriptor(target, name);
const originals = {
  document: descriptor(FakeDocument.prototype, "adoptedStyleSheets"),
  root: descriptor(FakeShadowRoot.prototype, "adoptedStyleSheets"),
  attach: descriptor(FakeElement.prototype, "attachShadow"),
};

beforeEach(() => {
  saved = Object.fromEntries(names.map((name) => [name, scope[name]]));
  Object.assign(scope, { Document: FakeDocument, ShadowRoot: FakeShadowRoot, Element: FakeElement, CSSStyleSheet: FakeSheet });
  reports = [];
  scope["goat2RecordingShadowt0"] = (payload: string) => reports.push(payload);
});
afterEach(() => {
  (scope[`${KEY}Main`] as (() => boolean) | undefined)?.();
  Object.assign(scope, saved);
  delete scope["goat2RecordingShadowt0"];
});

const install = () => recordingMainWorldHook(KEY, MASK_CSS, PENDING_CSS, "goat2RecordingShadowt0");

describe("recordingMainWorldHook", () => {
  it("keeps our sheets on any list the page assigns", () => {
    const document = new FakeDocument() as { adoptedStyleSheets: FakeSheet[] };
    const isolatedMask = new FakeSheet();
    isolatedMask.replaceSync(MASK_CSS);
    document.adoptedStyleSheets = [isolatedMask];
    assert.equal(install(), true);
    const pageSheet = new FakeSheet();
    pageSheet.replaceSync("body { color: red }");
    document.adoptedStyleSheets = [pageSheet];
    assert.deepEqual(document.adoptedStyleSheets, [pageSheet, isolatedMask]);
    document.adoptedStyleSheets = [];
    assert.deepEqual(document.adoptedStyleSheets, [isolatedMask]);
    // A page that hands the list back keeps one copy, and a bad value still fails like the native setter.
    document.adoptedStyleSheets = [...document.adoptedStyleSheets, pageSheet];
    assert.deepEqual(document.adoptedStyleSheets, [isolatedMask, pageSheet]);
    assert.throws(() => {
      document.adoptedStyleSheets = [{} as FakeSheet];
    }, TypeError);
  });

  it("gives a script-made shadow root, open or closed, the mask and pending sheets at creation and reports it", () => {
    install();
    const root = new FakeElement().attachShadow({ mode: "closed" }) as unknown as { adoptedStyleSheets: FakeSheet[] };
    const selectors = root.adoptedStyleSheets.map((sheet) => sheet.cssRules.map((rule) => rule.selectorText));
    assert.deepEqual(selectors, [[`input:not(#${KEY}a)`], [":host", `*:not(#${KEY}p)`]]);
    assert.deepEqual(reports, [""]);
    // The page replacing the root's sheets keeps them too.
    root.adoptedStyleSheets = [];
    assert.equal(root.adoptedStyleSheets.length, 2);
  });

  it("installs once and undoes everything", () => {
    assert.equal(install(), true);
    assert.equal(install(), true);
    const root = new FakeElement().attachShadow({ mode: "open" }) as unknown as { adoptedStyleSheets: FakeSheet[] };
    assert.deepEqual(reports, [""], "one hook, one report");
    assert.equal((scope[`${KEY}Main`] as () => boolean)(), true);
    assert.deepEqual(descriptor(FakeDocument.prototype, "adoptedStyleSheets"), originals.document);
    assert.deepEqual(descriptor(FakeShadowRoot.prototype, "adoptedStyleSheets"), originals.root);
    assert.deepEqual(descriptor(FakeElement.prototype, "attachShadow"), originals.attach);
    assert.deepEqual(root.adoptedStyleSheets, []);
    assert.equal(Object.prototype.hasOwnProperty.call(scope, `${KEY}Main`), false);
  });
});
