// Real headless Chrome under type_text and set_value: where typed text goes in a field that already holds some, and what
// a replaced value says about the field afterwards. Skipped when no Chrome or Chromium is installed.
import assert from "node:assert/strict";
import { after, before, describe, it } from "node:test";
import { TEST_CHROME } from "../preview/automation/testing/headlessChrome.test.harness.ts";
import { openChromiumTab, type ChromiumTab } from "./testing/chromiumTab.test.harness.ts";
import type { ScreenTabOutcome } from "./ScreenTabVerify.ts";

const PAGES: Record<string, string> = {
  "/fields": `<!doctype html><style>input,textarea,div[contenteditable]{width:120px;font:14px monospace}</style>
    <input id="text"><textarea id="area" rows="3"></textarea><div id="rich" contenteditable></div>
    <input id="mail" type="email"><input id="num" type="number"><label id="label">Name <input id="labelled"></label>
    <span id="wrap"><input id="wrapped"></span><iframe id="frame" srcdoc="<input id=framed style='width:60px'>"></iframe>`,
  "/values": `<!doctype html><style>input{width:160px}</style><input id="text"><textarea id="area"></textarea><div id="rich" contenteditable>old</div>
    <input id="upper"><input id="phone"><input id="day" type="date"><input id="range" type="range" min="0" max="100">
    <input id="pass" type="password" value="before"><input id="loose" value="0123456789"><input id="kept" value="old">
    <input id="slips"><div class="CodeMirror"><textarea id="code"></textarea></div><span id="wrap"><input id="wrapped" value="old"></span><x-field id="part"></x-field>
    <script>
      upper.oninput = () => { upper.value = upper.value.toUpperCase(); };
      phone.oninput = () => { const d = phone.value.replace(/\\D/g, ""); phone.value = d.slice(0, 3) + "-" + d.slice(3, 7) + "-" + d.slice(7); };
      // Takes the new text and puts it between what it held before.
      loose.oninput = () => { loose.value = "01234" + loose.value + "56789"; };
      kept.oninput = () => { kept.value = "old"; };
      // The page drops a selection made with the keyboard, as a lost select-all did.
      slips.onkeyup = (e) => { if (e.key === "a") slips.setSelectionRange(21, 21); };
      part.attachShadow({ mode: "open" }).innerHTML = "<input value='old'>";
    </script>`,
};

describe("typing accuracy on real Chrome", { skip: TEST_CHROME === undefined ? "no Chrome or Chromium installed" : false }, () => {
  let tab: ChromiumTab;
  const css = (selector: string) => ({ kind: "selector", selector });
  const verdictOf = (said: ScreenTabOutcome) => {
    const value = said.kind === "ok" ? (said.value as { matches?: boolean; _verification?: { verdict: string } } | undefined) : undefined;
    return [said.kind, value?.matches, value?._verification?.verdict];
  };
  before(async () => { tab = await openChromiumTab(PAGES); });
  after(async () => { await tab?.close(); });

  it("type_text on a named field adds to the end of what it holds", async () => {
    await tab.open("/fields");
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
    await tab.open("/fields");
    await tab.evaluate("text.value = 'one two'; text.focus(); text.setSelectionRange(4, 7)");
    assert.equal((await tab.run("type_text", { text: "2" })).kind, "ok");
    assert.equal(await tab.evaluate("text.value"), "one 2");
    await tab.evaluate("text.setSelectionRange(0, 0)");
    await tab.run("type_text", { text: "no " });
    assert.equal(await tab.evaluate("text.value"), "no one 2");
  });

  it("set_value never mixes the old and the new text", async () => {
    await tab.open("/values");
    for (const [id, rounds] of [["slips", 40], ["text", 40], ["area", 10], ["rich", 10]] as const) {
      for (let round = 0; round < rounds; round += 1) {
        const text = `value ${round} with enough text to cross the middle`;
        const said = await tab.run("set_value", { target: css("#" + id), text });
        assert.equal(await tab.evaluate(`${id}.value ?? ${id}.innerText`), text, `${id} ${round}`);
        assert.deepEqual(verdictOf(said), ["ok", true, "confirmed"], `${id} ${round}`);
      }
    }
  });

  it("set_value confirms only the value that was asked for", async () => {
    await tab.open("/values");
    for (const [id, text, holds, matches] of [
      ["upper", "abc", "ABC", false], ["upper", "XYZ", "XYZ", true], ["phone", "01012345678", "010-1234-5678", false], ["day", "2027-01-01", "2027-01-01", true],
      ["range", "500", "100", false], ["pass", "after", "after", true], ["text", "new", "new", true], ["text", "new", "new", true], ["text", "", "", true],
    ] as const) {
      const said = await tab.run("set_value", { target: css("#" + id), text });
      assert.deepEqual(verdictOf(said), ["ok", matches, matches ? "confirmed" : undefined], `${id} ${text}`);
      assert.equal(await tab.evaluate(id + ".value"), holds, id);
    }
    for (const id of ["loose", "kept"]) assert.deepEqual(await tab.run("set_value", { target: css("#" + id), text: "new" }), { kind: "unknown", reason: "lost_channel" }, id);
    // The text box of a code editor does not tell what the editor holds.
    assert.deepEqual(verdictOf(await tab.run("set_value", { target: css("#code"), text: "new" })), ["ok", undefined, undefined]);
    for (const [id, read] of [["wrap", "wrapped.value"], ["part", "part.shadowRoot.querySelector('input').value"]] as const) {
      assert.deepEqual(verdictOf(await tab.run("set_value", { target: css("#" + id), text: "new" })), ["ok", true, "confirmed"], id);
      assert.equal(await tab.evaluate(read), "new", id);
    }
  });
});
