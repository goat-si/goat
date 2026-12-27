// Real headless Chrome under the screenshot and recording masks: text a stylesheet adds with ::before and ::after, and a
// full-page picture of a scrolled page. Skipped when no Chrome or Chromium is installed.
import assert from "node:assert/strict";
import { after, before, describe, it } from "node:test";
import { openHeadlessPage, TEST_CHROME, type HeadlessPage } from "./automation/testing/headlessChrome.test.harness.ts";
import { prepareCaptureRedaction } from "./CaptureRedaction.ts";
import { decodePngRgba } from "./pngRedaction.ts";
import { prepareRecordingRedaction } from "./RecordingRedaction.ts";
import { screenshotClip, startsBeforeOrigin } from "./screenshotClip.ts";

const CARD = "4111 1111 1111 1111";
const GREY = [128, 128, 128];
const VIEWPORT = { width: 800, height: 600, deviceScaleFactor: 1 };
const timers = {
  // discipline-allow: test-fixed-sleep the port's timer, only the upper bound on the page's answer
  setTimeout: (run: () => void, ms: number) => setTimeout(run, ms),
  clearTimeout: (id: unknown) => clearTimeout(id as NodeJS.Timeout),
};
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
  const show = (html: string, then = ""): Promise<unknown> =>
    evaluate(`document.documentElement.removeAttribute("dir"); document.documentElement.innerHTML = ${JSON.stringify(html)}; ${then};
      new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(() => done(true))))`);
  /** Where Chrome draws the generated text of an element, from its own layout. */
  const drawnAt = async (id: string): Promise<Box> => {
    type Node = { attributes?: string[]; pseudoElements?: { backendNodeId: number }[]; children?: Node[] };
    const { root } = (await page.sendCommand("DOM.getDocument", { depth: -1 })) as { root: Node };
    const find = (node: Node): Node | undefined => (node.attributes?.includes(id) ? node : node.children?.map(find).find(Boolean));
    const { model } = (await page.sendCommand("DOM.getBoxModel", { backendNodeId: find(root)?.pseudoElements?.[0]?.backendNodeId })) as { model: { border: number[] } };
    const xs = model.border.filter((_, i) => i % 2 === 0), ys = model.border.filter((_, i) => i % 2 === 1);
    return { x: Math.min(...xs), y: Math.min(...ys), width: Math.max(...xs) - Math.min(...xs), height: Math.max(...ys) - Math.min(...ys) };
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
      const { width, rgba } = decodePngRgba(redaction.redactPng(Buffer.from(data, "base64"), { cssWidth: clip.width, cssHeight: clip.height }));
      const at = (x: number, y: number) => [...rgba.slice((Math.floor(y) * width + Math.floor(x)) * 4, (Math.floor(y) * width + Math.floor(x)) * 4 + 3)];
      const covers = ({ x, y, width: w, height: h }: Box): boolean =>
        [[1, 1], [w - 2, 1], [w / 2, h / 2], [1, h - 2], [w - 2, h - 2]].every(([dx = 0, dy = 0]) => String(at(x + dx, y + dy)) === String(GREY));
      return { at, covers };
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
    await assert.rejects(picture({ fullPage: true, during: "scrollTo(0, 1230); new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(() => done(true))))" }));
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
      await evaluate("new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(() => done(true))))");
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
    await show(GENERATED + `<p id=plain>ten</p><p id=card></p><button id=tip data-tip="${CARD}">copy</button><p id=later class=x>later</p>
      <style>.on::before{content:"${CARD}"}.fine::before{content:"Hello "}</style>`);
    const redaction = await prepareRecordingRedaction({ debuggee: page, tabId: "fixture", webContentsId: 1, log: () => undefined, timers, onPrivate: () => undefined });
    const covered = async (id: string): Promise<boolean> => {
      const box = await drawnAt(id);
      const { data } = (await page.sendCommand("Page.captureScreenshot", { format: "png", fromSurface: true })) as { data: string };
      const { width, rgba } = decodePngRgba(Buffer.from(data, "base64"));
      return [[1, 1], [box.width - 2, box.height - 2], [box.width / 2, box.height / 2]].every(([dx = 0, dy = 0]) => {
        const at = (Math.floor(box.y + dy) * width + Math.floor(box.x + dx)) * 4;
        return String([...rgba.slice(at, at + 3)]) === String(GREY);
      });
    };
    const paint = "new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(() => done(true))))";
    try {
      await redaction.verify();
      assert.deepEqual([await covered("card"), await covered("tip"), await covered("plain")], [true, true, false]);
      // Before any check of main: the page's own half covers it in the frame that shows it.
      await evaluate("later.className = 'on'; " + paint);
      assert.equal(await covered("later"), true);
    } finally {
      await redaction.cleanup();
    }
  });
});
