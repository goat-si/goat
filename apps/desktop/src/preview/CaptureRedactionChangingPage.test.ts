// Screenshots of pages that change while they are taken (#7091), in real headless Chrome: the page is frozen by the first
// check, changes once, paints, and the check after the pixels decides. A public page passes. A page that could have
// painted a secret is refused. Skipped when no Chrome or Chromium is installed.
import assert from "node:assert/strict";
import { after, before, describe, it } from "node:test";
import { openHeadlessPage, TEST_CHROME, type HeadlessPage } from "./automation/testing/headlessChrome.test.harness.ts";
import { prepareCaptureRedaction, type CaptureRedaction, type RedactionDebuggee } from "./CaptureRedaction.ts";
import { PreviewCaptureRedactionError } from "./ManagerErrors.ts";

const KEY = "sk-proj-A1b2C3d4E5f6G7h8I9j0K1l2M3n4";
const SPIN = "<style>@keyframes spin{to{transform:rotate(1turn)}}#spin{width:40px;height:40px;animation:spin 2s linear infinite}</style><div id=spin></div>";

interface Case {
  readonly name: string;
  readonly html: string;
  /** What the page does after the first check. Each entry is painted before the next one runs. */
  readonly change: ReadonlyArray<string>;
  readonly filledSecrets?: ReadonlyArray<string>;
  /** Runs while the capture is being set up, just before an iframe is shown: the first freeze is about to end. */
  readonly beforeFrame?: string;
}

const PUBLIC: ReadonlyArray<Case> = [
  { name: "text that ticks", html: "<p id=t>1 agent</p>", change: ["t.textContent = '2 agents'", "t.firstChild.data = '3 agents'"] },
  {
    name: "a waitlist form with an email field, a mailto link and a counter",
    html: '<form><input type=email name=email placeholder="you@example.com"><button>Join</button></form><a href="mailto:hi@example.com">hi@example.com</a><p id=t>1</p>',
    change: ["t.textContent = '2 people joined'"],
  },
  { name: "rows that come and go", html: "<ul id=l><li>one<li>two</ul>", change: ["l.insertAdjacentHTML('beforeend', '<li>three <b>new</b></li>'); l.firstChild.remove()"] },
  { name: "a block that stays", html: "<main id=m></main>", change: ["m.innerHTML = '<div><h2>Plans</h2><p>From 0 won</p></div>'"] },
  {
    name: "a slider that moves with its label",
    html: "<label>Agents <output id=o>1</output><input id=r type=range name=limit min=1 max=10 value=1></label>",
    change: ["r.value = 5; r.style.setProperty('--fill', '50%'); o.textContent = '5'"],
  },
  { name: "a placeholder typed letter by letter", html: "<input id=e type=email name=email>", change: ["e.placeholder = 'yo'", "e.placeholder = 'you@example.com'"] },
  { name: "titles and labels", html: "<div id=d title=a>hello</div>", change: ["d.title = 'b'; d.setAttribute('aria-label', 'c')"] },
  { name: "an animation a script starts", html: "<div id=b style='width:50px;height:50px;background:#08f'></div>", change: ["void b.animate([{ transform: 'none' }, { transform: 'translateX(300px)' }], 5000)"] },
  { name: "a style written while a CSS animation runs", html: SPIN + "<div id=b>box</div>", change: ["b.style.transform = 'translateX(200px)'", "b.style.transform = 'translateX(400px)'"] },
  {
    name: "a page that scrolls itself past an empty email field",
    html: "<div style='height:3000px'>top</div><input type=email name=email><div style='height:3000px'></div>",
    change: ["scrollTo(0, 2700)"],
  },
  { name: "an API page with an example key and a counter", html: "<pre>" + KEY + "</pre><p id=t>1</p>", change: ["t.textContent = '2 readers'"] },
  { name: "a block that is replaced with every tick", html: "<main id=m><div><p>1</p></div></main>", change: ["m.innerHTML = '<div><p>2</p></div>'", "m.innerHTML = '<div><p>3</p></div>'"] },
  { name: "the name React takes from an input and puts back", html: "<input id=e type=range name=limit value=1>", change: ["e.name = ''; e.setAttribute('value', '2'); e.name = 'limit'"] },
  { name: "text that ticks beside an iframe while it is set up", html: "<p id=t>1</p><iframe srcdoc='<p>map</p>'></iframe>", beforeFrame: "t.textContent = '2'", change: ["t.textContent = '3'", "t.textContent = '4'"] },
  { name: "a long number that counts", html: "<p id=t>1735000000</p>", change: ["t.textContent = '1735000001'"] },
  { name: "a moving page with a harmless iframe", html: SPIN + "<iframe srcdoc='<p>map</p>'></iframe><div id=b>box</div>", change: ["b.style.marginLeft = '200px'", "b.style.marginLeft = '400px'"] },
];

