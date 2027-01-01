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
  "/selection": `<!doctype html><input id="text" value="one two"><textarea id="area">one two</textarea>
    <input id="mail" type="email" value="one@two.kr"><input id="num" type="number" value="1234"><input id="day" type="date" value="2026-12-27">`,
  "/long": `<!doctype html><style>input,textarea,div[contenteditable]{width:120px;font:14px monospace}</style>
    <input id="text"><textarea id="area" rows="3"></textarea><div id="rich" contenteditable></div>
    <input id="mail" type="email"><input id="num" type="number"><label id="label">Name <input id="labelled"></label>
    <span id="wrap"><input id="wrapped"></span><iframe id="frame" srcdoc="<input id=framed style='width:60px'>"></iframe>`,
  "/typing": `<!doctype html><body style="margin:0"><input id="covered"><input id="other" style="position:fixed;z-index:1;top:80px;right:0;width:30px">
    <div id="modal" role="dialog" style="position:fixed;inset:0 0 auto;height:60px;background:#ccc"></div>
    <div style="margin-top:80px"><input id="robbed" onfocus="other.focus()"><div id="robbedRich" contenteditable onfocus="other.focus()">rich</div></div>
    <label id="redirect"><input onfocus="other.focus()"></label><span id="wrap"><input id="inner"></span>
    <label id="reassign" for="inner" onclick="this.htmlFor='other'; other.focus()">Change field</label>
    <span id="ambiguous"><input><input></span><button id="steal" onclick="other.focus()">Redirect</button>
    <iframe style="display:block" srcdoc="<input id=framed><input id=away onfocus='parent.other.focus()'>"></iframe><textarea id="leaves" onkeydown="other.focus()"></textarea>
    <div style="position:relative"><input id="named" style="width:200px"><label for="named" style="position:absolute;left:0;top:0;width:200px;height:20px">Name</label></div>
    <div class="CodeMirror" style="position:relative;height:60px;background:#eee" onmousedown="event.preventDefault(); requestAnimationFrame(() => clipped.focus())"><div style="overflow:hidden;position:relative;width:3px;height:0"><textarea id="clipped" style="position:absolute;width:30px;height:16px"></textarea></div></div>
    <div class="monaco-editor" style="position:relative;height:60px"><textarea id="catcher" style="position:absolute;left:9px;top:9px;z-index:-1"></textarea>
      <div style="height:60px" onmousedown="event.preventDefault(); catcher.focus()">code</div></div><div id="host"></div>
    <script>host.attachShadow({ mode: "open" }).innerHTML = "<input id='deep'>"; window.edits = [];
      modal.onmousedown = (e) => { e.preventDefault(); other.focus(); };
      addEventListener("input", (e) => edits.push(e.composedPath()[0].id), true);</script>`,
  "/roots": `<!doctype html><style>body{margin:0}iframe{border:0;position:absolute;top:200px;left:100px}#boxed{top:400px}</style>
    <x-card id="host"></x-card><x-card id="sealed"></x-card>
    <iframe id="same" srcdoc="<button id='framed' onclick='parent.clicked.push(this.id)'>In a frame</button>"></iframe>
    <iframe id="boxed" sandbox srcdoc="<button id='sandboxed'>Boxed</button>"></iframe>
    <script>
      const inner = document.createElement("x-inner");
      host.attachShadow({ mode: "open" }).append(inner);
      inner.attachShadow({ mode: "open" }).innerHTML = "<button id='deep' style='width:90px;height:30px'>Deep</button>";
      sealed.attachShadow({ mode: "closed" }).innerHTML = "<button id='closed'>Closed</button>";
      window.clicked = [];
      inner.shadowRoot.getElementById("deep").onclick = () => clicked.push("deep");
      // What a page answers for its own elements is not asked.
      Element.prototype.querySelector = () => document.body;
    </script>`,
};

