// Screenshots of pages that change while they are taken (#7091), in real headless Chrome: the page is frozen by the first
// check, changes once, paints, and the check after the pixels decides. A public page passes. A page that could have
// painted a secret is refused. Skipped when no Chrome or Chromium is installed.
import assert from "node:assert/strict";
import { after, before, describe, it } from "node:test";
import { openHeadlessPage, TEST_CHROME, type HeadlessPage } from "./automation/testing/headlessChrome.test.harness.ts";
import { prepareCaptureRedaction, type CaptureRedaction, type RedactionDebuggee } from "./CaptureRedaction.ts";
import { changesAreHarmless } from "./captureRedactionDecide.ts";
import { captureExemption, type CaptureExemption } from "./captureRedactionPolicy.ts";
import { PreviewCaptureRedactionError } from "./ManagerErrors.ts";
import { decodePngRgba } from "./pngRedaction.ts";

const KEY = "sk-proj-A1b2C3d4E5f6G7h8I9j0K1l2M3n4";
const SPIN = "<style>@keyframes spin{to{transform:rotate(1turn)}}#spin{width:40px;height:40px;animation:spin 2s linear infinite}</style><div id=spin></div>";

const SCALED_CANVASES = `<p id=t>0</p><iframe style="width:600px;height:300px;transform:scale(.5);transform-origin:0 0" srcdoc="<canvas id=a width=200 height=100></canvas><canvas id=b width=200 height=100></canvas><p id=fps>0</p><script>let n = 0; (function draw() { n += 1; for (const c of [a, b]) { const x = c.getContext('2d'); x.fillStyle = 'hsl(' + n % 360 + ' 80% 50%)'; x.fillRect(n % 200, 0, 20, 100); c.style.opacity = n % 2 ? '1' : '.9'; } fps.textContent = 'frame ' + n; requestAnimationFrame(draw); })()</script>"></iframe><script>(() => { const at = t; let drawn = 0; (function tick() { at.textContent = ++drawn + " frames"; if (at.isConnected) requestAnimationFrame(tick); })(); })()</script>`;

interface Case {
  readonly name: string;
  readonly html: string;
  /** What the page does after the first check. Each entry is painted before the next one runs. */
  readonly change: ReadonlyArray<string>;
  readonly filledSecrets?: ReadonlyArray<string>;
  /** The person's setting shows this page as it is. */
  readonly exemption?: CaptureExemption;
  /** Runs while the capture is being set up, just before an iframe is shown: the first freeze is about to end. */
  readonly beforeFrame?: string;
  /** Runs after the page was read and before main's decision about it arrives. */
  readonly beforeDecision?: string;
  /**
   * The secret still stands on the page at the end: an expression for its Range or element. The capture may be accepted
   * then, with every pixel there painted over.
   */
  readonly secretAt?: string;
  /** Runs when the helper is in the page and before the shadow roots are found. */
  readonly beforeRoots?: string;
  /** Runs after the shadow roots were found and before the page is read. */
  readonly beforeRead?: string;
  /** Runs after the frames were listed and before the helper is installed. */
  readonly beforeInstall?: string;
  /** Runs when the helper is in the page and before it is in its iframe. */
  readonly beforeChildInstall?: string;
  /** Iframes stay masked, as on the retry after one of them navigated. */
  readonly keepFramesHidden?: boolean;
  /** Why it is refused, when that is not the check of the masks: the boxes cannot be placed on the picture. */
  readonly refusedAs?: "mask-failed";
  readonly inspect?: (redaction: CaptureRedaction, png: Buffer) => void;
}

/** A blue field on a page without blue: any blue left in the picture is a part of the field that shows. */
const BLUE_FIELD = "<body style=\"margin:0\"><input type=password value=hunter2hunter2 style=\"position:absolute;left:310px;top:90px;width:200px;height:60px;border:0;background:blue;color:blue\">";
const SCALED: ReadonlyArray<{ readonly name: string; readonly html: () => string }> = [
  { name: "half size", html: () => frameOf("transform:scale(.5)", BLUE_FIELD) },
  { name: "wider than high", html: () => frameOf("transform:scale(1.4,.6)", BLUE_FIELD) },
  { name: "the scale property", html: () => frameOf("scale:.75;translate:40px 30px", BLUE_FIELD) },
  { name: "a scaled parent", html: () => "<div style='transform:scale(.7);transform-origin:0 0;padding:30px'>" + frameOf("transform:scale(1.2)", BLUE_FIELD) + "</div>" },
  { name: "zoom", html: () => frameOf("zoom:.8", BLUE_FIELD) },
];

/** Every frame is shown as it is, but still read: GOAT filled these values somewhere. */
const shownAsItIs = (...values: ReadonlyArray<string>): CaptureExemption =>
  ({ ...captureExemption(() => ({ tab: false, origins: new Set(), values, forgot: false }), () => "off"), everything: () => false });

