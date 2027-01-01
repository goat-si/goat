// Real headless Chrome under set_value: no old text stays in a field, and only the value that was asked for confirms it.
// Skipped when no Chrome or Chromium is installed.
import assert from "node:assert/strict";
import { after, before, describe, it } from "node:test";
import { TEST_CHROME } from "../preview/automation/testing/headlessChrome.test.harness.ts";
import { openChromiumTab, type ChromiumTab } from "./testing/chromiumTab.test.harness.ts";
import type { ScreenTabOutcome } from "./ScreenTabVerify.ts";

const PAGES: Record<string, string> = {
  "/values": `<!doctype html><style>input{width:160px}</style><input id="text"><textarea id="area"></textarea><div id="rich" contenteditable>old</div>
    <input id="upper"><input id="phone"><input id="day" type="date"><input id="range" type="range" min="0" max="100">
    <input id="pass" type="password" value="before"><input id="loose" value="0123456789"><input id="kept" value="old">
    <input id="slips"><div class="CodeMirror"><textarea id="code"></textarea></div><span id="wrap"><input id="wrapped" value="old"></span><x-field id="part"></x-field><div id="slides" contenteditable>old</div>
    <div id="hands" contenteditable oninput="send.focus()">old</div><button id="send" onclick="this.textContent = 'pressed'">Send</button><div id="returns" contenteditable oninput="this.textContent = 'old'">old</div><input id="dayGoes" type="date" onchange="this.remove()">
    <div id="hint" contenteditable><span contenteditable="false" style="user-select:none">Type here</span><br></div><input id="goes" oninput="this.remove()"><input id="leaves" oninput="location = '/next'">
    <script>
      addEventListener("beforeinput", (e) => { if (e.target === slides) getSelection().collapseToEnd(); }, true);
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

describe("set_value on real Chrome", { skip: TEST_CHROME === undefined ? "no Chrome or Chromium installed" : false }, () => {
  let tab: ChromiumTab;
  const css = (selector: string) => ({ kind: "selector", selector });
  const verdictOf = (said: ScreenTabOutcome) => {
    const value = said.kind === "ok" ? (said.value as { matches?: boolean; _verification?: { verdict: string } } | undefined) : undefined;
    return [said.kind, value?.matches, value?._verification?.verdict];
  };
  before(async () => { tab = await openChromiumTab(PAGES); });
  after(async () => { await tab?.close(); });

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
      ["range", "500", "100", false], ["range", "500", "100", false], ["kept", "new", "old", false], ["pass", "after", "after", true], ["text", "new", "new", true], ["text", "new", "new", true], ["text", "", "", true],
    ] as const) {
      const said = await tab.run("set_value", { target: css("#" + id), text });
      assert.deepEqual(verdictOf(said), ["ok", matches, matches ? "confirmed" : undefined], `${id} ${text}`);
      assert.equal(await tab.evaluate(id + ".value"), holds, id);
    }
    // A selection that is gone stops the first input, and no line follows it into the old text.
    for (const [id, text] of [["loose", "new"], ["slides", "new"], ["slides", "a\nb"], ["slides", "\nb"], ["returns", "a\nb"]] as const) {
      assert.deepEqual(await tab.run("set_value", { target: css("#" + id), text }), { kind: "unknown", reason: "lost_channel" }, id + text);
    }
    assert.notEqual((await tab.run("set_value", { target: css("#hands"), text: "a\nb" })).kind, "ok");
    assert.equal(await tab.evaluate("[slides, send, returns].map((e) => e.innerText).join()"), "old,Send,old");
    assert.deepEqual(verdictOf(await tab.run("set_value", { target: css("#dayGoes"), text: "2027-01-01" })), ["ok", undefined, undefined]);
    assert.deepEqual(verdictOf(await tab.run("set_value", { target: css("#hint"), text: "a\nb" })), ["ok", true, "confirmed"]);
    for (const [id, read] of [["wrap", "wrapped.value"], ["part", "part.shadowRoot.querySelector('input').value"]] as const) {
      assert.deepEqual(verdictOf(await tab.run("set_value", { target: css("#" + id), text: "new" })), ["ok", true, "confirmed"], id);
      assert.equal(await tab.evaluate(read), "new", id);
    }
    // Nothing says what a code editor, a field that is gone or a page that left holds.
    for (const id of ["code", "goes", "leaves"]) assert.deepEqual(verdictOf(await tab.run("set_value", { target: css("#" + id), text: "new" })), ["ok", undefined, undefined], id);
  });
});
