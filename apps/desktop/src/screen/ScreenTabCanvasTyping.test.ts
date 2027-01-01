// discipline-allow: test-no-duplicate-sibling-file these pages need observe() and the real port, which ScreenTabChromium.test.ts mocks
// discipline-allow: test-bloat-ratio typing into a canvas is proven only by real Chrome, page by page
// Typing into pages that draw their own text, through the Desktop path on real Chrome: a canvas that takes keys, one that
// cannot take the focus, and one that opens a hidden field. Skipped when no Chrome or Chromium is installed.
import assert from "node:assert/strict";
import * as NodeHttp from "node:http";
import type { AddressInfo } from "node:net";
import { after, before, describe, it } from "node:test";
import { createAutomationPorts } from "../preview/automation/AutomationPorts.ts";
import type { AutomationPort } from "../preview/automation/AutomationPort.ts";
import { CHROME, launchTestChrome, type TestChrome } from "./testing/chromeBrowser.ts";
import { createChromeTabSource } from "./testing/chromeTabSource.ts";
import { serveExtendedTabOp } from "./ScreenTabOps.ts";

const EPOCH = "0123456789abcdef0123456789abcdef";
const TEXT = "Hi. 안녕 goat";
const canvas = (attributes: string, listener: string) =>
  `<!doctype html><body style="margin:0"><input id="before"><br><canvas id="c" width="300" height="120" ${attributes}></canvas><script>
var text="",codes=[];function key(e){codes.push(e.keyCode);if(e.key.length===1)text+=e.key;else if(e.key==="Enter")text+="|";}${listener}</script>`;
const KEEPS_FOCUS = "/keeps-focus";
/** A text layer that is edited in place and closed by a blur, as in GOAT Canvas. */
const LAYER = `<!doctype html><h1 id="h">old</h1><script>
var events=[];h.addEventListener("dblclick",function(){h.contentEditable="plaintext-only";h.focus();getSelection().selectAllChildren(h);});h.addEventListener("blur",function(){h.removeAttribute("contenteditable");});
["compositionstart","compositionend"].forEach(function(t){h.addEventListener(t,function(e){events.push(t+":"+e.data);});});</script>`;
/** One hidden field for all of a canvas's text. */
const OWN_FIELD = 'var t=document.createElement("textarea");t.style.cssText="position:absolute;opacity:0;width:1px;height:1px";document.body.append(t);t.addEventListener("input",function(){text=t.value.replace("\\n","|");});';
const secret = '<input id="secret" type="password">';
const focusable = canvas('tabindex="0"', 'c.addEventListener("keydown",key);');
const unfocusable = canvas("", 'c.addEventListener("mousedown",function(e){e.preventDefault();});');
/** Pages where the focus is, or goes, where the text does not belong. What the canvas got before that stays. */
const ELSEWHERE: Readonly<Record<string, { readonly page: string; readonly got: string }>> = {
  "a Tab leaves the canvas": { page: focusable.replace("</canvas>", "</canvas>" + secret), got: "a" },
  "the page moves it while the text goes in": { page: focusable.replace("</canvas>", "</canvas>" + secret).replace("</script>", 'c.addEventListener("keyup",function(){secret.focus();});</script>'), got: "a" },
  "the page moves it before the click": { page: unfocusable.replace("</canvas>", '</canvas><input id="secret">').replace("</script>", 'addEventListener("scroll",function(){secret.focus();});</script>').replace("<input id=\"before\">", '<input id="before"><p style="margin-top:3000px">'), got: "" },
  "a button around the canvas has it": { page: canvas("", 'addEventListener("keydown",key);').replace("<canvas", '<button id="secret" value=""><canvas').replace("</canvas>", "</canvas></button>"), got: "" },
  "a login opens at the click": { page: focusable.replace("</canvas>", "</canvas>" + secret).replace("</script>", 'c.addEventListener("click",function(){setTimeout(function(){secret.focus();},30);});</script>'), got: "" },
  "another canvas keeps it": { page: unfocusable.replace("</canvas>", '</canvas><canvas id="secret" tabindex="0" width="9" height="9"></canvas>').replace("</script>", 'secret.value="";secret.addEventListener("keydown",key);secret.focus();</script>'), got: "" },
};
const FRAMED: Readonly<Record<string, { readonly page: string; readonly takes: boolean }>> = {
  "/framed-field": { page: unfocusable.replace("</script>", "before.focus();</script>"), takes: false },
  "/framed-unfocusable": { page: unfocusable, takes: false },
  "/framed-canvas": { page: focusable, takes: true },
  "/framed-hidden-field": { page: canvas("", OWN_FIELD + 'c.addEventListener("mousedown",function(e){e.preventDefault();t.focus();});'), takes: true },
};
const pageOf = (url: string): string | undefined => {
  const name = decodeURIComponent(url.slice(1));
  return PAGES[url] ?? ELSEWHERE[name]?.page ?? FRAMED[url]?.page;
};
const PAGES: Readonly<Record<string, string>> = {
  [KEEPS_FOCUS]: canvas("", 'c.addEventListener("mousedown",function(e){e.preventDefault();});before.focus();'),
  "/focusable": canvas('tabindex="0"', 'c.addEventListener("keydown",key);'),
  "/window": canvas("", 'addEventListener("keydown",key);'),
  // The element around the canvas gets the focus, and a password field still has the caret.
  "/wrapped": canvas("", 'addEventListener("keydown",key);secret.focus();').replace("<canvas", secret + '<div id="around" tabindex="0"><canvas').replace("</canvas>", "</canvas></div>"),
  "/one-field": canvas("", OWN_FIELD + 'c.addEventListener("mousedown",function(e){e.preventDefault();t.focus();});'),
  "/late-field": canvas("", OWN_FIELD + 'c.addEventListener("click",function(){setTimeout(function(){t.focus();},40);});'),
  "/hidden-field": canvas("", 'c.addEventListener("mousedown",function(e){e.preventDefault();var t=document.createElement("textarea");t.style.cssText="position:absolute;opacity:0;width:1px;height:1px";document.body.append(t);t.addEventListener("input",function(){text=t.value.replace("\\n","|");});t.focus();});'),
};

