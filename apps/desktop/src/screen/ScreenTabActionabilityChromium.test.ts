// Real headless Chrome under set_value, press_key and click: which targets take text, which keys stay down, what the
// editing shortcuts do, and what a click does about a sticky header. Skipped when no Chrome or Chromium is installed.
import assert from "node:assert/strict";
import { after, before, describe, it } from "node:test";
import { TEST_CHROME } from "../preview/automation/testing/headlessChrome.test.harness.ts";
import { openChromiumTab, type ChromiumTab } from "./testing/chromiumTab.test.harness.ts";

const FIELDS = `<!doctype html><body>
  <input id="text" value="old"><textarea id="area">old</textarea><div id="rich" contenteditable>old</div>
  <input id="mail" type="email" value="a@b.c"><input id="odd" type="nonsense" value="old">
  <label id="wrapper">Name <input id="wrapped" value="old"></label>
  <input id="button" type="button" value="Go"><input id="submit" type="submit"><input id="reset" type="reset">
  <input id="checkbox" type="checkbox"><input id="radio" type="radio"><input id="file" type="file"><input id="image" type="image" alt="x">
  <input id="disabled" value="old" disabled><input id="readonly" value="old" readonly>
  <fieldset disabled><input id="fenced" value="old"></fieldset>
  <textarea id="areaDisabled" disabled>old</textarea><textarea id="areaReadonly" readonly>old</textarea>
  <button id="plainButton">Go</button><select id="choice"><option>One</option></select><p id="prose">Prose</p>
  <script>
    window.clicks = 0; window.keys = [];
    addEventListener("click", () => { clicks += 1; }, true);
    for (const type of ["keydown", "keyup"]) addEventListener(type, (e) => keys.push(type + ":" + e.key), true);
  </script>`;

const list = (rows: number) => Array.from({ length: rows }, (_, i) => `<button class="row" id="row${i}">Row ${i}</button>`).join("");
const COUNT_CLICKS = `<script>window.clicked = []; addEventListener("click", (e) => clicked.push(e.target.id), true);</script>`;
const ROWS = "body{margin:0}.row{display:block;width:300px;height:40px;margin:0}";
const PAGES: Record<string, string> = {
  "/fields": FIELDS,
  "/header": `<!doctype html><style>${ROWS}#bar{position:fixed;top:0;left:0;right:0;height:60px;background:#ccc}</style>
    <div id="bar">Header</div>${list(80)}${COUNT_CLICKS}`,
  "/nested": `<!doctype html><style>${ROWS}#box{height:400px;width:400px;overflow:auto}#bar{position:sticky;top:0;height:60px;background:#ccc}</style>
    <div id="box"><div id="bar">Header</div>${list(80)}</div>${COUNT_CLICKS}`,
  "/modal": `<!doctype html><style>${ROWS}#bar{position:fixed;inset:0;background:#ccc}</style><div id="bar">Modal</div>${list(80)}${COUNT_CLICKS}`,
  "/dialog": `<!doctype html><style>${ROWS}#bar{position:fixed;top:0;left:0;right:0;height:60px;background:#ccc}</style>
    <div id="bar" role="dialog">Sign in</div>${list(80)}${COUNT_CLICKS}`,
  "/stuck": `<!doctype html><style>${ROWS}#bar{position:fixed;top:0;left:0;right:0;height:60px;background:#ccc}</style>
    <div id="bar">Header</div>${list(3)}${COUNT_CLICKS}`,
};