describe("Desktop actions on real Chrome", { skip: TEST_CHROME === undefined ? "no Chrome or Chromium installed" : false }, () => {
  let tab: ChromiumTab;
  const css = (selector: string) => ({ kind: "selector", selector });
  before(async () => { tab = await openChromiumTab(PAGES); });
  after(async () => { await tab?.close(); });

  it("set_value replaces the text of every kind of text field without a key", async () => {
    await tab.open("/fields");
    for (const id of ["text", "area", "rich", "mail", "odd", "wrapped"]) {
      await tab.evaluate("keys.length = 0");
      const text = id === "mail" ? "x@y.z" : "new";
      assert.equal((await tab.run("set_value", { target: css(`#${id}`), text })).kind, "ok", id);
      assert.equal(await tab.evaluate(`${id}.value ?? ${id}.textContent`), text, id);
      assert.deepEqual(await tab.evaluate("keys"), [], id);
    }
    assert.equal((await tab.run("set_value", { target: css("#wrapper"), text: "by label" })).kind, "ok");
    assert.equal(await tab.evaluate("wrapped.value"), "by label");
    await tab.open("/selection");
    for (const [id, kept, text] of [["num", "1234", "12.5.1"], ["day", "2026-12-27", "27/12/2026"]] as const) {
      assert.deepEqual(await tab.run("set_value", { target: css("#" + id), text }), { kind: "refused", reason: "field_mismatch" }, id);
      assert.equal(await tab.evaluate(id + ".value"), kept);
    }
    assert.equal((await tab.run("set_value", { target: css("#num"), text: "12.5" })).kind, "ok");
    assert.equal(await tab.evaluate("num.value"), "12.5");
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
    for (const [key, target] of [["c"], ["x"], ["v"], ["v", css("#text")]] as const) assert.deepEqual(await tab.run("press_key", { key, target, modifiers: ["ctrl"] }), { kind: "refused", reason: "params_not_allowed" }, key);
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

  it("clicks a row under a bar that floats near an edge", async () => {
    for (const style of ["top:16px;left:16px;right:16px", "top:16px;left:105px;right:auto;width:90px;height:50px", "position:sticky;top:40px;margin:0 100px"]) {
      await tab.open("/header");
      await tab.evaluate("bar.style.cssText = '" + style + "'; document.scrollingElement.scrollTop = 1200 - 25; 1");
      const row = await tab.evaluate("(() => { const at = bar.getBoundingClientRect(); return document.elementsFromPoint(150, at.y + at.height / 2).find((el) => el.className === 'row')?.id; })()");
      assert.equal((await tab.run("click", { target: css("#" + String(row)) })).kind, "ok", style);
      assert.deepEqual(await tab.evaluate("clicked"), [row], style);
    }
  });

  it("types into a field that lies under the sticky bar", async () => {
    await tab.open("/header");
    await tab.evaluate("row30.outerHTML = '<input class=\"row\" id=\"field\">'; document.scrollingElement.scrollTop = 1200");
    assert.equal((await tab.run("set_value", { target: css("#field"), text: "typed" })).kind, "ok");
    assert.equal(await tab.evaluate("field.value"), "typed");
  });

  it("types only where the focusing click lands and the focus stays", async () => {
    await tab.open("/typing");
    for (const [id, reason] of [["covered", "occluded"], ["robbed", "focus_mismatch"], ["robbedRich", "focus_mismatch"], ["redirect", "focus_mismatch"], ["away", "focus_mismatch"]] as const) {
      for (const op of ["type_text", "set_value"]) assert.deepEqual(await tab.run(op, { target: css(`#${id}`), text: "X" }), { kind: "refused", reason }, `${op} ${id}`);
    }
    for (const id of ["steal", "ambiguous", "redirect", "reassign"]) assert.deepEqual(await tab.run("press_key", { target: css("#" + id), key: "a" }), { kind: "refused", reason: "focus_mismatch" }, id);
    assert.equal(tab.sent.some((each) => /insertText|KeyEvent/.test(each.method)), false);
    for (const id of ["catcher", "clipped", "named", "deep", "wrap", "framed"]) assert.equal((await tab.run("type_text", { target: css(`#${id}`), text: "X" })).kind, "ok", id);
    assert.deepEqual(await tab.evaluate("edits"), ["catcher", "clipped", "named", "deep", "inner"]);
    assert.equal(await tab.evaluate("document.querySelector('iframe').contentDocument.querySelector('input').value"), "X");
    assert.deepEqual(await tab.run("type_text", { target: css("#leaves"), text: "a\nsecond" }), { kind: "unknown", reason: "lost_channel" });
    assert.equal(await tab.evaluate("other.value"), "");
  });

  it("type_text on a named field adds to the end of what it holds", async () => {
    await tab.open("/long");
    const chunks = ["A", "B", "C", "D"].map((letter) => letter.repeat(10));
    for (const [target, read] of [
      ["text", "text.value"], ["area", "area.value"], ["rich", "rich.textContent"], ["label", "labelled.value"], ["wrap", "wrapped.value"],
      ["framed", "frame.contentDocument.querySelector('input').value"],
    ] as const) {
      for (const chunk of chunks) assert.equal((await tab.run("type_text", { target: css("#" + target), text: chunk })).kind, "ok", target);
      assert.equal(await tab.evaluate(read), chunks.join(""), target);
    }
    // These fields do not tell or take a caret position.
    for (const text of ["aaaaaaaaaaaaaaa", "bbbbbbbbbbbbbbb@c.kr"]) await tab.run("type_text", { target: css("#mail"), text });
    assert.equal(await tab.evaluate("mail.value"), "aaaaaaaaaaaaaaabbbbbbbbbbbbbbb@c.kr");
    for (const text of ["1111111111", "2222222222"]) await tab.run("type_text", { target: css("#num"), text });
    assert.equal(await tab.evaluate("num.value"), "11111111112222222222");
  });

  it("type_text without a target leaves the caret and the selection alone", async () => {
    await tab.open("/long");
    await tab.evaluate("text.value = 'one two'; text.focus(); text.setSelectionRange(4, 7)");
    assert.equal((await tab.run("type_text", { text: "2" })).kind, "ok");
    assert.equal(await tab.evaluate("text.value"), "one 2");
    await tab.evaluate("text.setSelectionRange(0, 0)");
    await tab.run("type_text", { text: "no " });
    assert.equal(await tab.evaluate("text.value"), "no one 2");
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

  it("select_text selects in a text field and says so when the field has no text selection", async () => {
    await tab.open("/selection");
    for (const id of ["text", "area"]) {
      assert.equal((await tab.run("select_text", { target: css(`#${id}`), text: "two" })).kind, "ok", id);
      assert.deepEqual(await tab.evaluate(`[${id}.selectionStart, ${id}.selectionEnd, document.activeElement.id]`), [4, 7, id]);
    }
    await tab.evaluate("document.activeElement.blur()");
    for (const [id, text] of [["mail", "two"], ["num", "23"], ["day", "12"]] as const)
      assert.deepEqual(await tab.run("select_text", { target: css(`#${id}`), text }), { kind: "refused", reason: "field_mismatch" }, id);
    assert.equal(await tab.evaluate("document.activeElement.tagName"), "BODY", "a refusal does not move the focus");
  });

  it("finds a selector in open shadow roots and in frames of the page's own origin", async () => {
    await tab.open("/roots");
    for (const id of ["deep", "framed"]) assert.equal((await tab.run("click", { target: css(`#${id}`) })).kind, "ok", id);
    assert.deepEqual(await tab.evaluate("clicked"), ["deep", "framed"]);
    for (const id of ["closed", "sandboxed", "nowhere"]) assert.deepEqual(await tab.run("click", { target: css(`#${id}`) }), { kind: "refused", reason: "field_mismatch" }, id);
    // Several matches, in the page or in shadow roots, are refused until nth= names one.
    await tab.evaluate(`for (const name of ["a", "b", "c"]) {
      const button = Object.assign(document.createElement("button"), { id: name, className: "many", onclick: () => clicked.push(name) });
      const root = document.body.appendChild(document.createElement("div")).attachShadow({ mode: "open" });
      root.append(Object.assign(button.cloneNode(), { className: "inside", onclick: () => clicked.push("in " + name) }));
      document.body.append(button);
    }`);
    for (const selector of [".many", ".inside", ".many, #none", '.many[class="many']) assert.deepEqual(await tab.run("click", { target: css(selector) }), { kind: "refused", reason: "target_ambiguous" }, selector);
    for (const selector of [".many >> nth=0", ".many >> nth=-1", ".inside >> nth=1"]) assert.equal((await tab.run("click", { target: css(selector) })).kind, "ok", selector);
    assert.deepEqual(await tab.evaluate("clicked.slice(2)"), ["a", "c", "in b"]);
    assert.deepEqual(await tab.run("click", { target: css(".many >> nth=3") }), { kind: "refused", reason: "field_mismatch" });
    assert.deepEqual(await tab.run("drag", { from: css("#deep"), to: css(".many") }), { kind: "refused", reason: "target_ambiguous" });
    // A layer of the page over the frame covers what is in it.
    await tab.evaluate("document.body.insertAdjacentHTML('beforeend', '<div style=\"position:fixed;inset:0\"></div>')");
    assert.deepEqual(await tab.run("click", { target: css("#framed") }), { kind: "refused", reason: "occluded" });
  });
});
