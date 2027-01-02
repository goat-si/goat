// Screenshots of pages that change while they are taken (#7091), in real headless Chrome: representative public & scaled
// iframe mask cases, linear-time punctuation guard, and distinct secret-exfiltration/mutation vectors.
import assert from "node:assert/strict";
import { after, before, describe, it } from "node:test";
import { openHeadlessPage, TEST_CHROME, type HeadlessPage } from "./automation/testing/headlessChrome.test.harness.ts";
import { prepareCaptureRedaction, type CaptureRedaction, type RedactionDebuggee } from "./CaptureRedaction.ts";
import { changesAreHarmless } from "./captureRedactionDecide.ts";
import { captureExemption, type CaptureExemption } from "./captureRedactionPolicy.ts";
import { PreviewCaptureRedactionError } from "./ManagerErrors.ts";
import { decodePngRgba } from "./pngRedaction.ts";

const KEY = "sk-proj-A1b2C3d4E5f6G7h8I9j0K1l2M3n4";
const SCALED_CANVASES = `<p id=t>0</p><iframe style="width:600px;height:300px;transform:scale(.5);transform-origin:0 0" srcdoc="<canvas id=a width=200 height=100></canvas><p id=fps>0</p><script>let n = 0; (function draw() { n += 1; const x = a.getContext('2d'); x.fillStyle = 'hsl(' + n % 360 + ' 80% 50%)'; x.fillRect(n % 200, 0, 20, 100); fps.textContent = 'frame ' + n; requestAnimationFrame(draw); })()</script>"></iframe><script>(() => { const at = t; let drawn = 0; (function tick() { at.textContent = ++drawn + " frames"; if (at.isConnected) requestAnimationFrame(tick); })(); })()</script>`;
const TICKING = "<output id=clock>0</output><script>(() => { const at = clock; let drawn = 0; (function tick() { at.textContent = 'frame ' + ++drawn; if (at.isConnected) requestAnimationFrame(tick); })(); })()</script>";
const frameOf = (style: string, inside: string): string => "<iframe id=f style='border:7px solid red;padding:5px;width:600px;height:200px;transform-origin:0 0;" + style + "' srcdoc='" + inside + "'></iframe>";
const BLUE_FIELD = "<body style=\"margin:0\"><input type=password value=hunter2hunter2 style=\"position:absolute;left:310px;top:90px;width:200px;height:60px;border:0;background:blue;color:blue\">";

interface Case {
  readonly name: string;
  readonly html: string;
  readonly change: ReadonlyArray<string>;
  readonly filledSecrets?: ReadonlyArray<string>;
  readonly exemption?: CaptureExemption;
  readonly beforeFrame?: string;
  readonly beforeDecision?: string;
  readonly secretAt?: string;
  readonly beforeRoots?: string;
  readonly beforeRead?: string;
  readonly beforeInstall?: string;
  readonly beforeChildInstall?: string;
  readonly keepFramesHidden?: boolean;
  readonly refusedAs?: "mask-failed";
  readonly inspect?: (redaction: CaptureRedaction, png: Buffer) => void;
}

const shownAsItIs = (...values: ReadonlyArray<string>): CaptureExemption =>
  ({ ...captureExemption(() => ({ tab: false, origins: new Set(), values, forgot: false }), () => "off"), everything: () => false });

const SCALED: ReadonlyArray<{ readonly name: string; readonly html: () => string }> = [
  { name: "half size", html: () => frameOf("transform:scale(.5)", BLUE_FIELD) },
  { name: "the scale property", html: () => frameOf("scale:.75;translate:40px 30px", BLUE_FIELD) },
  { name: "a scaled parent", html: () => "<div style='transform:scale(.7);transform-origin:0 0;padding:30px'>" + frameOf("transform:scale(1.2)", BLUE_FIELD) + "</div>" },
  { name: "zoom", html: () => frameOf("zoom:.8", BLUE_FIELD) },
];

const PUBLIC: ReadonlyArray<Case> = [
  { name: "exempt page with key before decision", html: "<input type=password value=hunter2hunter2><p id=t>1</p>", exemption: shownAsItIs("correct-horse-battery"), beforeRead: "t.textContent = '2'", beforeDecision: "t.textContent = '" + KEY + "'", change: ["t.textContent = '3'"], inspect: (redaction) => assert.equal(redaction.hasRects(), false) },
  { name: "scaled iframe with canvas and ticking counter", html: SCALED_CANVASES, beforeRead: "void 0", beforeDecision: "void 0", change: ["void 0", "void 0"] },
];