const PUBLIC: ReadonlyArray<Case> = [
  { name: "a page the setting shows as it is, with a key that comes before the decision and a field", html: "<input type=password value=hunter2hunter2><p id=t>1</p>", exemption: shownAsItIs("correct-horse-battery"), beforeRead: "t.textContent = '2'", beforeDecision: "t.textContent = '" + KEY + "'", change: ["t.textContent = '3'"], inspect: (redaction) => assert.equal(redaction.hasRects(), false) },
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
  { name: "an API page with an example key that stands still", html: "<pre>" + KEY + "</pre>", change: ["void 0"] },
  { name: "a counter on a page with a closed sign-in dialog", html: "<dialog><input type=password name=password></dialog><p id=t>1</p>", change: ["t.textContent = '2'"] },
  { name: "a counter beside a closed sign-in dialog that a script had cleared before", html: "<dialog><form id=f><input id=p type=password name=password></form></dialog><p id=t>1</p><script>p.value = 'x'; p.value = ''</script>", change: ["t.textContent = '2'", "p.value = ''; t.textContent = '3'"] },
  { name: "a page that is drawn at every frame beside a closed sign-in dialog", html: "<dialog><input type=password name=password></dialog>" + SPIN + "<p id=t>1</p>", change: ["t.textContent = '2'; t.style.width = '10px'", "t.textContent = '3'; t.style.width = '20px'", "t.textContent = '4'"] },
  { name: "words that only look like the start of a secret", html: "<p id=t></p>", change: ["t.textContent = 'Open http://localhost:3000'", "t.textContent = 'Use Bearer tokens'", "t.textContent = 'Basic plan \u002e.. sk-learn 1.5'", "t.textContent = 'Order 6000 0000'", "t.textContent = '2222 3333 people'", "t.textContent = 'npm_config_registry hf_hub_download(repo)'"] },
  { name: "a block that is replaced with every tick", html: "<main id=m><div><p>1</p></div></main>", change: ["m.innerHTML = '<div><p>2</p></div>'", "m.innerHTML = '<div><p>3</p></div>'"] },
  { name: "the name React takes from an input and puts back", html: "<input id=e type=range name=limit value=1>", change: ["e.name = ''; e.setAttribute('value', '2'); e.name = 'limit'"] },
  { name: "text that ticks beside an iframe while it is set up", html: "<p id=t>1</p><iframe srcdoc='<p>map</p>'></iframe>", beforeFrame: "t.textContent = '2'", change: ["t.textContent = '3'", "t.textContent = '4'"] },
  { name: "a long number that counts", html: "<p id=t>1735000000</p>", change: ["t.textContent = '1735000001'"] },
  { name: "a page with a hidden form token that scrolls", html: "<form><input type=hidden name=csrf_token value=Zx81kQ></form><div style='height:3000px'>top</div>", change: ["scrollTo(0, 900)"] },
  { name: "a list that is drawn again", html: "<main id=m></main>", change: ["m.innerHTML = '<div>row</div>'.repeat(300)", "m.innerHTML = '<div>line</div>'.repeat(300)"] },
  { name: "phone numbers and counts", html: "<p id=t></p>", change: ["t.textContent = 'Call 415-555-2671'", "t.textContent = '51234567'"] },
  { name: "a button that counts down", html: "<input id=e type=submit name=go value='Join (3)'>", change: ["e.value = 'Join (2)'", "e.value = 'Join (1)'"] },
  { name: "a web component that is added", html: "<main id=m></main>", change: ["const c = document.createElement('div'); c.attachShadow({ mode: 'open' }).innerHTML = '<p>New</p>'; m.append(c)"] },
  { name: "a slider that moves while the capture is set up", html: "<input id=r type=range name=limit min=1 max=10 value=1><p id=t>1</p>", beforeDecision: "r.value = 4", change: ["r.value = 5; t.textContent = '5'"] },
  { name: "text that ticks at every frame from before the capture on", html: "<p id=t>0</p><script>(() => { const at = t; let drawn = 0; (function tick() { at.textContent = 'frame ' + ++drawn; if (at.isConnected) requestAnimationFrame(tick); })(); })()</script>", beforeRead: "void 0", beforeDecision: "void 0", change: ["void 0", "void 0"] },
  {
    name: "a scaled iframe of the same site with two canvases and a counter drawn at every frame",
    html: SCALED_CANVASES,
    beforeRead: "void 0",
    beforeDecision: "void 0",
    change: ["void 0", "void 0"],
  },
  { name: "a progress bar that is drawn with its text at every frame", html: "<style>.on{color:green}</style><div id=b style='width:0;height:9px;background:#08f'></div><p id=t>0</p><script>(() => { const at = t, bar = b; let n = 0; (function f() { n += 1; at.textContent = n + '%'; at.className = n % 2 ? 'on' : ''; bar.style.width = (n % 200) + 'px'; if (at.isConnected) requestAnimationFrame(f); })(); })()</script>", beforeRead: "void 0", beforeDecision: "void 0", change: ["void 0", "void 0"] },
  { name: "text that changes before the page is read and before the decision", html: "<p id=t>1</p>", beforeRead: "t.textContent = '2'", beforeDecision: "t.textContent = '3'", change: ["t.textContent = '4'"] },
  { name: "a moving page with a harmless iframe", html: SPIN + "<iframe srcdoc='<p>map</p>'></iframe><div id=b>box</div>", change: ["b.style.marginLeft = '200px'", "b.style.marginLeft = '400px'"] },
];

