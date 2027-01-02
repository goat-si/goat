// Real headless Chrome under the Desktop browser code path (ScreenTabOps -> AutomationActions -> AutomationPageWitness
// -> CDP): waitFor resolves generic elements and split inline text inside the page without observe(), and CSS-selector
// clicks, typing and key presses come back confirmed in one hop while a no-op stays unverifiable.
// Skipped when no Chrome or Chromium is installed (set GOAT2_TEST_CHROME to point at one).
import assert from "node:assert/strict";
import * as NodeHttp from "node:http";
import type { AddressInfo } from "node:net";
import { after, before, describe, it } from "node:test";
import { createAutomationActions, type ActionContext } from "../preview/automation/AutomationActions.ts";
import { createAutomationDomHelpers, type LiveSession } from "../preview/automation/AutomationDomHelpers.ts";
import type { AgentTabRef, AutomationPort, AutomationRefusal, CdpLease } from "../preview/automation/AutomationPort.ts";
import { createAutomationPorts } from "../preview/automation/AutomationPorts.ts";
import { CHROME, launchTestChrome, type ChromePage, type TestChrome } from "./testing/chromeBrowser.ts";
import { createChromeTabSource } from "./testing/chromeTabSource.ts";
import { serveRequest } from "./ScreenRelay.ts";
import { serveExtendedTabOp } from "./ScreenTabOps.ts";
import type { ScreenTabOutcome } from "./ScreenTabVerify.ts";

const PAGE = `<!doctype html>
<html lang="en"><head><meta charset="utf-8"><title>Desktop Auto Wait</title></head>
<body>
  <div data-testid="panel" class="panel">Ready panel</div>
  <nav><span>Terminals</span> (1)</nav>
  <div id="later-slot"></div>
  <button id="toggle" type="button" style="width:120px;height:40px">Toggle</button>
  <div id="status"></div>
  <input id="field" type="text" style="width:200px" />
  <div id="inert" style="width:200px;height:40px">Inert text</div>
  <div contenteditable="true" style="-webkit-text-security: disc">hunter2-masked-credential</div>
  <p>Session: tok3n-abcdef123456</p>
  <style>
    .row { position: relative; display: block; width: 200px; height: 40px; }
    .row input { position: absolute; left: 92px; top: 12px; width: 16px; height: 16px; margin: 0; }
    .row .art { position: absolute; inset: 0; background: #ccc; }
  </style>
  <label class="row"><input type="checkbox" id="inside"><span class="art">Inside</span></label>
  <div class="row"><input type="radio" id="beside"><label class="art" for="beside">Beside</label></div>
  <label class="row"><input type="checkbox" id="linked"><a class="art" href="#terms">Terms</a></label>
  <label class="row"><input type="checkbox" id="off" disabled><span class="art">Off</span></label>
  <div class="row"><input type="checkbox" id="foreign"><label class="art" for="inside">Other control</label></div>
  <div class="row" style="margin-top:150vh"><button id="quiet" type="button" class="art">Quiet</button><div id="cover" class="art">Loading</div></div>
  <script>
    document.getElementById("toggle").addEventListener("click", function () {
      var modal = document.createElement("div");
      modal.className = "modal";
      modal.textContent = "Opened";
      document.getElementById("status").appendChild(modal);
    });
    // discipline-allow: test-fixed-sleep the fixture page itself inserts an element later; the test waits on it with waitFor
    setTimeout(function () {
      var late = document.createElement("section");
      late.setAttribute("data-testid", "late");
      late.textContent = "Late section";
      document.getElementById("later-slot").appendChild(late);
    }, 300);
  </script>
</body></html>`;