const SECRET: ReadonlyArray<Case> = [
  { name: "filled value on exempt page", html: "<p id=t>1</p>", exemption: shownAsItIs("correct-horse-battery"), beforeDecision: "t.textContent = 'you typed correct-horse-battery'", change: ["void 0"], secretAt: "t" },
  { name: "password in iframe beside ticking text", html: TICKING + "<iframe srcdoc='<input type=password value=hunter2hunter2>'></iframe>", beforeRead: "void 0", beforeDecision: "void 0", change: ["void 0"] },
  { name: "key appears in scaled iframe that ticks", html: SCALED_CANVASES, beforeRead: "void 0", change: ["const p = document.createElement('p'); p.textContent = '" + KEY + "'; document.querySelector('iframe').contentDocument.body.append(p)"] },
  { name: "password copied from iframe emptied before child install", html: TICKING + "<p id=t>1</p><iframe id=f srcdoc='<div><input type=password value=zebra-lamp-orbit></div><p>map</p>'></iframe>", beforeChildInstall: "t.textContent = f.contentDocument.querySelector('input').value; f.contentDocument.querySelector('div').remove()", change: ["void 0"] },
  { name: "rotated iframe password", html: frameOf("transform:rotate(12deg)", "<input type=password value=hunter2hunter2>"), change: ["void 0"], refusedAs: "mask-failed" },
  { name: "mirrored iframe password", html: frameOf("transform:scaleX(-1);margin-left:620px", "<input type=password value=hunter2hunter2>"), change: ["void 0"], refusedAs: "mask-failed" },
  { name: "key appears and vanishes", html: "<p id=t>hello</p>", change: ["t.textContent = '" + KEY + "'", "t.textContent = 'hello'"] },
  { name: "two key halves joined by removing middle", html: "<p><b>sk-proj-A1b2C3d4</b><i id=m> and </i><b>E5f6G7h8I9j0K1l2</b></p>", change: ["window.gone = m; m.remove()"] },
  { name: "two key halves joined by CSS stylesheet", html: "<style>b{display:block}</style><style id=x></style><p id=t></p>", change: ["t.innerHTML = '<b>sk-proj</b><b>-A1b2C3d4E5f6G7h8I9j0</b>'", "x.textContent = 'b{display:inline}'"] },
  { name: "filled secret partial echo", html: "<p id=t>hello</p>", change: ["t.textContent = 'Password zebralamporbi is being typed'", "t.textContent = 'hello'"], filledSecrets: ["zebralamporbit"] },
  { name: "password field added and removed", html: "<main id=m></main>", change: ["m.innerHTML = '<input type=password value=hunter2>'", "m.replaceChildren()"] },
  { name: "iframe added dynamically", html: "<main id=m></main>", change: ["m.append(document.createElement('iframe'))"] },
  { name: "label turns into password label", html: "<label><span id=s>Nickname</span> <input name=nick value=hunter2></label>", change: ["s.textContent = 'Password'"] },
  { name: "closed shadow root attached and removed", html: "<div id=h></div>", change: ["window.gone = h; h.attachShadow({ mode: 'closed' }).innerHTML = '<p>" + KEY + "</p>'", "gone.remove()"] },
  { name: "closed shadow root emptied before roots found", html: "<div id=h></div><p id=t>1</p><script>window.r = h.attachShadow({ mode: 'closed' }); r.innerHTML = '<input type=password value=zebra-lamp-orbit>'</script>", beforeRoots: "t.textContent = r.firstChild.value; r.replaceChildren()", change: ["void 0"], secretAt: "t" },
  { name: "known shadow root mutated while detached before decision", html: "<main id=m><div id=h></div></main><script>window.k = h; window.r = h.attachShadow({ mode: 'closed' }); r.innerHTML = '<p>hello</p>'</script>", beforeDecision: "k.remove(); requestAnimationFrame(() => { r.innerHTML = '<p>" + KEY + "</p>'; requestAnimationFrame(() => m.append(k)); })", change: ["void 0"], secretAt: "r.firstChild" },
  { name: "form field shadows DOM method", html: "<form id=f><input name=getRootNode></form>", change: ["f.append('" + KEY + "')"] },
  { name: "CSS attr() exposes key via ::after", html: "<style>#t::after{content:attr(aria-label)}</style><p id=t></p>", change: ["t.setAttribute('aria-label', '" + KEY + "')", "t.removeAttribute('aria-label')"] },
  { name: "disguised text unmasked before decision", html: "<p id=t style='-webkit-text-security:disc'>hunter2hunter2</p>", beforeDecision: "t.style = ''; t.textContent = 'hunter2hunter2'", change: ["void 0"], secretAt: "t" },
  { name: "CSS escaped text-security copied and cleared", html: "<p id=h>one</p><p id=t>1</p>", beforeDecision: "h.textContent = 'zebra-lamp-orbit'; h.setAttribute('style', String.raw`-webkit-text-\\73 ecurity:disc`); t.textContent = h.textContent; h.textContent = ''; h.removeAttribute('style')", change: ["void 0"], secretAt: "t" },
  { name: "closed dialog password set, copied and cleared in one step", html: "<dialog><form id=f><input id=p type=password></form></dialog><p id=t>1</p>", change: ["p.value = 'zebra-lamp-orbit'; t.textContent = p.value; p.value = ''", "t.textContent = '1'"] },
  { name: "hidden csrf token copied before decision", html: "<form><input id=k type=hidden name=csrf_token value=Zx81kQ></form><p id=t>one</p>", beforeDecision: "t.textContent = 'Token ' + k.value", change: ["void 0"], secretAt: "t" },
  { name: "iframe navigated while masked", html: "<iframe id=f srcdoc='<p>map</p>'></iframe><p id=t>1</p>", keepFramesHidden: true, change: ["f.srcdoc = '<input name=cvc value=482913>'", "t.textContent = 'Code 482913'", "t.textContent = '1'"] },
  { name: "iframe added before install leaks cvc", html: "<main id=m></main><p id=t>1</p>", beforeInstall: "m.innerHTML = '<iframe srcdoc=\"<input name=cvc value=482913>\"></iframe>'", change: ["t.textContent = 'Code 482913'", "t.textContent = '1'"] },
  { name: "card number before Korean text", html: "<p id=t></p>", change: ["t.textContent = '4111 1111 1111 111\uc785\ub825'", "t.textContent = ''"] },
  { name: "partial DB URI and JWT typed", html: "<p id=t></p>", change: ["t.textContent = 'postgres://admin:S3cretPassw0rd99'", "t.textContent = ''"] },
  { name: "password field moved far by stylesheet", html: "<style id=s></style><input id=p type=password value=hunter2 style='position:absolute;left:0'>", change: ["s.textContent = '#p{margin-left:400px}'", "s.textContent = ''"] },
  { name: "scrolled OTP field filled and cleared", html: "<div style='height:3000px'>top</div><input id=e name=otp><div style='height:3000px'></div>", change: ["scrollTo(0, 2700); e.value = '482913'", "e.value = ''; scrollTo(0, 0)"] },
  { name: "page scrolls over iframe with password", html: "<div style='height:200px'></div><iframe srcdoc='<input type=password value=hunter2>'></iframe><div style='height:3000px'></div>", change: ["scrollTo(0, 150)"] },
];