/** A page that changes text at every frame, from before the capture on. */
const TICKING = "<output id=clock>0</output><script>(() => { const at = clock; let drawn = 0; (function tick() { at.textContent = 'frame ' + ++drawn; if (at.isConnected) requestAnimationFrame(tick); })(); })()</script>";
const frameOf = (style: string, inside: string): string => "<iframe id=f style='border:7px solid red;padding:5px;width:600px;height:200px;transform-origin:0 0;" + style + "' srcdoc='" + inside + "'></iframe>";

const SECRET: ReadonlyArray<Case> = [
  { name: "a value GOAT filled shows up before the decision on a page the setting shows as it is", html: "<p id=t>1</p>", exemption: shownAsItIs("correct-horse-battery"), beforeDecision: "t.textContent = 'you typed correct-horse-battery'", change: ["void 0"], secretAt: "t" },
  { name: "a password field beside text that ticks at every frame", html: TICKING + "<input type=password value=hunter2hunter2>", beforeRead: "void 0", beforeDecision: "void 0", change: ["void 0"] },
  { name: "a password field in an iframe beside text that ticks at every frame", html: TICKING + "<iframe srcdoc='<input type=password value=hunter2hunter2>'></iframe>", beforeRead: "void 0", beforeDecision: "void 0", change: ["void 0"] },
  { name: "a key that shows up in a scaled iframe that ticks", html: SCALED_CANVASES, beforeRead: "void 0", change: ["const p = document.createElement('p'); p.textContent = '" + KEY + "'; document.querySelector('iframe').contentDocument.body.append(p)"] },
  { name: "a password copied from an iframe that is emptied while another text ticks", html: TICKING + "<p id=t>1</p><iframe id=f srcdoc='<div><input type=password value=zebra-lamp-orbit></div><p>map</p>'></iframe>", beforeChildInstall: "t.textContent = f.contentDocument.querySelector('input').value; f.contentDocument.querySelector('div').remove()", change: ["void 0"] },
  { name: "a password field in an iframe that is turned", html: frameOf("transform:rotate(12deg)", "<input type=password value=hunter2hunter2>"), change: ["void 0"], refusedAs: "mask-failed" },
  { name: "an iframe with a password field is mirrored for a moment", html: frameOf("margin-left:0", "<input type=password value=hunter2hunter2>"), change: ["f.style.transformOrigin = '50% 50%'; f.style.transform = 'scaleX(-1)'", "f.style.transform = ''"] },
  { name: "a password field in an iframe that is mirrored", html: frameOf("transform:scaleX(-1);margin-left:620px", "<input type=password value=hunter2hunter2>"), change: ["void 0"], refusedAs: "mask-failed" },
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
  { name: "a known shadow root changes while its host is out of the page", html: "<main id=m><div id=h></div></main><script>window.k = h; window.r = h.attachShadow({ mode: 'closed' }); r.innerHTML = '<p>hello</p>'</script>", change: ["k.remove()", "r.innerHTML = '<p>" + KEY + "</p>'", "m.append(k)", "k.remove()"] },
  { name: "a known shadow root changes out of the page before the decision", html: "<main id=m><div id=h></div></main><script>window.k = h; window.r = h.attachShadow({ mode: 'closed' }); r.innerHTML = '<p>hello</p>'</script>", beforeDecision: "k.remove(); requestAnimationFrame(() => { r.innerHTML = '<p>" + KEY + "</p>'; requestAnimationFrame(() => m.append(k)); })", change: ["void 0"], secretAt: "r.firstChild" },
  { name: "a form whose field hides a DOM method", html: "<form id=f><input name=getRootNode></form>", change: ["f.append('" + KEY + "')"] },
  { name: "a form whose field hides a DOM method, in a batch with other text", html: "<form id=f>Results: <output id=n>3</output><input name=contains></form><p id=t>1</p>", change: ["n.textContent = '4'; f.append(' found')", "t.className = 'x'; t.textContent = '" + KEY + "'", "t.textContent = '1'"] },
  { name: "an element that comes from an iframe", html: "<main id=m></main><iframe id=f srcdoc='<div id=d><p>hello</p></div>'></iframe>", change: ["window.d = f.contentDocument.getElementById('d'); d.remove()", "d.firstChild.textContent = '" + KEY + "'", "m.append(d)", "d.remove()"] },
  { name: "disguised text is shown plain before the decision", html: "<p id=t style='-webkit-text-security:disc'>hunter2hunter2</p>", beforeDecision: "t.style = ''; t.textContent = 'hunter2hunter2'", change: ["void 0"], secretAt: "t" },
  { name: "disguised text is replaced by plain text while an iframe is set up", html: "<div id=w><p style='-webkit-text-security:disc'>hunter2hunter2</p></div><iframe srcdoc='<p>map</p>'></iframe>", beforeFrame: "w.innerHTML = '<p>hunter2hunter2</p>'", change: ["void 0"], secretAt: "w.firstChild" },
  { name: "a password field is replaced by its value while an iframe is set up", html: "<div id=w><input type=password value=hunter2hunter2></div><iframe srcdoc='<p>map</p>'></iframe>", beforeFrame: "w.replaceChildren(); requestAnimationFrame(() => { w.innerHTML = '<span>hunter2hunter2</span>'; })", change: ["void 0"], secretAt: "w.firstChild" },
  { name: "the value of a password field is copied into text", html: "<input id=p type=password value=hunter2hunter2><p id=t>1</p>", change: ["t.textContent = p.value", "t.textContent = '1'"] },
  { name: "a database address typed letter by letter", html: "<p id=t></p>", change: ["t.textContent = 'postgres://admin:S3cretPassw0rd99'", "t.textContent = ''"] },
  { name: "a JSON password typed letter by letter", html: "<p id=t></p>", change: ["t.textContent = '{\"password\": \"S3cretPassw0rd99'", "t.textContent = ''"] },
  { name: "a token typed up to its signature", html: "<p id=t></p>", change: ["t.textContent = 'eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0'", "t.textContent = ''"] },
  { name: "half a key with text after it", html: "<p id=t></p>", change: ["t.textContent = 'Your key sk-proj-A1b2C3d is ready'", "t.textContent = ''"] },
  { name: "half a key with punctuation after it", html: "<p id=t></p>", change: ["t.textContent = '(sk-proj-A1b2C3d\u2026)'", "t.textContent = ''"] },
  { name: "a key in a value a stylesheet can show", html: "<style>#t::after{content:attr(value)}</style><ul><li id=t></ul>", change: ["t.setAttribute('value', '" + KEY + "')", "t.removeAttribute('value')"] },
  { name: "two halves of a key joined by hiding what was between them", html: "<p><b>sk-proj-A1b2C3d4</b><i id=m> and </i><b>E5f6G7h8I9j0K1l2</b></p>", change: ["m.hidden = true"] },
  { name: "a label that turns into a password label before the decision", html: "<label><span id=s>Nickname</span> <input name=nick value=hunter2></label>", beforeDecision: "s.textContent = 'Password'", change: ["document.querySelector('input').style.marginLeft = '400px'"] },
  { name: "an editable element that stops being one while an iframe is set up", html: "<div id=c contenteditable aria-label=Password>hunter2hunter2</div><iframe srcdoc='<p>map</p>'></iframe>", beforeFrame: "c.removeAttribute('contenteditable')", change: ["void 0"], secretAt: "c" },
  { name: "a shadow root whose host leaves before the page is read and comes back", html: "<main id=m><div id=h></div></main><script>window.k = h; h.attachShadow({ mode: 'closed' }).innerHTML = '<p>" + KEY + "</p>'</script>", beforeRead: "k.remove()", change: ["m.append(k)", "k.remove()"] },
  { name: "a card code is copied into text", html: "<input id=c name=cvc autocomplete=cc-csc value=482><p id=t>1</p>", change: ["t.textContent = 'Code ' + c.value", "t.textContent = '1'"] },
  { name: "a password was copied into text before the page is read", html: "<input id=p type=password value=zebra-lamp-orbit><p id=t>1</p>", beforeRead: "t.textContent = p.value", change: ["void 0"], secretAt: "t" },
  { name: "a card code was copied into text before the page is read", html: "<input id=p name=cvc value=482><p id=t>1</p>", beforeRead: "t.textContent = 'Code ' + p.value", change: ["void 0"], secretAt: "t" },
  { name: "a password field was replaced by its value before the page is read", html: "<main id=m><input type=password value=zebra-lamp-orbit></main>", beforeRead: "m.innerHTML = '<p>zebra-lamp-orbit</p>'", change: ["void 0"], secretAt: "m.firstChild" },
  { name: "a key is typed before the page is read", html: "<p id=t>1</p>", beforeRead: "t.textContent = 'sk-proj-A1b2C3d'", change: ["void 0"], secretAt: "t" },
  { name: "a password in an iframe was copied into the page before it is read", html: "<p id=t>1</p><iframe id=f srcdoc='<input type=password value=zebra-lamp-orbit>'></iframe>", beforeRead: "t.textContent = f.contentDocument.querySelector('input').value", change: ["void 0"], secretAt: "t" },
  { name: "a password field goes before the page is read and shows up as text", html: "<main id=m><input type=password value=zebra-lamp-orbit></main><p id=t>1</p>", beforeRead: "m.replaceChildren()", change: ["t.textContent = 'zebra-lamp-orbit'", "t.textContent = '1'"] },
  { name: "a password field comes and goes before the decision and shows up as text", html: "<main id=m></main><p id=t>1</p>", beforeDecision: "m.innerHTML = '<input type=password value=zebra-lamp-orbit>'; requestAnimationFrame(() => m.replaceChildren())", change: ["t.textContent = 'zebra-lamp-orbit'", "t.textContent = '1'"] },
  { name: "a closed dialog gets a password and goes while an iframe is set up", html: "<dialog id=d><input id=p type=password></dialog><p id=t>1</p><iframe srcdoc='<p>map</p>'></iframe>", beforeFrame: "p.value = 'zebra-lamp-orbit'; p.dispatchEvent(new Event('input', { bubbles: true })); requestAnimationFrame(() => d.remove())", change: ["t.textContent = 'zebra-lamp-orbit'", "t.textContent = '1'"] },
  { name: "a closed dialog gets a password for a moment while an iframe is set up", html: "<dialog><input id=p type=password></dialog><p id=t>1</p><iframe srcdoc='<p>map</p>'></iframe>", beforeFrame: "p.value = 'zebra-lamp-orbit'; t.textContent = p.value; requestAnimationFrame(() => { p.value = ''; })", change: ["void 0"], secretAt: "t" },
  { name: "a code from an iframe that came after the frames were listed", html: "<main id=m></main><p id=t>1</p>", beforeInstall: "m.innerHTML = '<iframe srcdoc=\"<input name=cvc value=482913>\"></iframe>'", change: ["t.textContent = 'Code 482913'", "t.textContent = '1'"] },
  { name: "a code from an iframe that came before the decision", html: "<main id=m></main><p id=t>1</p>", beforeDecision: "m.innerHTML = '<iframe srcdoc=\"<input name=cvc value=482913>\"></iframe>'", change: ["t.textContent = 'Code 482913'", "t.textContent = '1'"] },
  { name: "a code from an iframe that navigated while it stayed masked", html: "<iframe id=f srcdoc='<p>map</p>'></iframe><p id=t>1</p>", keepFramesHidden: true, change: ["f.srcdoc = '<input name=cvc value=482913>'", "t.textContent = 'Code 482913'", "t.textContent = '1'"] },
  { name: "a card number typed after a dash", html: "<p id=t></p>", change: ["t.textContent = 'Visa-411111111111111'", "t.textContent = ''"] },
  { name: "a grouped card number typed after a dash", html: "<p id=t></p>", change: ["t.textContent = 'Visa-4111 1111 1111 111'", "t.textContent = ''"] },
  { name: "half a filled secret inside a sentence", html: "<p id=t></p>", change: ["t.textContent = 'Password zebralamporbi is being typed'", "t.textContent = ''"], filledSecrets: ["zebralamporbit"] },
  { name: "an open dialog is emptied and closed after its password was copied, before the page is read", html: "<dialog id=box open><input id=p type=password value=zebra-lamp-orbit></dialog><p id=t>1</p>", beforeRead: "t.textContent = p.value; p.value = ''; box.close()", change: ["void 0"], secretAt: "t" },
  { name: "an open dialog is emptied and closed before the page is read, and its password shows up later", html: "<dialog id=box open><input id=p type=password value=zebra-lamp-orbit></dialog><p id=t>1</p>", beforeRead: "p.value = ''; box.close()", change: ["t.textContent = 'zebra-lamp-orbit'", "t.textContent = '1'"] },
  { name: "a form is reset and hidden after its password was copied, before the page is read", html: "<style>.off{display:none}</style><form id=f><input id=p type=password></form><p id=t>1</p><script>p.value = 'zebra-lamp-orbit'</script>", beforeRead: "t.textContent = p.value; f.reset(); f.className = 'off'", change: ["void 0"], secretAt: "t" },
  { name: "disguised text is copied and removed before the page is read", html: "<p id=h style='-webkit-text-security:disc'>zebra-lamp-orbit</p><p id=t>1</p>", beforeRead: "t.textContent = h.textContent; h.remove()", change: ["void 0"], secretAt: "t" },
  { name: "a component with a password is copied and removed before the page is read", html: "<div id=h></div><p id=t>1</p><script>h.attachShadow({ mode: 'open' }).innerHTML = '<input type=password value=zebra-lamp-orbit>'</script>", beforeRead: "t.textContent = h.shadowRoot.querySelector('input').value; h.remove()", change: ["void 0"], secretAt: "t" },
  { name: "a dialog in an iframe is emptied and closed after its password was copied", html: "<p id=t>1</p><iframe id=f srcdoc='<dialog open><input type=password value=zebra-lamp-orbit></dialog><p>map</p>'></iframe>", beforeRead: "{ const w = f.contentDocument, p = w.querySelector('input'); t.textContent = p.value; p.value = ''; w.querySelector('dialog').close(); }", change: ["void 0"], secretAt: "t" },
  { name: "a dialog in an iframe is emptied and closed, and its password shows up later", html: "<p id=t>1</p><iframe id=f srcdoc='<dialog open><input type=password value=zebra-lamp-orbit></dialog><p>map</p>'></iframe>", beforeRead: "{ const w = f.contentDocument; w.querySelector('input').value = ''; w.querySelector('dialog').close(); }", change: ["t.textContent = 'zebra-lamp-orbit'", "t.textContent = '1'"] },
  { name: "a closed shadow root is emptied after its password was copied", html: "<div id=h></div><p id=t>1</p><script>window.r = h.attachShadow({ mode: 'closed' }); r.innerHTML = '<input type=password value=zebra-lamp-orbit>'</script>", beforeRead: "t.textContent = r.firstChild.value; r.replaceChildren()", change: ["void 0"], secretAt: "t" },
  { name: "a closed dialog gets a password that is copied and cleared before the decision", html: "<dialog><input id=p type=password></dialog><p id=t>1</p>", beforeDecision: "p.value = 'zebra-lamp-orbit'; t.textContent = p.value; requestAnimationFrame(() => { p.value = ''; })", change: ["void 0"], secretAt: "t" },
  ...(["beforeRead", "beforeDecision"] as const).map((when): Case => ({ name: "a closed dialog gets a password that is copied and cleared in one step, " + when, html: "<dialog><input id=p type=password></dialog><p id=t>1</p>", [when]: "p.value = 'zebra-lamp-orbit'; t.textContent = p.value; p.value = ''", change: ["void 0"], secretAt: "t" })),
  { name: "a closed dialog in an iframe gets a password that is copied and cleared in one step", html: "<p id=t>1</p><iframe id=f srcdoc='<dialog><input type=password></dialog><p>map</p>'></iframe>", beforeRead: "{ const p = f.contentDocument.querySelector('input'); p.value = 'zebra-lamp-orbit'; t.textContent = p.value; p.value = ''; }", change: ["void 0"], secretAt: "t" },
  ...([
    ["set, copied and cleared", "", "p.value = 'zebra-lamp-orbit'; t.textContent = p.value; p.value = ''"],
    ["set, copied and cleared again", "p.value = 'x'; p.value = ''", "p.value = 'zebra-lamp-orbit'; t.textContent = p.value; p.value = ''"],
    ["set, copied and reset with its form", "", "p.value = 'zebra-lamp-orbit'; t.textContent = p.value; f.reset()"],
    ["set, copied and cleared through its attribute", "", "p.setAttribute('value', 'zebra-lamp-orbit'); t.textContent = p.value; p.removeAttribute('value')"],
    ["set, copied and removed", "", "p.value = 'zebra-lamp-orbit'; t.textContent = p.value; p.remove()"],
  ] as const).map(([name, earlier, script]): Case => ({ name: "after the decision a password in a closed dialog is " + name + " in one step", html: "<dialog><form id=f><input id=p type=password></form></dialog><p id=t>1</p><script>" + earlier + "</script>", change: [script, "t.textContent = '1'"] })),
  { name: "after the decision a code in a closed dialog is copied in one step, on a page whose form hides a name of the document", html: "<form name=implementation></form><dialog><input id=p type=number name=otp></dialog><p id=t>1</p>", change: ["p.value = '482913'; t.textContent = 'Code ' + p.value; p.value = ''", "t.textContent = '1'"] },
  { name: "after the decision a password in a closed dialog of a component is copied in one step", html: "<div id=h></div><p id=t>1</p><script>window.r = h.attachShadow({ mode: 'closed' }); r.innerHTML = '<dialog><input type=password></dialog>'; r.querySelector('input').value = 'x'; r.querySelector('input').value = ''</script>", change: ["{ const p = r.querySelector('input'); p.value = 'zebra-lamp-orbit'; t.textContent = p.value; p.value = ''; }", "t.textContent = '1'"] },
  { name: "after the decision a password in a closed dialog of an iframe is copied into the page in one step", html: "<p id=t>1</p><iframe id=f srcdoc='<dialog><input type=password></dialog><p>map</p>'></iframe>", change: ["{ const p = f.contentDocument.querySelector('input'); p.value = 'zebra-lamp-orbit'; t.textContent = p.value; p.value = ''; }", "t.textContent = '1'"] },
  { name: "after the decision a password in a field that asks for none is copied in one step", html: "<input id=p placeholder='Do not write your password here'><p id=t>1</p>", change: ["p.value = 'zebra-lamp-orbit'; t.textContent = p.value; p.value = ''", "t.textContent = '1'"] },
  { name: "a form token that is not drawn is copied before the decision", html: "<form><input id=k type=hidden name=csrf_token value=Zx81kQ></form><p id=t>one</p>", beforeDecision: "t.textContent = 'Token ' + k.value", change: ["void 0"], secretAt: "t" },
  { name: "a password from an iframe is copied before the decision and again elsewhere after it", html: "<p id=t>1</p><p id=u>2</p><iframe id=f srcdoc='<input type=password value=zebra-lamp-orbit>'></iframe>", beforeDecision: "t.textContent = f.contentDocument.querySelector('input').value", beforeFrame: "u.textContent = t.textContent", change: ["void 0"], secretAt: "u" },
  { name: "text is disguised by a class, copied and removed in one step", html: "<style>.dots{-webkit-text-security:disc}</style><p id=h>one</p><p id=t>1</p>", beforeDecision: "h.textContent = 'zebra-lamp-orbit'; h.className = 'dots'; t.textContent = h.textContent; h.textContent = ''; h.className = ''", change: ["void 0"], secretAt: "t" },
  ...["-webkit-text-security:disc", "-WEBKIT-TEXT-SECURITY:disc", "-webkit-text-\\73 ecurity:disc"].map((style): Case => ({ name: "text is disguised by its style, copied and removed in one step: " + style, html: "<p id=h>one</p><p id=t>1</p>", beforeDecision: "h.textContent = 'zebra-lamp-orbit'; h.setAttribute('style', String.raw`" + style + "`); t.textContent = h.textContent; h.textContent = ''; h.removeAttribute('style')", change: ["void 0"], secretAt: "t" })),
  ...([
    ["a form token is copied and removed", "<input type=hidden name=csrf_token value=zebra-lamp-orbit>", "t.textContent = p.value; p.remove()"],
    ["an empty password field is filled, copied and removed", "<dialog><input type=password></dialog>", "p.value = 'zebra-lamp-orbit'; t.textContent = p.value; p.remove()"],
    ["an empty password field is filled, copied, cleared and becomes a text field", "<dialog><input type=password></dialog>", "p.value = 'zebra-lamp-orbit'; t.textContent = p.value; p.value = ''; p.type = 'text'"],
  ] as const).map(([name, field, script]): Case => ({ name: name + " in an iframe before the helper is in it", html: "<p id=t>1</p><iframe id=f srcdoc='<div>" + field + "</div><p>map</p>'></iframe>", beforeChildInstall: "{ const p = f.contentDocument.querySelector('input'); " + script + "; }", change: ["void 0"], secretAt: "t" })),
  ...["", "display:none"].map((style): Case => ({ name: "a password in a field that asks for none is copied and cleared in one step " + style, html: "<input id=p placeholder='Do not write your password here' style='" + style + "'><p id=t>1</p>", beforeDecision: "p.value = 'zebra-lamp-orbit'; t.textContent = p.value; p.value = ''", change: ["void 0"], secretAt: "t" })),
  { name: "disguised text comes, is copied and goes in one step", html: "<main id=m></main><p id=t>1</p>", beforeDecision: "m.innerHTML = '<span style=\"-webkit-text-security:disc\">zebra-lamp-orbit</span>'; t.textContent = m.textContent; m.replaceChildren()", change: ["void 0"], secretAt: "t" },
  { name: "text is disguised by a class for a moment, copied and removed", html: "<style>.dots{-webkit-text-security:disc}</style><p id=h>one</p><p id=t>1</p>", beforeDecision: "h.className = 'dots'; h.textContent = 'zebra-lamp-orbit'; requestAnimationFrame(() => { t.textContent = h.textContent; h.textContent = ''; h.className = ''; })", change: ["void 0"], secretAt: "t" },
  { name: "an iframe with a password field gets another scale in the same box for a moment", html: "<iframe id=f style='border:0;width:600px;height:200px;transform-origin:0 0' srcdoc='<input type=password value=hunter2hunter2>'></iframe>", change: ["f.style.cssText += ';width:1200px;height:400px;transform:scale(.5)'", "f.style.cssText += ';width:600px;height:200px;transform:none'"] },
  { name: "an iframe is emptied after its password was copied, before the helper is in it", html: "<p id=t>1</p><iframe id=f srcdoc='<div><input type=password value=zebra-lamp-orbit></div><p>map</p>'></iframe>", beforeChildInstall: "t.textContent = f.contentDocument.querySelector('input').value; f.contentDocument.querySelector('div').remove()", change: ["void 0"], secretAt: "t" },
  { name: "a card number typed after a word that ends in a digit", html: "<p id=t></p>", change: ["t.textContent = 'order1-411111111111111'", "t.textContent = ''"] },
  { name: "a grouped card number typed after a word that ends in a digit", html: "<p id=t></p>", change: ["t.textContent = 'order1-4111 1111 1111 111'", "t.textContent = ''"] },
  { name: "a card number before an underscore cursor", html: "<p id=t></p>", change: ["t.textContent = '411111111111111_'", "t.textContent = ''"] },
  { name: "a grouped card number before an underscore cursor", html: "<p id=t></p>", change: ["t.textContent = '4111-1111-1111-111_'", "t.textContent = ''"] },
  { name: "a card number in a path", html: "<p id=t></p>", change: ["t.textContent = '/pay/411111111111111/next'", "t.textContent = ''"] },
  { name: "an access key before an underscore cursor", html: "<p id=t></p>", change: ["t.textContent = 'AKIAIOSFODNN7EXAMPL_'", "t.textContent = ''"] },
  { name: "two halves of a key joined by a class on the element before it", html: "<style>b{display:block}.i + p b{display:inline}</style><i id=x></i><p id=t></p>", change: ["t.innerHTML = '<b>sk-proj</b><b>-A1b2C3d4E5f6G7h8I9j0</b>'", "x.className = 'i'"] },
  { name: "two halves of a key joined by a class further away", html: "<style>b{display:block}body:has(.i) p b{display:inline}</style><i id=x></i><p id=t></p>", change: ["t.innerHTML = '<b>sk-proj</b><b>-A1b2C3d4E5f6G7h8I9j0</b>'", "x.className = 'i'"] },
  { name: "two halves of a key joined by a checkbox", html: "<style>b{display:block}:checked + p b{display:inline}</style><input id=x type=checkbox><p id=t></p>", change: ["t.innerHTML = '<b>sk-proj</b><b>-A1b2C3d4E5f6G7h8I9j0</b>'", "x.checked = true"] },
  { name: "two halves of a key joined by an attribute nothing watches", html: "<style>b{display:block}[data-i] + p b{display:inline}</style><i id=x></i><p id=t></p>", change: ["t.innerHTML = '<b>sk-proj</b><b>-A1b2C3d4E5f6G7h8I9j0</b>'", "x.dataset.i = '1'"] },
  { name: "two halves of a key joined by a stylesheet edit", html: "<style>b{display:block}</style><style id=x></style><p id=t></p>", change: ["t.innerHTML = '<b>sk-proj</b><b>-A1b2C3d4E5f6G7h8I9j0</b>'", "x.textContent = 'b{display:inline}'"] },
  { name: "a password label that starts to describe a field", html: "<label id=l>Nick</label> <input id=t name=nick value=zebra-lamp-orbit>", change: ["l.textContent = 'Password'", "l.htmlFor = 't'"] },
  { name: "a card number right before a sign", html: "<p id=t></p>", change: ["t.textContent = '411111111111111#'", "t.textContent = ''"] },
  { name: "a card number right before Korean text", html: "<p id=t></p>", change: ["t.textContent = '4111 1111 1111 111\uc785\ub825'", "t.textContent = ''"] },
  { name: "a closed shadow root is emptied before it is found", html: "<div id=h></div><p id=t>1</p><script>window.r = h.attachShadow({ mode: 'closed' }); r.innerHTML = '<input type=password value=zebra-lamp-orbit>'</script>", beforeRoots: "t.textContent = r.firstChild.value; r.replaceChildren()", change: ["void 0"], secretAt: "t" },
  { name: "two halves of a key in an added component joined by an attribute of its host", html: "<main id=m></main>", change: ["window.k = document.createElement('div'); k.attachShadow({ mode: 'open' }).innerHTML = '<style>b{display:block}:host([data-i]) b{display:inline}</style><p><b>sk-proj</b><b>-A1b2C3d4E5f6G7h8I9j0</b></p>'; m.append(k)", "k.dataset.i = '1'"] },
  { name: "two halves of a key in an added component joined by a class of its host", html: "<main id=m></main>", change: ["window.k = document.createElement('div'); k.attachShadow({ mode: 'open' }).innerHTML = '<style>b{display:block}:host(.i) b{display:inline}</style><p><b>sk-proj</b><b>-A1b2C3d4E5f6G7h8I9j0</b></p>'; m.append(k)", "k.className = 'i'"] },
  { name: "two halves of a key in an added component joined by a class of the page", html: "<main id=m></main>", change: ["window.k = document.createElement('div'); k.attachShadow({ mode: 'open' }).innerHTML = '<style>b{display:block}:host-context(.i) b{display:inline}</style><p><b>sk-proj</b><b>-A1b2C3d4E5f6G7h8I9j0</b></p>'; m.append(k)", "document.body.className = 'i'"] },
  { name: "a dashed card number right before a sign and a word", html: "<p id=t></p>", change: ["t.textContent = '4111-1111-1111-111#left'", "t.textContent = ''"] },
  { name: "a password typed during the capture is copied into text", html: "<input id=p type=password><p id=t>1</p>", change: ["p.value = 'zebra-lamp-orbit'; t.textContent = p.value", "t.textContent = '1'"] },
  { name: "a password typed into a closed dialog is copied into text", html: "<dialog><input id=p type=password></dialog><p id=t>1</p>", change: ["p.value = 'zebra-lamp-orbit'; t.textContent = p.value", "p.value = ''; t.textContent = '1'"] },
  { name: "a code in an iframe is copied into the page", html: "<iframe id=f srcdoc='<input name=cvc autocomplete=cc-csc value=482>'></iframe><p id=t>1</p>", change: ["t.textContent = 'Code ' + f.contentDocument.querySelector('input').value", "t.textContent = '1'"] },
  { name: "an American Express number typed letter by letter", html: "<p id=t></p>", change: ["t.textContent = '3782 822463 1000'", "t.textContent = ''"] },
  { name: "a database address inside code", html: "<p id=t></p>", change: ["t.textContent = 'connect(\"postgres://admin:S3cretPassw0rd99\",{ssl:true})'", "t.textContent = ''"] },
  { name: "half a key inside code", html: "<p id=t></p>", change: ["t.textContent = 'f(\"sk-proj-A1b2C3d\",{a:1})'", "t.textContent = ''"] },
  { name: "half a key before a round cursor", html: "<p id=t></p>", change: ["t.textContent = 'sk-proj-A1b2C3d\u25cf'", "t.textContent = ''"] },
  { name: "a long token typed up to its signature", html: "<p id=t></p>", change: ["t.textContent = 'eyJhbGciOiJIUzI1NiJ9.eyJ' + 'zdWIiOiIx'.repeat(90)", "t.textContent = ''"] },
  { name: "a placeholder that turns into a password hint before the decision", html: "<input id=e name=nick value=hunter2hunter2>", beforeDecision: "e.placeholder = 'Password'", change: ["e.style.marginLeft = '400px'"] },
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
  const childFrameIds = async (): Promise<string[]> => {
    const { frameTree } = (await page.sendCommand("Page.getFrameTree")) as { frameTree: { childFrames?: Array<{ frame: { id: string } }> } };
    return (frameTree.childFrames ?? []).map((child) => child.frame.id);
  };
  /** Every pixel of the secret is the grey the capture paints. */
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
      assert.equal(hooks.size, 0, "the page changed while the capture was set up");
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
      const refused = await capture({ name: item.name, html: item.html(), change: ["void 0"], inspect: (redaction, png) => {
        const field = countOf(png, blue), masked = redaction.redactPng(png);
        assert.ok(field > 1_000, "the field is in the picture");
        assert.equal(countOf(masked, blue), 0, "a part of the field shows");
        const grey = countOf(masked, (r, g, b) => r === 0x80 && g === 0x80 && b === 0x80);
        assert.ok(grey < field * 1.2 + 200, "only the field is covered: " + grey + " of " + field);
      } });
      assert.equal(refused, undefined, String((refused as Error | undefined)?.cause ?? refused));
    });
  it("judges a long run of punctuation in linear time", () => {
    const started = performance.now();
    changesAreHarmless({ fields: [], texts: [{ index: 0, text: "\u2500".repeat(50_000) + "a" }] }, []);
    // 30 s before, a few milliseconds now.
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