const SECRET: ReadonlyArray<Case> = [
  { name: "a key appears in text and goes away again", html: "<p id=t>hello</p>", change: ["t.textContent = '" + KEY + "'", "t.textContent = 'hello'"] },
  { name: "a key is added in a row and removed", html: "<ul id=l></ul>", change: ["l.innerHTML = '<li>" + KEY + "</li>'", "l.replaceChildren()"] },
  { name: "two halves of a key are joined by removing what was between them", html: "<p><b>sk-proj-A1b2C3d4</b><i id=m> and </i><b>E5f6G7h8I9j0K1l2</b></p>", change: ["window.gone = m; m.remove()"] },
  { name: "a key split over two added elements", html: "<p id=t></p>", change: ["t.innerHTML = '<b>sk-proj-A1b2C3d4</b><b>E5f6G7h8I9j0K1l2</b>'"] },
  { name: "an echo of a filled secret", html: "<p id=t>hello</p>", change: ["t.textContent = 'you typed correct-horse-battery'", "t.textContent = 'hello'"], filledSecrets: ["correct-horse-battery"] },
  { name: "a password field is added", html: "<main id=m></main>", change: ["m.innerHTML = '<input type=password value=hunter2>'"] },
  { name: "a password field is added and removed", html: "<main id=m></main>", change: ["m.innerHTML = '<input type=password value=hunter2>'", "m.replaceChildren()"] },
  { name: "an iframe is added", html: "<main id=m></main>", change: ["m.append(document.createElement('iframe'))"] },
  { name: "the label of a shown field turns into a password label", html: "<label><span id=s>Nickname</span> <input name=nick value=hunter2></label>", change: ["s.textContent = 'Password'"] },
  { name: "the placeholder of a shown field turns into a password hint", html: "<input id=e name=nick value=hunter2>", change: ["e.placeholder = 'Password'", "e.placeholder = ''"] },
  { name: "a shown field gets another value for one frame", html: "<input id=e name=note value=hello>", change: ["e.value = '" + KEY + "'", "e.value = 'hello'"] },
  { name: "a shown field becomes a password field", html: "<input id=e name=note value=hello>", change: ["e.type = 'password'", "e.type = 'text'"] },
  { name: "a slider becomes a text field", html: "<input id=e type=range value=1>", change: ["e.type = 'text'; e.value = '" + KEY + "'"] },
  {
    name: "a closed shadow root is added and removed",
    html: "<main id=m></main>",
    change: ["const h = document.createElement('div'); h.attachShadow({ mode: 'closed' }).innerHTML = '<p>" + KEY + "</p>'; m.append(h)", "m.replaceChildren()"],
  },
  { name: "a closed shadow root is attached to an element that was there", html: "<div id=h></div>", change: ["h.attachShadow({ mode: 'closed' }).innerHTML = '<p>" + KEY + "</p>'"] },
  { name: "a closed shadow root shows a key and is harmless when it is found", html: "<div id=h></div>", change: ["window.r = h.attachShadow({ mode: 'closed' }); r.innerHTML = '<p>" + KEY + "</p>'", "r.innerHTML = '<p>hello</p>'"] },
  { name: "a closed shadow root is attached to an element that is then removed", html: "<div id=h></div>", change: ["window.gone = h; h.attachShadow({ mode: 'closed' }).innerHTML = '<p>" + KEY + "</p>'", "gone.remove()"] },
  { name: "a closed shadow root deep in a block that is taken apart", html: "<main id=m></main>", change: ["m.innerHTML = '<section><div></div></section>'; m.querySelector('div').attachShadow({ mode: 'closed' }).innerHTML = '<p>" + KEY + "</p>'", "const s = m.firstChild; s.remove(); s.replaceChildren()"] },
  { name: "two halves of a key are joined by blanking what was between them", html: "<p><b>sk-proj-A1b2C3d4</b><i id=m> and </i><b>E5f6G7h8I9j0K1l2</b></p>", change: ["m.firstChild.data = ''"] },
  { name: "two halves of a key in blocks that become inline", html: "<style>.i b{display:inline}b{display:block}</style><p id=t></p>", change: ["t.innerHTML = '<b>sk-proj-A1b2C3d4</b><b>E5f6G7h8I9j0K1l2</b>'", "t.className = 'i'"] },
  { name: "a key typed letter by letter", html: "<p id=t></p>", change: ["t.textContent = 'sk-proj-A1b2|'", "t.textContent = ''"] },
  { name: "a card number typed letter by letter", html: "<p id=t></p>", change: ["t.textContent = '4242 4242 4242 42'", "t.textContent = ''"] },
  { name: "a filled secret typed letter by letter", html: "<p id=t></p>", change: ["t.textContent = 'correct-horse-b'", "t.textContent = ''"], filledSecrets: ["correct-horse-battery"] },
  { name: "a key in an attribute a stylesheet can show", html: "<style>#t::after{content:attr(aria-label)}</style><p id=t></p>", change: ["t.setAttribute('aria-label', '" + KEY + "')", "t.removeAttribute('aria-label')"] },
  { name: "a key appears while an iframe is set up", html: "<p id=t>1</p><iframe srcdoc='<p>map</p>'></iframe>", beforeFrame: "t.textContent = '" + KEY + "'", change: ["t.textContent = '3'"] },
  { name: "an empty code field further down is scrolled to", html: "<div style='height:3000px'>top</div><input id=e name=otp><div style='height:3000px'></div>", change: ["scrollTo(0, 2700); e.value = '482913'", "e.value = ''; scrollTo(0, 0)"] },
  { name: "text inside an editable element", html: "<div id=c contenteditable>draft</div>", change: ["c.firstChild.data = 'hunter2'"] },
  { name: "a masked key changes", html: "<p id=t>" + KEY + "</p>", change: ["t.textContent = 'plain'"] },
  { name: "a password field moves far", html: "<input id=p type=password value=hunter2 style='position:absolute;left:0'>", change: ["p.style.left = '400px'"] },
  { name: "a password field moves far for one frame, by a stylesheet", html: "<style id=s></style><input id=p type=password value=hunter2 style='position:absolute;left:0'>", change: ["s.textContent = '#p{margin-left:400px}'", "s.textContent = ''"] },
  { name: "text above a password field pushes it far", html: "<div id=t>x</div><input type=password value=hunter2>", change: ["t.innerHTML = 'a' + '<br>a'.repeat(12)", "t.textContent = 'x'"] },
  { name: "a key further down is scrolled into view and out", html: "<div style='height:3000px'>top</div><p>" + KEY + "</p><div style='height:3000px'></div>", change: ["scrollTo(0, 2700)", "scrollTo(0, 0)"] },
  { name: "a page scrolls over an iframe with a password", html: "<div style='height:200px'></div><iframe srcdoc='<input type=password value=hunter2>'></iframe><div style='height:3000px'></div>", change: ["scrollTo(0, 150)"] },
];