describe("screenshots of pages that change while they are taken", { skip: TEST_CHROME === undefined ? "no Chrome or Chromium installed" : false }, () => {
  let page: HeadlessPage;
  before(async () => {
    page = await openHeadlessPage();
    await page.sendCommand("Page.enable");
  });
  after(async () => page?.close());

  const run = (expression: string) => page.sendCommand("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true });
  const change = async (script: string) => {
    const reply = (await run("{ " + script + " } new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(() => done(true))))")) as { exceptionDetails?: unknown };
    assert.equal(reply.exceptionDetails, undefined, JSON.stringify(reply.exceptionDetails));
  };
  const childFrameIds = async (): Promise<string[]> => {
    const { frameTree } = (await page.sendCommand("Page.getFrameTree")) as { frameTree: { childFrames?: Array<{ frame: { id: string } }> } };
    return (frameTree.childFrames ?? []).map((child) => child.frame.id);
  };
  const assertPaintedOver = async (redaction: CaptureRedaction, secretAt: string): Promise<void> => {
    const { data } = (await page.sendCommand("Page.captureScreenshot", { format: "png" })) as { data: string };
    const reply = (await run(`(() => { const range = document.createRange(); range.selectNodeContents(${secretAt}); const { x, y, width, height } = range.getBoundingClientRect(); return { x, y, width, height }; })()`)) as { result: { value: { x: number; y: number; width: number; height: number } } };
    const at = reply.result.value;
    assert.ok(at.width > 20 && at.height > 5, "the secret is on the page");
    const { width, rgba } = decodePngRgba(redaction.redactPng(Buffer.from(data, "base64")));
    for (let y = Math.ceil(at.y); y < at.y + at.height - 1; y += 1)
      for (let x = Math.ceil(at.x); x < at.x + at.width - 1; x += 1)
        assert.deepEqual([...rgba.slice((y * width + x) * 4, (y * width + x) * 4 + 3)], [0x80, 0x80, 0x80], `the secret shows at ${x},${y}`);
  };
  const capture = async (item: Case): Promise<unknown> => {
    const { frameTree } = (await page.sendCommand("Page.getFrameTree")) as { frameTree: { frame: { id: string } } };
    await page.sendCommand("Page.setDocumentContent", { frameId: frameTree.frame.id, html: "<!doctype html>" + item.html });
    await run(`scrollTo(0, 0); new Promise((done) => {
      const look = () => [...document.querySelectorAll("iframe")].every((frame) => frame.contentDocument?.readyState === "complete" && frame.contentDocument.body?.firstChild)
        ? requestAnimationFrame(() => done(true)) : requestAnimationFrame(look);
      requestAnimationFrame(look);
    })`);
    let redaction: CaptureRedaction | undefined;
    const hooks = new Map<string, string | undefined>([
      ["DOM.getFrameOwner", item.beforeFrame], ["Page.createIsolatedWorld", item.beforeInstall], ["DOM.getDocument", item.beforeRoots], ["].collect(", item.beforeRead], ["].apply(", item.beforeDecision],
    ].filter(([, script]) => script !== undefined) as Array<[string, string]>);
    let worlds = 0;
    const debuggee: RedactionDebuggee = {
      on: (event, listener) => page.on(event, listener as Parameters<HeadlessPage["on"]>[1]),
      off: (event, listener) => page.off(event, listener as Parameters<HeadlessPage["off"]>[1]),
      sendCommand: async (method, params, sessionId) => {
        if (method === "Page.createIsolatedWorld" && item.beforeChildInstall !== undefined && (worlds += 1) === 2) await change(item.beforeChildInstall);
        const expression = String((params as { expression?: unknown }).expression);
        for (const [at, script] of [...hooks])
          if (script !== undefined && (at === method || (method === "Runtime.evaluate" && expression.includes(at)))) {
            hooks.delete(at);
            await change(script);
          }
        return page.sendCommand(method, params as Record<string, unknown>, sessionId);
      },
    };
    try {
      redaction = await prepareCaptureRedaction({
        debuggee, tabId: "t", webContentsId: 1, log: () => undefined,
        ...(item.keepFramesHidden ? { keepHiddenFrameIds: await childFrameIds() } : {}),
        ...(item.filledSecrets ? { filledSecrets: item.filledSecrets } : {}),
        ...(item.exemption ? { exemption: item.exemption } : {}),
      });
      await redaction.verify();
      assert.equal(hooks.size, 0);
      for (const script of item.change) await change(script);
      await redaction.verify();
      if (item.secretAt !== undefined) await assertPaintedOver(redaction, item.secretAt);
      if (item.refusedAs !== undefined) redaction.redactPng(Buffer.from(((await page.sendCommand("Page.captureScreenshot", { format: "png" })) as { data: string }).data, "base64"));
      item.inspect?.(redaction, Buffer.from(((await page.sendCommand("Page.captureScreenshot", { format: "png" })) as { data: string }).data, "base64"));
      return undefined;
    } catch (error) {
      return error;
    } finally {
      await redaction?.cleanup();
    }
  };

  for (const item of PUBLIC)
    it("takes a public page: " + item.name, async () => {
      const refused = await capture(item);
      assert.equal(refused, undefined, String((refused as Error | undefined)?.cause ?? refused));
    });
  for (const item of SCALED)
    it("covers all of a password field, and little more, in a scaled iframe: " + item.name, async () => {
      const countOf = (png: Uint8Array, is: (r: number, g: number, b: number) => boolean): number => {
        const { rgba } = decodePngRgba(png);
        let count = 0;
        for (let at = 0; at < rgba.length; at += 4) if (is(rgba[at] ?? 0, rgba[at + 1] ?? 0, rgba[at + 2] ?? 0)) count += 1;
        return count;
      };
      const blue = (r: number, g: number, b: number): boolean => b > r + 40 && b > g + 40;
      const black = (r: number, g: number, b: number): boolean => r <= 4 && g <= 4 && b <= 4;
      const refused = await capture({ name: item.name, html: item.html(), change: ["void 0"], inspect: (redaction, png) => {
        assert.equal(countOf(png, blue), 0, "pre-paint blanking eliminates raw field leak");
        const field = countOf(png, black), masked = redaction.redactPng(png);
        assert.ok(field > 1_000);
        assert.equal(countOf(masked, blue), 0);
        const grey = countOf(masked, (r, g, b) => r === 0x80 && g === 0x80 && b === 0x80);
        assert.ok(grey < field * 1.2 + 200);
      } });
      assert.equal(refused, undefined, String((refused as Error | undefined)?.cause ?? refused));
    });
  it("judges a long run of punctuation in linear time", () => {
    const started = performance.now();
    changesAreHarmless({ fields: [], texts: [{ index: 0, text: "\u2500".repeat(50_000) + "a" }] }, []);
    assert.ok(performance.now() - started < 3_000);
  });
  for (const item of SECRET)
    it((item.secretAt === undefined ? "refuses: " : "refuses or paints over: ") + item.name, async () => {
      const refused = await capture(item);
      if (item.secretAt !== undefined && refused === undefined) return;
      assert.ok(refused instanceof PreviewCaptureRedactionError, String(refused));
      assert.equal(refused.reason, item.refusedAs ?? "verification-mismatch");
    });
});