/** The page the direct engine reads in ops_observe_tests.rs, and what both make of it. */
const DOCUMENT = `<!doctype html><nav><a href=/home>Home</a></nav><main><h1 style="display:contents">Title</h1>
<p>Hello <b>bold</b> and <a href=/x>a <i>link</i></a>, tail<br>next <span style="visibility:hidden">hidden</span></p>
<ul><li>One<ol start=3><li>Deep</li></ol></li><li><p>Two</p><p>more</p></li></ul>
<table><tr><th>A<th>B<th>C<tr><td>1<td><td>x|<a href=/y>y</a></table><pre>fn a() {
    <b>let</b> <i>x</i>;
}</pre><div id=host> slotted</div><button aria-label=Close></button><img alt=Logo><p style="opacity:0">Ghost</p></main><footer>Foot</footer>
<script>host.attachShadow({mode: "open"}).innerHTML = "Light<slot></slot>"</script>`;
const READ = "# Title\nHello bold and [a link](/x), tail\nnext\n- One\n  3. Deep\n- Two\n  more\n| A | B | C |\n| --- | --- | --- |\n| 1 |  | x\\|[y](/y) |\n```\nfn a() {\n    let x;\n}\n```\nLight slotted\nClose Logo";
/** Secrets a page breaks into pieces, which a read puts next to each other again. */
const PIECES = `<!doctype html><input type=password value=zebrafish><p>see <b>zebra</b><span role=navigation>x </span><b>fish</b></p><p>Card 4111 1111<a href=/b> 1111 1111</a></p>
<p>Key<code>A3-ABCDEF<i>-GHIJKL-MNOPQ-RSTUV-WXYZ2-34567</i></code><a href=/c>Copy</a></p><p>1<b>password=${"Zk9q".repeat(125)}Zk</b><i>.Zk9qZk9qZk9q</i></p>
<p>${"line<br>".repeat(12)}<b>Bearer</b><br><i style="display:inline-block">opaque</i><i style="display:inline-block">TokenValue12345678</i></p><p>Bearer<br> op<br> aq<br>ue<b>TokenValue12345678</b></p>
<p>Use <a href=/k>Bearer</a> opaqueTokenValue12345 and password=hunter2value</p><p>Card 4111&nbsp;1111
  1111 1111</p><p>token eyJhbGciOiJSUzI1NiJ9.eyJ${"QUJD<br>".repeat(20)}.c2lnbmF0dXJlMTIzNDU2</p><p>x=<b>Coo</b>kie: sid=abc123defgh</p><p>{<a href=/k>"client_secret"</a>: "${"Zk9qZk9qZk9qZk9qZk9qZk9qZk9qZk9q<br>".repeat(9)}"}</p><p>${"a<br>".repeat(6)}Step 6<br><a href=/k>https://git:</a>${"Zk9qZk9qZk9qZk9qZk9qZk9qZk9qZk9q<br>".repeat(9)}@git.example/r</p>
<table><tr><th>a<th>b<tr><td><div>Bearer</div><div>opaqueTokenValue12345678</div><td>z</table><pre>Cookie: <b>sid=</b>abc123<i>defgh</i></pre><ol><li value=4111111111111111>x</ol>
<p id=days></p><p>Basic<br>Standard<br>Premium</p><script>for (let i = 1; i < 32; i++) days.append(Object.assign(document.createElement("b"), { textContent: i }), " ")</script>`;

const REF: AgentTabRef = { threadId: "env:thread", tabId: "tab-1", generation: 1 };