describe("screenshots of pages that change while they are taken", { skip: TEST_CHROME === undefined ? "no Chrome or Chromium installed" : false }, () => {
  let page: HeadlessPage;
  before(async () => {
    page = await openHeadlessPage();
    await page.sendCommand("Page.enable");
  });
  after(async () => page?.close());

  const run = (expression: string) => page.sendCommand("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true });
  /** Resolves after the change has been painted: two frames, as one may be under way. */
  const change = async (script: string) => {
    const reply = (await run("{ " + script + " } new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(() => done(true))))")) as { exceptionDetails?: unknown };
    assert.equal(reply.exceptionDetails, undefined, JSON.stringify(reply.exceptionDetails));
  };
  /** The check after the pixels: undefined when the screenshot may be used, else why not. */
  const capture = async (item: Case): Promise<unknown> => {
    const { frameTree } = (await page.sendCommand("Page.getFrameTree")) as { frameTree: { frame: { id: string } } };
    await page.sendCommand("Page.setDocumentContent", { frameId: frameTree.frame.id, html: "<!doctype html>" + item.html });
    // Painted, with its iframes loaded.
    await run(`scrollTo(0, 0); new Promise((done) => {
      const look = () => [...document.querySelectorAll("iframe")].every((frame) => frame.contentDocument?.readyState === "complete" && frame.contentDocument.body?.firstChild)
        ? requestAnimationFrame(() => done(true)) : requestAnimationFrame(look);
      requestAnimationFrame(look);
    })`);
    let redaction: CaptureRedaction | undefined;
    let beforeFrame = item.beforeFrame;
    const debuggee: RedactionDebuggee = {
      on: (event, listener) => page.on(event, listener as Parameters<HeadlessPage["on"]>[1]),
      off: (event, listener) => page.off(event, listener as Parameters<HeadlessPage["off"]>[1]),
      sendCommand: async (method, params, sessionId) => {
        if (method === "DOM.getFrameOwner" && beforeFrame !== undefined) {
          const script = beforeFrame;
          beforeFrame = undefined;
          await change(script);
        }
        return page.sendCommand(method, params as Record<string, unknown>, sessionId);
      },
    };
    try {
      redaction = await prepareCaptureRedaction({
        debuggee, tabId: "t", webContentsId: 1, log: () => undefined,
        ...(item.filledSecrets ? { filledSecrets: item.filledSecrets } : {}),
      });
      await redaction.verify();
      assert.equal(beforeFrame, undefined, "the iframe was shown");
      for (const script of item.change) await change(script);
      await redaction.verify();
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
  for (const item of SECRET)
    it("refuses: " + item.name, async () => {
      const refused = await capture(item);
      assert.ok(refused instanceof PreviewCaptureRedactionError, String(refused));
      assert.equal(refused.reason, "verification-mismatch");
    });
});