describe("Desktop actions on real Chrome", { skip: TEST_CHROME === undefined ? "no Chrome or Chromium installed" : false }, () => {
  let tab: ChromiumTab;
  const css = (selector: string) => ({ kind: "selector", selector });
  before(async () => { tab = await openChromiumTab(PAGES); });
  after(async () => { await tab?.close(); });

  it("set_value replaces the text of every kind of text field and leaves no key down", async () => {
    await tab.open("/fields");
    for (const id of ["text", "area", "rich", "mail", "odd", "wrapped"]) {
      await tab.evaluate("keys.length = 0");
      const text = id === "mail" ? "x@y.z" : "new";
      assert.equal((await tab.run("set_value", { target: css(`#${id}`), text })).kind, "ok", id);
      assert.equal(await tab.evaluate(`${id}.value ?? ${id}.textContent`), text, id);
      assert.deepEqual(await tab.evaluate("keys"), ["keydown:a", "keyup:a", "keydown:Backspace", "keyup:Backspace"], id);
    }
    assert.equal((await tab.run("set_value", { target: css("#wrapper"), text: "by label" })).kind, "ok");
    assert.equal(await tab.evaluate("wrapped.value"), "by label");
  });

  it("set_value refuses a target that takes no text before it opens a lease, and never clicks it", async () => {
    await tab.open("/fields");
    for (const id of [
      "button", "submit", "reset", "checkbox", "radio", "file", "image", "disabled", "readonly", "fenced",
      "areaDisabled", "areaReadonly", "plainButton", "choice", "prose",
    ]) {
      assert.deepEqual(await tab.run("set_value", { target: css(`#${id}`), text: "new" }), { kind: "refused", reason: "field_mismatch" }, id);
    }
    assert.equal(tab.sent.some((each) => each.method.startsWith("Input.")), false);
    assert.equal(tab.leases(), 0);
    assert.equal(await tab.evaluate("clicks"), 0);
    assert.equal(await tab.evaluate("[disabled, readonly, fenced, areaDisabled, areaReadonly].map((e) => e.value).join()"), "old,old,old,old,old");
  });

  it("press_key runs select all, undo and redo once each, and still refuses the clipboard", async () => {
    await tab.open("/fields");
    await tab.evaluate("text.focus(); text.setSelectionRange(3, 3)");
    await tab.run("type_text", { text: " one" });
    for (const modifier of ["ctrl", "meta"]) {
      await tab.evaluate("text.setSelectionRange(1, 1)");
      assert.equal((await tab.run("press_key", { key: "a", modifiers: [modifier] })).kind, "ok");
      assert.deepEqual(await tab.evaluate("[text.selectionStart, text.selectionEnd]"), [0, 7], `${modifier}+a`);
      await tab.run("press_key", { key: "z", modifiers: [modifier] });
      assert.equal(await tab.evaluate("text.value"), "old", `${modifier}+z`);
      await tab.run("press_key", { key: "z", modifiers: [modifier, "shift"] });
      assert.equal(await tab.evaluate("text.value"), "old one", `${modifier}+shift+z`);
    }
    for (const key of ["c", "x", "v"]) assert.deepEqual(await tab.run("press_key", { key, modifiers: ["ctrl"] }), { kind: "refused", reason: "params_not_allowed" }, key);
  });

  for (const [path, scroller] of [["/header", "document.scrollingElement"], ["/nested", "box"]] as const) {
    it(`clicks a row that lies under the sticky bar of ${path}`, async () => {
      await tab.open(path);
      // Row 30 is in view, so nothing scrolls it by itself, and the bar covers it.
      await tab.evaluate(`${scroller}.scrollTop = 30 * 40 + (${scroller} === document.scrollingElement ? 0 : 60 - 5)`);
      const top = (await tab.evaluate("(() => { const r = row30.getBoundingClientRect(); return document.elementFromPoint(r.x + 20, r.y + 20).id; })()"));
      assert.equal(top, "bar", "the bar covers the row");
      assert.equal((await tab.run("click", { target: css("#row30") })).kind, "ok");
      assert.deepEqual(await tab.evaluate("clicked"), ["row30"]);
    });
  }

  it("types into a field that lies under the sticky bar", async () => {
    await tab.open("/header");
    await tab.evaluate("row30.outerHTML = '<input class=\"row\" id=\"field\">'; document.scrollingElement.scrollTop = 1200");
    assert.equal((await tab.run("set_value", { target: css("#field"), text: "typed" })).kind, "ok");
    assert.equal(await tab.evaluate("field.value"), "typed");
  });

  it("does not scroll a page behind a modal, and refuses when no scroll frees the target", async () => {
    for (const path of ["/modal", "/dialog"]) {
      await tab.open(path);
      assert.deepEqual(await tab.run("click", { target: css("#row0") }), { kind: "refused", reason: "occluded" }, path);
      assert.equal(await tab.evaluate("scrollY"), 0, path);
    }
    await tab.open("/stuck");
    assert.deepEqual(await tab.run("click", { target: css("#row0") }), { kind: "refused", reason: "scrolled_occluded" });
    assert.deepEqual(await tab.evaluate("clicked"), []);
  });
});
