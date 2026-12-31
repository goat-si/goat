// Chromium pixel checks for generated text, hover reveals and scrolled full-page captures.
import assert from "node:assert/strict";
import { after, before, describe, it } from "node:test";
import { openHeadlessPage, TEST_CHROME, type HeadlessPage } from "./automation/testing/headlessChrome.test.harness.ts";
import { prepareCaptureRedaction } from "./CaptureRedaction.ts";
import { decodePngRgba } from "./pngRedaction.ts";
import { makeClock } from "../test-fixtures/previewTestkit.ts";
import { prepareRecordingRedaction, RECORDING_VERIFY_INTERVAL_MS } from "./RecordingRedaction.ts";
import { screenshotClip, startsBeforeOrigin } from "./screenshotClip.ts";

const CARD = "4111 1111 1111 1111";
const GREY = [128, 128, 128];
const VIEWPORT = { width: 800, height: 600, deviceScaleFactor: 1 };
type Box = { x: number; y: number; width: number; height: number };

describe("masks on real Chrome", { skip: TEST_CHROME === undefined ? "no Chrome or Chromium installed" : false }, () => {
  let page: HeadlessPage;
  before(async () => {
    page = await openHeadlessPage();
    await page.sendCommand("Emulation.setDeviceMetricsOverride", { ...VIEWPORT, mobile: false });
  });
  after(() => page.close());

  const evaluate = async (expression: string): Promise<unknown> => {
    const reply = (await page.sendCommand("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true })) as { result?: { value?: unknown }; exceptionDetails?: unknown };
    assert.equal(reply.exceptionDetails, undefined, JSON.stringify(reply.exceptionDetails));
    return reply.result?.value;
  };
  const paint = "new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(() => done(true))))";
  const show = (html: string, then = ""): Promise<unknown> =>
    evaluate(`document.documentElement.removeAttribute("dir"); document.documentElement.innerHTML = ${JSON.stringify(html)}; ${then}; ${paint}`);
  /** Where Chrome draws the generated text of an element, from its own layout. */
  const drawnAt = async (id: string): Promise<Box> => {
    type Node = { attributes?: string[]; pseudoElements?: { backendNodeId: number }[]; children?: Node[]; shadowRoots?: Node[] };
    const { root } = (await page.sendCommand("DOM.getDocument", { depth: -1, pierce: true })) as { root: Node };
    const find = (node: Node): Node | undefined => (node.attributes?.includes(id) ? node : node.children?.map(find).find(Boolean) ?? node.shadowRoots?.map(find).find(Boolean));
    const { model } = (await page.sendCommand("DOM.getBoxModel", { backendNodeId: find(root)?.pseudoElements?.[0]?.backendNodeId })) as { model: { border: number[] } };
    const xs = model.border.filter((_, i) => i % 2 === 0), ys = model.border.filter((_, i) => i % 2 === 1);
    return { x: Math.min(...xs), y: Math.min(...ys), width: Math.max(...xs) - Math.min(...xs), height: Math.max(...ys) - Math.min(...ys) };
  };
  const pixels = (bytes: Uint8Array) => {
    const { width, rgba } = decodePngRgba(bytes);
    const at = (x: number, y: number) => [...rgba.slice((Math.floor(y) * width + Math.floor(x)) * 4, (Math.floor(y) * width + Math.floor(x)) * 4 + 3)];
    const covers = ({ x, y, width: w, height: h }: Box): boolean =>
      [[1, 1], [w - 2, 1], [w / 2, h / 2], [1, h - 2], [w - 2, h - 2]].every(([dx = 0, dy = 0]) => String(at(x + dx, y + dy)) === String(GREY));
    return { at, covers };
  };
  const picture = async (options: { fullPage?: boolean; filledSecrets?: string[]; during?: string; between?: string } = {}) => {
    const fullPage = options.fullPage === true;
    const metrics = await page.sendCommand("Page.getLayoutMetrics");
    const clip = screenshotClip(metrics, VIEWPORT, fullPage);
    const redaction = await prepareCaptureRedaction({
      debuggee: page, tabId: "fixture", webContentsId: 1, log: () => undefined,
      ...(fullPage ? { documentSize: { width: clip.width, height: clip.height, startsBeforeOrigin: startsBeforeOrigin(metrics) } } : {}),
      ...(options.filledSecrets ? { filledSecrets: options.filledSecrets } : {}),
    });
    try {
      if (options.between) await evaluate(options.between);
      await redaction.verify();
      if (options.during) await evaluate(options.during);
      const { data } = (await page.sendCommand("Page.captureScreenshot", { format: "png", captureBeyondViewport: fullPage, fromSurface: true, clip })) as { data: string };
      await redaction.verify();
      return pixels(redaction.redactPng(Buffer.from(data, "base64"), { cssWidth: clip.width, cssHeight: clip.height }));
    } finally {
      await redaction.cleanup();
    }
  };

  const TALL = "<style>body{margin:0;height:3000px}input{position:absolute;left:20px;width:200px;height:40px}</style>";

  it("covers the fields of a scrolled page where a full-page picture shows them", async () => {
    await show(TALL + `<input type=password value=top style="top:100px"><input type=password value=low style="top:2500px">
      <input type=password value=bar style="position:fixed;top:50px;left:400px">`, "scrollTo(0, 1200)");
    const { covers, at } = await picture({ fullPage: true });
    for (const box of [{ x: 20, y: 100 }, { x: 20, y: 2500 }, { x: 400, y: 1250 }]) assert.equal(covers({ ...box, width: 200, height: 40 }), true, JSON.stringify(box));
    assert.deepEqual(at(400, 70), [255, 255, 255]);
    assert.equal(await evaluate("scrollY"), 1200);
  });

  it("refuses a full-page picture of a wide right-to-left page only when it masks something, as Chrome moves its fields then", async () => {
    for (const left of [0, -700]) {
      await show(`<style>body{margin:0}</style><div style="position:relative;width:3000px;height:2000px"><input type=password value=x
        style="position:absolute;left:1000px;top:500px;width:200px;height:40px"></div>`, `document.documentElement.dir = "rtl"; scrollTo(${left}, 300)`);
      await assert.rejects(picture({ fullPage: true }), /mask-broken/, String(left));
      await evaluate("document.querySelector('input').remove()");
      await picture({ fullPage: true });
    }
  });

  it("refuses a full-page picture when the page scrolls while it is taken", async () => {
    await show(TALL + '<input type=password value=x style="top:100px">', "scrollTo(0, 1200)");
    await assert.rejects(picture({ fullPage: true, during: "scrollTo(0, 1230); " + paint }));
  });

  const GENERATED = `<style>body{margin:0;padding:100px}p{margin:20px 0}#plain::before{content:"Price "}#card::before{content:"${CARD}"}
    #name::after{content:attr(data-name)}#tip{position:relative;border:3px solid}#tip::after{content:attr(data-tip);position:absolute;bottom:100%;left:50%;
    transform:translateX(-50%);padding:4px;white-space:nowrap}#split::before{content:"4111 1111 "}#gone::after{content:"${CARD}";opacity:0;position:absolute}</style>`;

  it("covers text that a stylesheet adds, also a tooltip beside its element, and leaves the rest", async () => {
    await show(GENERATED + `<p id=plain>ten</p><p id=card></p><p id=name data-name="hunter2-filled"></p><p>&nbsp;</p><button id=tip data-tip="${CARD}">copy</button>
      <p id=split>1111 1111</p><p id=gone>gone</p>`);
    const { covers } = await picture({ filledSecrets: ["hunter2-filled"] });
    for (const id of ["card", "name", "tip", "split"]) assert.equal(covers(await drawnAt(id)), true, id);
    assert.equal(covers(await drawnAt("plain")), false);
    assert.equal(covers(await drawnAt("gone")), false);
  });

  it("covers text that a stylesheet adds on a page that is pinch zoomed", async () => {
    await show(GENERATED + "<p id=card></p><p id=plain>ten</p>");
    const card = await drawnAt("card");
    await page.sendCommand("Emulation.setPageScaleFactor", { pageScaleFactor: 2 });
    try {
      await evaluate(paint);
      const zoom = (await evaluate("({ x: visualViewport.offsetLeft, y: visualViewport.offsetTop, scale: visualViewport.scale })")) as { x: number; y: number; scale: number };
      assert.equal(zoom.scale, 2);
      const { covers } = await picture();
      assert.equal(covers({ x: (card.x - zoom.x) * 2, y: (card.y - zoom.y) * 2, width: card.width * 2, height: card.height * 2 }), true);
    } finally {
      await page.sendCommand("Emulation.setPageScaleFactor", { pageScaleFactor: 1 });
    }
  });

  it("judges text that a stylesheet adds after the page was read", async () => {
    await show(GENERATED + "<p id=card data-x=1></p><p id=name></p>", "document.querySelector('#card').id = 'later'");
    await assert.rejects(picture({ between: "document.querySelector('#later').id = 'card'" }));
    await show(GENERATED + "<p id=name></p>");
    assert.equal((await picture({ between: "document.querySelector('#name').dataset.name = 'Loading..'" })).covers(await drawnAt("name")), false);
  });

  it("covers generated text in a recording until it is found harmless", async () => {
    const split = "<span>4111 1111 </span><span>1111 1111</span>";
    await show(GENERATED + `<p id=plain>ten</p><p id=card></p><button id=tip data-tip="${CARD}">copy</button><p id=later class=x>later</p>
      <style>.on::before{content:"${CARD}"}
        #trigger{position:fixed;left:16px;top:12px;width:100px;height:36px}
        #trigger:hover::after{content:"${CARD}";position:absolute;top:42px;left:0;white-space:nowrap}
        #popup{position:fixed;left:400px;top:50px;width:0;height:0}
        #popup::before{content:attr(data-tip);position:absolute;top:0;left:0;transform:translateX(20px);white-space:nowrap;opacity:0}
        #trigger:hover ~ #popup::before{opacity:1}
        #joined{position:fixed;top:100px;left:400px;transform:translateX(20px)}#budget{position:fixed;top:530px;left:20px}
        :is(#joined,#permanent,#dynamic,#recovery) span,#permanent em{display:none}
        #trigger:hover ~ #joined span,#budget:hover + div span,#dynamic.visible span,#trigger:is(:hover,.visible) ~ #permanent span{display:inline}
        :is(#exchange,#initial) b{display:block}#initial.joined :not(span),#trigger:is(:hover,.visible) ~ :is(#around,#exchange) :not(span){display:none}
        #trigger.visible ~ #sibling::before{content:"${CARD}";position:fixed;left:400px;top:310px}
        #trigger.visible ~ #safe::before{content:"Ready";position:fixed;left:400px;top:340px}
        #large{position:fixed;left:550px;top:450px;width:200px;overflow:hidden;white-space:nowrap}#large::before{content:"Prefix "}
        #late::after{content:"${CARD}";position:fixed;top:370px;left:420px;white-space:nowrap;opacity:0;transition:opacity .1s .25s}
        #trigger:hover ~ #late::after{opacity:1}
        #trigger:hover ~ #ancestor{animation:reveal .1s .25s forwards}@keyframes reveal{to{--tip:"${CARD}"}}
        #inherited::before{content:var(--tip,none);position:fixed;top:400px;left:420px}
        #fault{position:fixed;top:420px;left:20px}#fault:hover::before{content:"${CARD}";position:fixed;top:380px;left:20px;rotate:10deg}
      </style><button id=trigger aria-describedby=popup><span>Hover</span></button>
      <div id=joined>${split}</div><button id=budget>Budget</button><div id=recovery>${split}</div>
      ${["around", "permanent"].map(id => `<div id=${id}>${split.replace("</span>", "</span><em>other text</em>")}</div>`).join("")}
      ${["initial", "exchange"].map(id => `<div id=${id}><em>before</em>${split.replace("</span>", "</span><b>other text</b>")}<em>after</em></div>`).join("")}
      <div id=large></div><div id=direct style="position:fixed;left:610px;top:180px"></div>
      <div id=mixedHost style="position:fixed;left:550px;top:220px"></div>
      <div id=dynamic>${split}</div><div id=sibling></div><div id=safe></div><div id=ancestor><div id=inherited></div></div>
      ${"<i></i>".repeat(150)}<div id=popup role=tooltip data-tip="${CARD}"></div><div id=shadow></div><div id=late></div><button id=fault>Rotate</button>`,
      `const root = shadow.attachShadow({mode:'closed'}), directRoot = direct.attachShadow({mode:'closed'});
       const mixed = mixedHost.attachShadow({mode:'closed'});
       mixed.innerHTML = '4111 1111 <span>1111 1111</span><div>1 item</div>';
       root.innerHTML = '<style>button{position:fixed;top:480px;left:20px}button:hover + div::before{content:"${CARD}";position:fixed;top:500px;left:320px}' +
         'span{display:block;visibility:hidden}button:hover ~ span{animation:join .1s .25s forwards}@keyframes join{to{display:inline;visibility:visible}}</style>' +
         '<button>Hover</button><div id=inside></div>${split}';
       window.addEventListener('mouseover', e => e.stopImmediatePropagation(), true)`);
    const timers = makeClock();
    const debuggee: HeadlessPage = { ...page, async sendCommand(method, params, session) {
      const reply = await page.sendCommand(method, params, session);
      if (method === "Runtime.evaluate" && String(params?.["expression"]).includes("].collect(...")) await evaluate("initial.className = 'joined'");
      return reply;
    } };
    const redaction = await prepareRecordingRedaction({ debuggee, tabId: "fixture", webContentsId: 1, log: () => undefined, timers, onPrivate: () => undefined });
    const covered = async (target: string | Box): Promise<boolean> => {
      const box = typeof target === "string" ? await drawnAt(target) : target;
      const { data } = (await page.sendCommand("Page.captureScreenshot", { format: "png", fromSurface: true })) as { data: string };
      return pixels(Buffer.from(data, "base64")).covers(box);
    };
    try {
      await redaction.verify();
      assert.deepEqual([await covered("card"), await covered("tip"), await covered("plain")], [true, true, false]);
      await evaluate("later.className = 'on'; " + paint);
      assert.equal(await covered("later"), true);
      // The host clock stays stopped until after the hover and delayed reveals.
      const hover = async (y: number) => {
        await page.sendCommand("Input.dispatchMouseEvent", { type: "mouseMoved", x: 40, y });
        await evaluate(paint);
      };
      await hover(30);
      for (const id of ["trigger", "popup"]) assert.equal(await covered(id), true, id);
      const checkRun = async (selector: string) => {
        const boxes = await evaluate(`[...${selector}.childNodes].filter(n => n.nodeType === 3 || n.nodeName === "SPAN")
          .map(n => { const r = new Range(); r.selectNodeContents(n); return r.getBoundingClientRect().toJSON(); })`) as Box[];
        assert.equal(boxes.length, 2);
        for (const box of boxes) assert.equal(await covered(box), true, selector);
      };
      for (const id of ["initial", "joined", "around", "permanent", "exchange", "mixed"]) await checkRun(id);
      assert.equal(await covered("plain"), false);
      await evaluate("Promise.all(document.getAnimations().map(a => a.finished)).then(() => " + paint + ")");
      for (const id of ["late", "inherited"]) assert.equal(await covered(id), true, id);
      await evaluate("trigger.className = dynamic.className = 'visible'; " + paint);
      for (const id of ["sibling", "safe"]) assert.equal(await covered(id), true, id);
      await checkRun("dynamic");
      await hover(490);
      assert.equal(await covered("inside"), true);
      await evaluate("Promise.all(root.getAnimations().map(a => a.finished)).then(() => " + paint + ")");
      await checkRun("root");
      const large = await evaluate("large.append('a'.repeat(24576)); const r = new Range(); r.setStart(large.firstChild,0); r.setEnd(large.firstChild,5); r.getBoundingClientRect().toJSON()") as Box;
      const direct = await evaluate("directRoot.append('Harmless'); r.selectNodeContents(directRoot.firstChild); r.getBoundingClientRect().toJSON()") as Box;
      assert.equal(await covered(direct), true);
      redaction.startHold();
      for (let i = 0; i < 2; i++) { timers.advance(RECORDING_VERIFY_INTERVAL_MS); await redaction.verify(); }
      assert.deepEqual([await covered("safe"), await covered("sibling"), await covered(large), await covered(direct)], [false, true, true, false]);
      for (const id of ["initial", "root", "around", "permanent", "exchange", "mixed"]) await checkRun(id);
      await hover(30);
      assert.equal(await covered("popup"), true);
      await hover(430);
      assert.equal(redaction.isPrivate(), true);
      await hover(590);
      assert.equal(await evaluate("getComputedStyle(document.documentElement).opacity"), "0");
      await assert.rejects(redaction.verify(), /verification-mismatch/);
      await redaction.verify();
      assert.equal(redaction.isPrivate(), false);
      assert.equal(await evaluate("getComputedStyle(document.documentElement).opacity"), "1");
      assert.equal(await covered("plain"), false);
      await evaluate("const tail = document.createElement('div'); for (let i=0;i<4100;i++) tail.append(' '); budget.onmouseenter = () => document.body.append(tail)");
      await hover(540);
      assert.equal(redaction.isPrivate(), true);
      await assert.rejects(redaction.verify(), /verification-mismatch/);
      await redaction.verify();
      assert.equal(redaction.isPrivate(), false);
      await checkRun("recovery");
    } finally {
      await redaction.cleanup();
    }
  });
});