describe("typing into a page that draws its own text", { skip: CHROME === undefined ? "no Chrome or Chromium installed" : false }, () => {
  let chrome: TestChrome;
  let server: NodeHttp.Server;
  let port: AutomationPort;
  let stop: () => void = () => undefined;
  let base = "";
  let seq = 0;
  const id = () => `${EPOCH}.t:${++seq}`;

  before(async () => {
    chrome = await launchTestChrome();
    server = NodeHttp.createServer((req, res) => {
      res.writeHead(200, { "content-type": "text/html; charset=utf-8" });
      const url = req.url ?? "";
      const framed = url.startsWith("/in/") ? `<!doctype html><body style="margin:0"><iframe id="f" width="400" height="300" src="${url.slice(3)}"></iframe><script>var outside=0;addEventListener("keydown",function(){outside+=1;});</script>` : undefined;
      res.end(framed ?? pageOf(url) ?? LAYER);
    });
    await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", () => resolve()));
    base = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
    const source = createChromeTabSource(chrome);
    const ports = createAutomationPorts({ tabs: source.tabs, renderer: source.renderer, epoch: EPOCH });
    port = ports.portFor("env:thread");
    stop = () => {
      ports.destroy();
      source.close();
    };
  });
  after(async () => {
    stop();
    server?.closeAllConnections();
    server?.close();
    await chrome?.close();
  });

  const open = async (path: string, selector: string) => {
    const tabRef = await port.openAgentTab({ requestId: id(), url: base + path });
    if ("kind" in tabRef) assert.fail(JSON.stringify(tabRef));
    const run = (op: string, request: Record<string, unknown>) =>
      serveExtendedTabOp({ port, op, id: id(), tabRef, request: { op, ...request }, deadline: performance.now() + 20_000, now: () => performance.now(), maxReplyBytes: 1_000_000 });
    await run("wait_for", { condition: { target: { kind: "selector", selector } }, timeoutMs: 5_000 });
    return { tabRef, run };
  };
  const valueOf = (outcome: unknown) => (outcome as { value: { result: unknown } }).value.result;

  it("types and composes Hangul in a text layer that a double click opened", async () => {
    const { tabRef, run } = await open("/layer", "#h");
    await run("click", { target: { kind: "selector", selector: "#h" }, count: 2 });
    const typed = await run("type_text", { text: "안녕 goat " });
    assert.equal((typed as { value?: { _verification?: { verdict: string } } }).value?._verification?.verdict, "confirmed");
    const lease = await port.cdp(tabRef);
    if ("kind" in lease) assert.fail(JSON.stringify(lease));
    for (const text of ["ㅎ", "하", "한"]) await lease.send("Input.imeSetComposition", { text, selectionStart: 1, selectionEnd: 1 }, id());
    await lease.send("Input.insertText", { text: "한" }, id());
    lease.end();
    const read = await run("evaluate", { expression: "[h.textContent, events]" });
    await port.closeAgentTab(id(), tabRef);
    assert.deepEqual(valueOf(read), ["안녕 goat 한", ["compositionstart:", "compositionend:한"]]);
  });

  const canvasOf = async (tabRef: Parameters<AutomationPort["observe"]>[0]) => {
    const seen = await port.observe(tabRef);
    if ("kind" in seen) assert.fail(JSON.stringify(seen));
    const drawn = seen.elements.find((el) => el.role.toLowerCase() === "canvas");
    assert.ok(drawn?.bounds, JSON.stringify(seen.elements));
    return { kind: "ref", elementRef: { backendNodeId: drawn.backendNodeId, frameId: drawn.frameId } };
  };

  for (const [name, { got }] of Object.entries(ELSEWHERE)) {
    it(`sends nothing to what has the focus instead: ${name}`, async () => {
      const { tabRef, run } = await open(`/${encodeURIComponent(name)}`, "#c");
      const typed = await run("type_text", { target: await canvasOf(tabRef), text: name.startsWith("a Tab") ? "a\tb" : "ab" });
      const read = await run("evaluate", { expression: "[text, secret.value.length, document.activeElement.id]" });
      await port.closeAgentTab(id(), tabRef);
      assert.notEqual(typed.kind, "ok");
      assert.deepEqual(valueOf(read), [got, 0, "secret"]);
    });
  }

  for (const [path, { takes }] of Object.entries(FRAMED)) {
    it(`${takes ? "types" : "refuses to type"} at a canvas in a frame: ${path}`, async () => {
      const { tabRef, run } = await open(`/in${path}`, "#f");
      const typed = await run("type_text", { target: await canvasOf(tabRef), text: "안녕" });
      const read = await run("evaluate", { expression: "[f.contentWindow.text, f.contentDocument.getElementById('before').value, outside]" });
      await port.closeAgentTab(id(), tabRef);
      assert.deepEqual([typed.kind, valueOf(read)], takes ? ["ok", ["안녕", "", 0]] : ["refused", ["", "", 0]], JSON.stringify(typed));
    });
  }

  for (const [path, moves] of Object.entries({ "/focusable": false, "/a Tab leaves the canvas": true })) {
    it(`types at the canvas that has the keyboard, ${moves ? "until the focus leaves it" : "without a target"}`, async () => {
      const { tabRef, run } = await open(encodeURI(path), "#c");
      await run("click", { target: await canvasOf(tabRef) });
      const typed = await run("type_text", { text: moves ? "안\tb" : "안녕 goat" });
      const read = await run("evaluate", { expression: "[text, document.getElementById('secret')?.value.length ?? 0]" });
      await port.closeAgentTab(id(), tabRef);
      assert.deepEqual([typed.kind === "ok", valueOf(read)], [!moves, [moves ? "안" : "안녕 goat", 0]], JSON.stringify(typed));
    });
  }

  it("types again into the one field that a canvas keeps, and refuses a text that is too long for keys", async () => {
    const { tabRef, run } = await open("/one-field", "#c");
    const target = await canvasOf(tabRef);
    for (const text of ["안녕", " goat"]) assert.equal((await run("type_text", { target, text })).kind, "ok");
    const long = await run("type_text", { target, text: "a".repeat(501) });
    const read = await run("evaluate", { expression: "text" });
    await port.closeAgentTab(id(), tabRef);
    assert.deepEqual([(long as { reason?: string }).reason, valueOf(read)], ["params_not_allowed", "안녕 goat"]);
  });

  for (const path of Object.keys(PAGES)) {
    const reaches = path !== KEEPS_FOCUS;
    for (const by of ["ref", "point"]) {
      it(`${reaches ? "types English and Korean" : "leaves the field alone that had the focus before"} at ${path} by ${by}`, async () => {
        const { tabRef, run } = await open(path, "#c");
        const seen = await port.observe(tabRef);
        if ("kind" in seen) assert.fail(JSON.stringify(seen));
        const drawn = seen.elements.find((el) => el.role.toLowerCase() === "canvas");
        assert.ok(drawn?.bounds, JSON.stringify(seen.elements));
        const { x, y, width, height } = drawn.bounds;
        const target = by === "ref"
          ? { kind: "ref", elementRef: { backendNodeId: drawn.backendNodeId, frameId: drawn.frameId } }
          : { kind: "point", point: { x: x + width / 2, y: y + height / 2, coordinateSpace: "css" } };
        const typed = await run("type_text", { target, text: `${TEXT}\n` });
        assert.equal(typed.kind, reaches ? "ok" : "refused", JSON.stringify(typed));
        const read = await run("evaluate", { expression: "[text, codes.includes(46), before.value + (document.getElementById('secret')?.value ?? '')]" });
        await port.closeAgentTab(id(), tabRef);
        assert.deepEqual(valueOf(read), [reaches ? `${TEXT}|` : "", false, ""]);
      });
    }
  }
});