describe("Desktop browser path on real Chrome: in-page waitFor and single-hop verification", { skip: CHROME === undefined ? "no Chrome or Chromium installed" : false }, () => {
  let chrome: TestChrome;
  let server: NodeHttp.Server | null = null;
  let cdp: ChromePage | null = null;
  let port: AutomationPort;
  let observes = 0;
  let pageUrl = "";
  let seq = 0;

  const nextId = () => `0123456789abcdef0123456789abcdef.t:${(seq += 1)}`;
  const run = async (op: string, request: Record<string, unknown>, at = port, tabRef = REF): Promise<ScreenTabOutcome> => {
    const now = () => performance.now();
    return serveExtendedTabOp({ port: at, op, id: nextId(), tabRef, request: { op, ...request }, deadline: now() + 10_000, now, maxReplyBytes: 1_000_000 });
  };
  const verdict = (outcome: ScreenTabOutcome) =>
    outcome.kind === "ok" && outcome.value !== null && typeof outcome.value === "object"
      ? (outcome.value as { _verification?: { verdict: string; evidence: string[] } })._verification
      : undefined;
  const timedWait = async (condition: Record<string, unknown>, timeoutMs = 2000) => {
    const started = performance.now();
    const outcome = await run("wait_for", { condition, timeoutMs });
    return { outcome, ms: performance.now() - started };
  };

  before(async () => {
    server = NodeHttp.createServer((req, res) => {
      res.writeHead(200, { "content-type": "text/html; charset=utf-8" });
      res.end(req.url === "/document" ? DOCUMENT : req.url === "/pieces" ? PIECES : PAGE);
    });
    await new Promise<void>((resolve) => server?.listen(0, "127.0.0.1", () => resolve()));
    pageUrl = `http://127.0.0.1:${(server.address() as AddressInfo).port}/`;
    chrome = await launchTestChrome();
    cdp = await chrome.newPage();
    const client = cdp;
    await client.send("Page.navigate", { url: pageUrl });
    for (let i = 0; i < 100; i += 1) {
      const ready = (await client.send("Runtime.evaluate", { expression: "document.readyState", returnByValue: true })) as { result?: { value?: string } };
      if (ready.result?.value === "complete") break;
      // discipline-allow: test-fixed-sleep bounded readyState poll (up to 2 s), the condition is read each round
      await new Promise((resolve) => setTimeout(resolve, 20));
    }

    const session: LiveSession = { isDestroyed: () => false, isDevToolsOpened: () => false, send: (method, params) => client.send(method, params ?? {}) };
    const sessionFor = async () => session;
    const dom = createAutomationDomHelpers(sessionFor);
    const runner = await import("../preview/automation/AutomationPageWitness.ts").then((mod) => mod.createInPageRunner(sessionFor)).catch(() => null);
    const tabRecord = { url: pageUrl, surfaceGeneration: 1, threadKey: "env:thread", tabId: REF.tabId, generation: 1, controller: "agent", closed: false, kept: false };
    const ctx = {
      threadKey: "env:thread",
      tabs: {
        ...(runner ? { runInPage: runner.runInPage } : {}),
        probeElementState: dom.probeElementState,
        probeClickTarget: dom.probeClickTarget,
        fieldStep: dom.fieldStep,
        hasOpenDialog: () => false,
        readCookies: async () => [{ name: "session", value: "tok3n-abcdef123456" }],
      },
      fence: { isFenced: async () => false },
      sessions: { knownValues: () => [] },
      live: () => ({ tab: tabRecord, state: { navStatus: { kind: "Idle" } } }),
    } as unknown as ActionContext;
    const actions = createAutomationActions(ctx);
    const lease: CdpLease = {
      leaseId: "lease-1",
      ref: REF,
      async send(method, params = {}, requestId) {
        try {
          const result = (await client.send(method, params)) as Record<string, never>;
          return { result, ...(requestId ? { receipt: { kind: "dispatched" as const, requestId, ref: REF, at: Date.now() } } : {}) };
        } catch {
          return { kind: "refused", reason: "unavailable" } as AutomationRefusal;
        }
      },
      hold: async () => undefined, end() {},
    };
    port = {
      ...actions,
      cdp: async () => lease,
      tabStatus: async () => ({ tabId: REF.tabId, url: pageUrl, title: "Desktop Auto Wait", loading: false, canGoBack: false, canGoForward: false, controller: "agent", navPhase: "loaded", surfaceGeneration: 1, kept: false }),
      querySelector: async (_ref: AgentTabRef, selector: string) => {
        const found = await dom.querySelector(REF.tabId, selector);
        return found !== null && typeof found === "object" ? found : ({ kind: "refused", reason: "unavailable" } as AutomationRefusal);
      },
      observe: async () => {
        observes += 1;
        return { elements: [], frames: [], title: "Desktop Auto Wait", url: pageUrl, surfaceGeneration: 1 };
      },
    } as unknown as AutomationPort;
  });

  after(async () => {
    cdp?.close();
    await chrome?.close();
    await new Promise<void>((resolve) => (server ? server.close(() => resolve()) : resolve()));
  });

  it("waitFor resolves a generic [data-testid] div and split inline text in under 50 ms without observe()", async () => {
    // One untimed wait creates the isolated world, as the first read of a session does.
    await timedWait({ target: { kind: "selector", selector: "body" } });
    observes = 0;
    const panel = await timedWait({ target: { kind: "selector", selector: '[data-testid="panel"]' } });
    assert.equal(panel.outcome.kind, "ok");
    assert.equal((panel.outcome as { value: { status: string } }).value.status, "met");
    assert.ok(panel.ms < 50, `generic div wait took ${panel.ms.toFixed(1)} ms`);

    const split = await timedWait({ text: "Terminals (1)" });
    assert.equal((split.outcome as { value: { status: string } }).value.status, "met");
    assert.ok(split.ms < 50, `split text wait took ${split.ms.toFixed(1)} ms`);
    assert.equal(observes, 0);
  });

  it("waitFor resolves an element that appears later, and a missing one times out with diagnostics", async () => {
    const late = await timedWait({ target: { kind: "selector", selector: 'section[data-testid="late"]' } }, 3000);
    assert.equal((late.outcome as { value: { status: string } }).value.status, "met");
    const missing = await timedWait({ target: { kind: "selector", selector: "#does-not-exist" } }, 150);
    assert.deepEqual(
      { ...(missing.outcome as { value: Record<string, unknown> }).value, elapsedMs: 0 },
      { status: "timeout", met: false, url: pageUrl, title: "Desktop Auto Wait", navPhase: "loaded", elapsedMs: 0, reason: "selector_not_found", selectorMatched: false },
    );
  });

  it("never answers a text wait from masked text or a known secret, and refuses value-attribute selectors", async () => {
    const masked = await timedWait({ text: "hunter2-masked" }, 150);
    assert.equal((masked.outcome as { value: { status: string } }).value.status, "timeout");
    observes = 0;
    const guess = await timedWait({ text: "tok3n-abcdef" }, 150);
    assert.equal((guess.outcome as { value: { status: string } }).value.status, "timeout");
    assert.ok(observes > 0, "a secret-overlapping text wait goes to the masked observe() path");
    const shortGuess = await timedWait({ text: "tok" }, 150);
    assert.equal((shortGuess.outcome as { value: { status: string } }).value.status, "timeout");
    for (const selector of ['input[value^="a"]', '[data-token^="t"]', '[title*="x"]', 'input[\\76 alue="a"]', 'input[value]']) {
      const refusedWait = await run("wait_for", { condition: { target: { kind: "selector", selector } }, timeoutMs: 150 });
      assert.deepEqual(refusedWait, { kind: "refused", reason: "params_not_allowed" }, selector);
    }
  });

  it("confirms a CSS-selector click that adds a sibling, typing and a key press, and stays unverifiable on a no-op", async () => {
    // The page is quiet after its own late insert, and the earlier waits installed the witness.
    // discipline-allow: test-fixed-sleep the page must stay quiet for the witness quiet window (200 ms) before the click; nothing is read back after a sleep
    await new Promise((resolve) => setTimeout(resolve, 300));
    const clicked = await run("click", { target: { kind: "selector", selector: "#toggle" } });
    assert.equal(verdict(clicked)?.verdict, "confirmed");
    assert.ok(verdict(clicked)?.evidence.includes("observed:dom_mutated"), JSON.stringify(verdict(clicked)));

    const noop = await run("click", { target: { kind: "selector", selector: "#inert" } });
    assert.equal(noop.kind, "ok");
    assert.equal(verdict(noop), undefined);

    const typed = await run("type_text", { target: { kind: "selector", selector: "#field" }, text: "abc" });
    assert.equal(verdict(typed)?.verdict, "confirmed");
    assert.ok(verdict(typed)?.evidence.includes("observed:value_changed"), JSON.stringify(verdict(typed)));

    const pressed = await run("press_key", { key: "ArrowLeft", target: { kind: "selector", selector: "#field" } });
    assert.equal(verdict(pressed)?.verdict, "confirmed");
    assert.ok(verdict(pressed)?.evidence.includes("observed:value_changed"), JSON.stringify(verdict(pressed)));
  });

  const isChecked = async (id: string) => {
    const reply = (await cdp?.send("Runtime.evaluate", { expression: `document.getElementById("${id}").checked`, returnByValue: true })) as { result?: { value?: boolean } };
    return reply.result?.value;
  };

  it("clicks a checkbox and a radio through their own label, and refuses every other cover", async () => {
    for (const id of ["inside", "beside"]) {
      const target = { kind: "selector", selector: `#${id}` };
      assert.deepEqual(await run("click", { target, button: "right" }), { kind: "refused", reason: "occluded" }, `${id}: a label passes on no right click`);
      assert.equal(await isChecked(id), false);
      assert.equal((await run("click", { target })).kind, "ok", id);
      assert.equal(await isChecked(id), true, id);
    }
    const idle = await run("press_key", { target: { kind: "selector", selector: "#inside" }, key: "ArrowLeft" });
    assert.deepEqual([idle.kind, verdict(idle), await isChecked("inside")], ["ok", undefined, false]);
    // A link inside the label, a disabled control and another control's label would not toggle the target.
    for (const id of ["linked", "off", "foreign"]) {
      assert.deepEqual(await run("click", { target: { kind: "selector", selector: `#${id}` } }), { kind: "refused", reason: "occluded" }, id);
      assert.equal(await isChecked(id), false, id);
    }
  });

  it("names a challenge a person has to answer, and sends nothing that could act on the page while it shows", async () => {
    const page = async (html: string) => void (await cdp?.send("Runtime.evaluate", { expression: `document.getElementById("later-slot").innerHTML = ${JSON.stringify(html)}; window.pressed = 0; 0` }));
    const serve = (op: string, request: Record<string, unknown> = {}) => serveRequest(port, `0123456789abcdef0123456789abcdef.t:${(seq += 1)}`, { op, tabRef: REF, ...request }, performance.now() + 10_000, () => performance.now()) as Promise<{ kind: string; reason?: string; value?: { challenge?: unknown } }>;
    // Nothing is loaded from the vendors: the frames keep their address and their size.
    await cdp?.send("Network.enable");
    await cdp?.send("Network.setBlockedURLs", { urls: ["https://*"] });
    const frame = (src: string, style = "width:304px;height:78px") => `<iframe src="https://${src}" style="${style}"></iframe>`;
    const token = (name: string, value = "") => `<textarea name="${name}" style="display:none">${value}</textarea>`;
    const turnstile = (value: string, name = "cf-turnstile-response") => `<div class="${name === "mine" ? "" : "cf-turnstile"}"><div><div style="height:65px"></div><input type="hidden" name="${name}" id="cf-chl-widget-${name}_response" value="${value}"></div></div>`;
    const [anchor, puzzle] = ["www.google.com/recaptcha/api2/anchor?k=1&size=", "www.recaptcha.net/recaptcha/enterprise/bframe?k=1"];
    const hcaptcha = "newassets.hcaptcha.com/captcha/v1/a/static/hcaptcha.html#frame=";
    for (const [html, vendor] of [
      [`<div>${frame(anchor + "normal") + token("g-recaptcha-response")}</div>`, "recaptcha"], [`<div>${frame(anchor + "normal") + token("g-recaptcha-response", "03A")}</div>`, null],
      [frame(anchor + "invisible"), null], [frame(puzzle), "recaptcha"], [`<div style="position:absolute;top:-9999px">${frame(puzzle)}</div>`, null],
      [`<div>${frame(hcaptcha + "checkbox&size=normal") + token("h-captcha-response")}</div>`, "hcaptcha"], [frame(hcaptcha + "checkbox&size=invisible"), null], [frame(hcaptcha + "challenge&size=invisible"), "hcaptcha"],
      // As Turnstile builds it: the frame is in a closed shadow root, and only the field tells the widget.
      [turnstile(""), "turnstile"], [turnstile("0.x"), null], [turnstile("0.x") + turnstile("", "mine"), "turnstile"], [turnstile("0.x") + '<div class="cf-turnstile" style="height:65px"></div>', "turnstile"],
      // One answered widget says nothing about the one beside it.
      [`<div>${frame(anchor + "normal") + token("g-recaptcha-response", "03A") + token("g-recaptcha-response")}</div>`, "recaptcha"],
      [`<div>${frame(anchor + "normal") + frame(anchor + "normal") + token("g-recaptcha-response", "03A")}</div>`, "recaptcha"],
      ['<form action="/?__cf_chl_tk=1"></form>', "cloudflare"], [frame("geo.captcha-delivery.com/captcha/"), "datadome"], [frame("client-api.arkoselabs.com/fc/"), "arkose"],
      ['<div id="px-captcha" style="height:100px"></div>', "perimeterx"], ['<div id="px-captcha" style="height:20px"></div>', null], [frame("hcaptcha.com.evil.test/#frame=challenge"), null], [frame("www.google.com/maps/embed"), null],
    ] as const) {
      await page(html);
      assert.equal(((await port.visibleChallenge?.(REF)) as { vendor?: string } | null)?.vendor ?? null, vendor, html);
    }
    await page('<div id="px-captcha" style="height:100px"></div>');
    await cdp?.send("Runtime.evaluate", { expression: "document.addEventListener('pointerdown', () => { window.pressed += 1; }, true); 0" });
    const target = { kind: "selector", selector: "#inert" };
    for (const [op, request] of [["click", { target }], ["click", { target: { kind: "point", point: { x: 20, y: 20 } } }], ["type_text", { text: "x" }], ["paste", { target, text: "x" }], ["press_key", { key: "Enter" }], ["evaluate", { expression: "pressed = 9" }], ["hover", { target }], ["scroll", {}], ["select_text", {}], ["emulate", { emulation: { offline: true } }]] as const)
      assert.deepEqual(await serve(op, request), { kind: "refused", reason: "bot_challenge" }, op);
    const count = async () => ((await cdp?.send("Runtime.evaluate", { expression: "pressed", returnByValue: true })) as { result: { value: number } }).result.value;
    assert.equal(await count(), 0);
    assert.deepEqual((await serve("observe")).value?.challenge, { vendor: "perimeterx", kind: "widget" });
    // The person answered it. Chrome may still give the button's place from before the page moved up, so the click may retry.
    await page("");
    assert.equal((await serve("click", { target, timeoutMs: 5_000 })).kind, "ok");
    assert.equal((await serve("observe")).value?.challenge, false);
    // A click that did not take is not tried again once it brought up a challenge.
    await page('<input type="checkbox" id="brings" onclick="event.preventDefault(); this.nextSibling.id = \'px-captcha\'"><div style="height:100px"></div>');
    assert.equal((await serve("click", { target: { kind: "selector", selector: "#brings" }, checked: true, timeoutMs: 5_000 })).kind, "ok");
    assert.equal(await count(), 1);
    await page("");
  });

  it("does not count a layer that went away before the click as the click's effect", async () => {
    // The first hit test cannot see the layer. Only scrolling the button into view starts its removal.
    await timedWait({ target: { kind: "selector", selector: "#quiet" } });
    // discipline-allow: test-fixed-sleep the page removes its own cover later; the click waits for that with timeoutMs
    await cdp?.send("Runtime.evaluate", { expression: `new Promise((r) => setTimeout(r, 700)).then(() => addEventListener("scroll", () => setTimeout(() => document.getElementById("cover").remove(), 250), { once: true }))`, awaitPromise: true });
    const clicked = await run("click", { target: { kind: "selector", selector: "#quiet" }, timeoutMs: 5_000 });
    assert.equal(clicked.kind, "ok", JSON.stringify(clicked));
    assert.ok(!(verdict(clicked)?.evidence ?? []).includes("observed:dom_mutated"), JSON.stringify(verdict(clicked)));
  });

  it("dom_settle answers settled on a quiet page, noisy on a busy one, and never passes its deadline", async () => {
    const settle = async (request: Record<string, unknown> = {}) => (await run("dom_settle", request)) as { kind: string; value: { status: string; settled: boolean; elapsedMs: number; mutations: number } };
    const quiet = await settle();
    assert.deepEqual([quiet.value.status, quiet.value.settled, quiet.value.mutations], ["settled", true, 0]);
    assert.ok(quiet.value.elapsedMs >= 80 && quiet.value.elapsedMs < 1_000, JSON.stringify(quiet));

    await cdp?.send("Runtime.evaluate", { expression: "window.tick = setInterval(() => { document.getElementById('status').textContent = String(Math.random()); }, 15); 0" });
    const noisy = await settle({ noisyCeilingMs: 200 });
    assert.deepEqual([noisy.value.status, noisy.value.settled], ["noisy", false]);
    assert.ok(noisy.value.mutations > 2 && noisy.value.elapsedMs >= 200 && noisy.value.elapsedMs < 1_500, JSON.stringify(noisy));

    const now = () => performance.now();
    const deadline = now() + 400;
    const cut = await serveExtendedTabOp({ port, op: "dom_settle", id: "0123456789abcdef0123456789abcdef.t:900", tabRef: REF, request: { op: "dom_settle", noisyCeilingMs: 5_000, timeoutMs: 10_000 }, deadline, now, maxReplyBytes: 65_536 });
    const answered = (cut as { value: { status: string; elapsedMs: number } }).value;
    assert.equal(answered.status, "timeout");
    // The answer names its own time, so a slow test machine cannot fail this.
    assert.ok(answered.elapsedMs <= 400, `answered after the deadline: ${answered.elapsedMs} ms`);
    await cdp?.send("Runtime.evaluate", { expression: "clearInterval(window.tick)" });

    for (const bad of [{ quietMs: 5 }, { quietMs: 700 }, { timeoutMs: 20_000 }, { noisyCeilingMs: "600" }]) {
      assert.deepEqual(await run("dom_settle", bad), { kind: "refused", reason: "params_not_allowed" }, JSON.stringify(bad));
    }
  });

  it("reads a page as the document it shows and masks the pieces of a secret, as the direct engine does", async () => {
    const source = createChromeTabSource(chrome);
    const ports = createAutomationPorts({ tabs: source.tabs, renderer: source.renderer, epoch: "0123456789abcdef0123456789abcdef" });
    const own = ports.portFor(REF.threadId);
    const read = async (path: string, request: Record<string, unknown> = {}) => {
      const tabRef = await own.openAgentTab({ requestId: nextId(), url: pageUrl + path });
      if ("kind" in tabRef) assert.fail(JSON.stringify(tabRef));
      await run("wait_for", { condition: { loadState: "load" }, timeoutMs: 5_000 }, own, tabRef);
      const { value } = (await run("read_page", request, own, tabRef)) as { value: { text: string; part?: string; truncated: boolean } };
      return { ...value, text: value.text.replaceAll(pageUrl, "/") };
    };
    try {
      const { text, part, truncated } = await read("document");
      assert.deepEqual([text, part, truncated], [READ, "main", false]);
      assert.equal((await read("document", { scope: "nav" })).text, "[Home](/home)");
      const pieces = (await read("pieces", { format: "text" })).text;
      for (const gone of "zebra|fish|4111|1111|ABCDE|GHIJ|Zk9q|opaque|TokenV|abc123|defgh|hunter2|QUJD".split("|")) assert.ok(!pieces.includes(gone), gone + ": " + pieces);
      const days = Array.from({ length: 31 }, (_, at) => at + 1).join(" ");
      assert.ok(pieces.endsWith("\nx\n" + days + "\nBasic\nStandard\nPremium"), pieces);
    } finally {
      ports.destroy();
      source.close();
    }
  });
});
