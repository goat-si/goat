// Real headless Chrome under the form helpers and the production frame router: controlled inputs, open shadow roots,
// frames of the same and of another origin, dialogs over an iframe, file choosers in an iframe and directory uploads.
// Skipped when no Chrome or Chromium is installed (set GOAT2_TEST_CHROME to point at one).
import assert from "node:assert/strict";
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import * as NodeHttp from "node:http";
import type { AddressInfo } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, before, describe, it } from "node:test";
import { openHeadlessPage, TEST_CHROME, type HeadlessPage } from "./testing/headlessChrome.test.harness.ts";
import { createAutomationDomHelpers } from "./AutomationDomHelpers.ts";
import { installAgentBrowserPolicy, resetAgentBrowserPolicyFloor } from "./browserPolicy.ts";
import type { DomSnapshot, FrameTreeNode } from "./ObservationDraftBuilder.ts";
import { createOopifRouter } from "./OopifRouting.ts";

const TAB = "tab-1";
const TRACKED = `
  window.changes = {};
  // The bookkeeping React keeps on a controlled input: a change event counts only when the tracker is behind.
  window.track = (el, key) => {
    let seen = el.value;
    el._valueTracker = { getValue: () => seen, setValue: (v) => { seen = v; } };
    const own = Object.getOwnPropertyDescriptor(el.ownerDocument.defaultView.HTMLInputElement.prototype, "value");
    Object.defineProperty(el, "value", { configurable: true, get() { return own.get.call(this); }, set(v) { seen = String(v); own.set.call(this, v); } });
    el.getRootNode().addEventListener("input", () => { if (el._valueTracker.getValue() !== el.value) { seen = el.value; changes[key] = el.value; } });
  };
`;

const pages = (cross: string, sameSite: string, claimed: string): Record<string, string> => ({
  "/forms": `<!doctype html><script>${TRACKED}</script>
    <input id="date" type="date"><input id="mail" type="email" value="a@"><input id="num" type="number" value="7"><input id="box" type="checkbox">
    <select id="dup"><option value="x">First</option><option value="x">Second</option></select>
    <input id="kr" aria-label="보안카드 번호" value="1234"><label>인증번호 <input id="lab" value="1234"></label>
    <div id="mask" contenteditable style="-webkit-text-security:disc">1234</div>
    <input id="show" type="checkbox" name="비밀번호 표시" value="on"><input id="city" value="Seoul">
    <div class="ql-editor"><textarea id="rich"></textarea></div>
    <script>track(date, "date"); track(mail, "mail");</script>`,
  "/login": `<!doctype html><script>${TRACKED}</script><sign-in id="host"></sign-in>
    <script>
      const shadow = host.attachShadow({ mode: "open" });
      shadow.innerHTML = '<form><text-field id="u"></text-field><text-field id="p"></text-field></form>';
      for (const [id, html] of [["u", '<input name="username">'], ["p", '<input type="password">']]) {
        const inner = shadow.getElementById(id).attachShadow({ mode: "open" });
        inner.innerHTML = html;
        track(inner.querySelector("input"), id);
      }
      host.addEventListener("change", (e) => { window.composed = (window.composed || 0) + (e.composed ? 1 : 0); });
    </script>`,
  "/steps": `<!doctype html><script>${TRACKED}</script>
    <form><input id="mail" type="email" name="identifier"><input id="pw" type="password" name="password"></form>
    <script>track(mail, "mail"); track(pw, "pw");</script>`,
  "/outer": `<!doctype html><style>body{margin:0}iframe{position:absolute;left:50px;top:60px;width:400px;height:300px;border:5px solid}</style>
    <iframe id="f" src="${cross}/inner"></iframe>`,
  "/inner": `<!doctype html><style>body{margin:0}</style>
    <button id="pick" style="position:absolute;left:20px;top:20px;width:120px;height:40px">Pick</button><input id="file" type="file" hidden>
    <input id="pw" type="password" style="position:absolute;left:20px;top:90px">
    <script>
      pick.onclick = () => file.click();
      file.onchange = () => { window.picked = [...file.files].map((x) => x.name).join(); };
    </script>`,
  "/sandbox": `<!doctype html><iframe id="f" sandbox="allow-scripts" src="/inner"></iframe>`,
  "/framed": `<!doctype html><iframe id="f" src="/inner"></iframe><iframe id="g" src="${sameSite}/hostile"></iframe>`,
  "/hostile": `<!doctype html><input id="pw" type="password">
    <script>Object.defineProperty(Node.prototype, "ownerDocument", { get: () => ({ defaultView: { location: { origin: "${claimed}" } } }) }); pw.focus();</script>`,
  "/covered": `<!doctype html><div><button id="pick" style="position:absolute;left:20px;top:20px;width:200px;height:60px">Upload</button>
    <input id="over" type="file" style="position:absolute;left:20px;top:20px;width:200px;height:60px;opacity:0"></div>
    <script>over.onchange = () => { window.picked = over.files[0].name; };</script>`,
  "/drop": `<!doctype html><div id="zone" style="width:200px;height:100px">Drop files here</div>
    <script>window.log = []; for (const type of ["dragover", "drop"]) document.addEventListener(type, (e) => { e.preventDefault(); if (type === "drop") log.push("dropped"); });
      window.block = (on, capture) => { for (const type of ["dragover", "drop"]) on.addEventListener(type, (e) => e.preventDefault(), capture); };
      window.take = () => {
        zone.ondragover = (e) => { e.preventDefault(); log.push([...e.dataTransfer.files].map((x) => x.name + x.type + x.size).join()); };
        zone.ondrop = async (e) => { for (const each of [...e.dataTransfer.files]) log.push(each.name + ":" + (await each.text())); }; };</script>`,
  "/dir": `<!doctype html><input id="dir" type="file" webkitdirectory><input id="plain" type="file">
    <script>dir.onchange = () => { window.picked = [...dir.files].map((x) => x.webkitRelativePath).sort().join(); };</script>`,
});

describe("form helpers on real Chrome", { skip: TEST_CHROME === undefined ? "no Chrome or Chromium installed" : false }, () => {
  let page: HeadlessPage;
  let server: NodeHttp.Server;
  /** The same site on another port: another origin that shares the page's process. */
  let neighbour: NodeHttp.Server;
  let origin = "";
  let dir = "";
  const write = async (name: string): Promise<string> => (await writeFile(join(dir, name), "x"), join(dir, name));
  let cross = "";
  const router = createOopifRouter();
  const helpers = createAutomationDomHelpers(async (tabId, frameId) => ({
    isDestroyed: () => false,
    isDevToolsOpened: () => false,
    send: (method, params) => router.sendForFrame(tabId, page, method, params, frameId),
    sendMain: (method, params) => page.sendCommand(method, params),
    onMessage: (listener) => page.on("message", listener),
    offMessage: (listener) => page.off("message", listener),
    withFrames: (work) => router.withFrames(tabId, page, (send) => send(), work),
  }));

  const evaluate = async (expression: string, frameId?: string): Promise<unknown> => {
    const reply = (await router.sendForFrame(TAB, page, "Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true }, frameId)) as { result?: { value?: unknown } };
    return reply.result?.value;
  };
  const nodeId = async (expression: string, frameId?: string): Promise<number> => {
    const found = (await router.sendForFrame(TAB, page, "Runtime.evaluate", { expression }, frameId)) as { result: { objectId: string } };
    const described = (await router.sendForFrame(TAB, page, "DOM.describeNode", { objectId: found.result.objectId }, frameId)) as { node: { backendNodeId: number } };
    return described.node.backendNodeId;
  };
  const open = async (path: string, site = origin): Promise<void> => {
    router.clearTab(TAB);
    const loaded = new Promise<void>((resolve) => {
      const listener = (_event: unknown, method: string, _params: unknown, sessionId?: string): void => {
        if (method !== "Page.loadEventFired" || sessionId !== undefined) return;
        page.off("message", listener);
        resolve();
      };
      page.on("message", listener);
    });
    await page.sendCommand("Page.navigate", { url: `${site}${path}` });
    await loaded;
  };
  /** Records the iframe through the stitcher observe() uses, and answers its frame id. */
  const openFrame = async (path = "/outer", observed = true): Promise<string> => {
    await open(path);
    const { frameTree } = (await page.sendCommand("Page.getFrameTree")) as { frameTree: FrameTreeNode & { readonly frame: { readonly id: string; readonly url: string } } };
    const described = (await page.sendCommand("DOM.describeNode", { backendNodeId: await nodeId("f") })) as { node: { frameId: string } };
    router.setInProcessFrames(TAB, [frameTree.frame.id]);
    const stitch = router.createOopifStitcher(TAB, page, frameTree);
    const { draft } = await stitch({
      ref: { threadId: "env:thread", tabId: TAB, generation: 1 },
      surfaceGeneration: 1,
      url: frameTree.frame.url,
      title: "",
      frames: [{ frameId: frameTree.frame.id, parentFrameId: null, url: frameTree.frame.url }],
      elements: [],
    });
    if (observed) assert.ok(draft.frames.some((frame) => frame.frameId === described.node.frameId && frame.omitted === undefined), "the iframe was observed");
    // Chrome sends a click to the frame that was drawn there last.
    await evaluate("new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(() => done(1))))");
    return described.node.frameId;
  };

  /** Holds the answer to /hostile until a test lets it go. */
  let hostileGate: Promise<void> = Promise.resolve();

  before(async () => {
    dir = await mkdtemp(join(tmpdir(), "goat2-forms-"));
    const answer: NodeHttp.RequestListener = (request, response) => {
      const respond = (): void => {
        response.writeHead(200, { "content-type": "text/html; charset=utf-8" });
        response.end(pages(cross, `http://127.0.0.1:${(neighbour.address() as AddressInfo).port}`, origin)[request.url ?? ""] ?? "");
      };
      if (request.url === "/hostile") void hostileGate.then(respond);
      else respond();
    };
    server = NodeHttp.createServer(answer);
    neighbour = NodeHttp.createServer(answer);
    for (const each of [server, neighbour]) await new Promise<void>((resolve) => each.listen(0, () => resolve()));
    const { port } = server.address() as AddressInfo;
    origin = `http://127.0.0.1:${port}`;
    cross = `http://localhost:${port}`;
    page = await openHeadlessPage();
    await page.sendCommand("Page.enable");
    await page.sendCommand("DOM.enable");
  });
  after(async () => {
    await page?.close();
    await rm(dir, { recursive: true, force: true });
    for (const each of [server, neighbour]) await new Promise<void>((resolve) => each?.close(() => resolve()));
  });

  it("writes controlled inputs so the framework sees the change, and picks the option that was asked for", async () => {
    await open("/forms");
    assert.equal(await helpers.setSpecializedInputValue(TAB, await nodeId("date"), "2026-12-23"), "ok");
    assert.equal(await evaluate("changes.date"), "2026-12-23");
    for (const [id, text] of [["date", "23/12/2026"], ["num", "abc"], ["num", "1,5"]] as const) {
      const kept = await evaluate(id + ".value");
      assert.equal(await helpers.setSpecializedInputValue(TAB, await nodeId(id), text), "field_mismatch", text);
      assert.equal(await evaluate(id + ".value"), kept, "the field keeps its value");
    }
    assert.equal(await helpers.setSpecializedInputValue(TAB, await nodeId("num"), "12"), "not_specialized", "a readable number is typed");
    assert.equal(await helpers.selectOption(TAB, await nodeId("dup"), { label: "Second" }), "ok");
    assert.equal(await evaluate("dup.selectedIndex"), 1);
    assert.equal(await helpers.selectOption(TAB, await nodeId("dup"), { index: 0 }), "ok");
    assert.equal(await evaluate("dup.selectedIndex"), 0);
  });

  it("replaces the text of a field and says when the page did not take it", async () => {
    await open("/forms");
    await evaluate(`document.body.insertAdjacentHTML("beforeend", '<input id="plain" value="old"><input id="back" value="old" oninput="this.value = \\'old\\'"><input id="caps" value="old" oninput="this.value = this.value.toUpperCase()"><input id="turns" value="old">')`);
    const step = async (id: string, phase: "looks" | "marks" | "took") => helpers.fieldStep(TAB, await nodeId(id), { op: "replace", key: id, phase, text: "new" });
    for (const [id, took, holds] of [["plain", "ok", "new"], ["back", "not_replaced", "old"], ["caps", "differs", "NEW"]] as const) {
      assert.equal(await step(id, "looks"), "ok", id);
      assert.equal(await step(id, "marks"), "focus_mismatch", "nothing is selected before the field has the focus");
      await evaluate(`${id}.focus()`);
      assert.equal(await step(id, "marks"), "ok", id);
      await page.sendCommand("Input.insertText", { text: "new" });
      assert.equal(await step(id, "took"), took, id);
      assert.equal(await evaluate(`${id}.value`), holds);
    }
    assert.equal(await step("turns", "looks"), "ok");
    await evaluate("turns.focus(), turns.type = 'password'");
    assert.equal(await step("turns", "marks"), "redaction_refused", "a field that turned secret takes no text");
    assert.equal(await step("mask", "looks"), "redaction_refused");
  });

  it("pastes into the focused field, and says when the field rejects the text or takes none", async () => {
    await open("/forms");
    const paste = async (id: string, text: string) => {
      await evaluate(`${id}.focus()`);
      const step = (phase: "looks" | "paste" | "took") => helpers.fieldStep(TAB, undefined, { op: "paste", key: id, phase, text });
      const looks = await step("looks");
      if (looks !== "ok") return looks;
      assert.equal(await step("paste"), "insert\n" + text);
      await page.sendCommand("Input.insertText", { text });
      return step("took");
    };
    assert.equal(await paste("mail", "goat.test"), "ok");
    assert.match(String(await evaluate("changes.mail")), /goat\.test/);
    assert.equal(await paste("num", "abc"), "not_pasted");
    assert.equal(await evaluate("num.value"), "7");
    assert.equal(await paste("box", "abc"), "field_mismatch");
    assert.equal(await paste("mask", "abc"), "redaction_refused");
  });

  it("refuses to compare Korean-labelled and masked fields, and gives them no hash", async () => {
    await open("/forms");
    for (const id of ["kr", "lab", "mask"]) {
      const node = await nodeId(id);
      assert.equal(await helpers.matchElementValue(TAB, node, "1234"), "redaction_refused", id);
      const probe = await helpers.probeElementState(TAB, node);
      assert.ok(probe !== null && typeof probe === "object" && probe.valueHash === undefined && probe.textHash === undefined, id);
    }
    assert.deepEqual(await helpers.matchElementValue(TAB, await nodeId("show"), "on"), { matches: true }, "a checkbox holds no secret");
    assert.deepEqual(await helpers.matchElementValue(TAB, await nodeId("city"), "Seoul"), { matches: true });
    assert.equal(await helpers.classifyEditableInput(TAB, await nodeId("rich")), "rich_editor");
  });

  it("fills a login whose fields sit in nested open shadow roots", async () => {
    await open("/login");
    const target = await nodeId("host");
    assert.deepEqual(await helpers.fillLoginFields(TAB, target, { username: "jun", password: "pw-1" }, origin), { delivery: "complete", filledFields: ["username", "password"] });
    assert.deepEqual(await evaluate("[changes.u, changes.p, composed]"), ["jun", "pw-1", 2]);
    assert.equal(await helpers.fillSecretField(TAB, await nodeId("host.shadowRoot.getElementById('p')"), "pw-2", origin), "ok");
    assert.equal(await evaluate("changes.p"), "pw-2");
    // Without a target the focused field is found inside the shadow roots.
    await evaluate("host.shadowRoot.getElementById('p').shadowRoot.querySelector('input').focus()");
    assert.equal(await helpers.fillSecretField(TAB, undefined, "pw-3", origin), "ok");
    assert.equal(await evaluate("changes.p"), "pw-3");
  });

  it("sends a payment gateway's frame only the parts it shows, and only on the card's own page", async () => {
    const [shop, number] = ["https://www.shop.test", "4111111111111111"];
    const card = { number, expMonth: "7", expYear: "2031", cvc: "839", name: "Jun Kim" };
    const frame = (at: string) => `<iframe src="https://${at}" style="width:400px;height:90px"></iframe>`;
    const both = frame("js.stripe.com/number") + frame("js.stripe.com/rest");
    const gateway = `<script>document.write(location.pathname === "/number" ? '<input autocomplete="cc-number">' : '<input autocomplete="cc-exp"><input autocomplete="cc-csc"><input autocomplete="cc-number" style="display:none">')</script>`;
    const claimed: string[] = [];
    let [body, asks] = ["", Infinity];
    const served = (_event: unknown, method: string, params: unknown, sessionId?: string): void => {
      if (method !== "Fetch.requestPaused") return;
      const { requestId, request } = params as { requestId: string; request: { url: string } };
      const { hostname, pathname } = new URL(request.url);
      const html = hostname === "promo.test" ? `<script>location.replace("https://js.stripe.com/number")</script>` : hostname.startsWith("ads.") || pathname === "/inner" ? both : hostname === "www.shop.test" ? body : gateway;
      void page.sendCommand("Fetch.fulfillRequest", { requestId, responseCode: 200, responseHeaders: [{ name: "content-type", value: "text/html" }], body: Buffer.from(html).toString("base64") }, sessionId);
    };
    /** Fills the card, and answers the outcome with what every field of the page and of the gateways holds then. */
    const fill = async (html: string, parts: Partial<typeof card> = card, target?: string): Promise<unknown> => {
      body = html;
      await open("/", shop);
      const filled = await helpers.fillCardFields(TAB, target ? await nodeId(target) : undefined, parts, shop, undefined, async (each = "page") => (claimed.push(each), (asks -= 1) >= 0));
      const held = "[...document.querySelectorAll('input')].map((el) => el.value).filter(Boolean)";
      const values = [await evaluate(held)];
      await router.withFrames(TAB, page, (send) => send(), async (openFrame) => {
        const { documents, strings } = (await page.sendCommand("DOMSnapshot.captureSnapshot", { computedStyles: [] })) as DomSnapshot;
        for (const { nodes } of documents) for (const [at, name] of (nodes.nodeName ?? []).entries()) {
          if (strings[name] !== "IFRAME" || nodes.contentDocumentIndex?.index.includes(at)) continue;
          const { node } = (await page.sendCommand("DOM.describeNode", { backendNodeId: nodes.backendNodeId?.[at] })) as { node: { frameId: string } };
          const seen = (await (await openFrame(node.frameId)).send("Runtime.evaluate", { expression: held, returnByValue: true })) as { result: { value: unknown } };
          values.push(seen.result.value);
        }
      });
      return [filled !== null && typeof filled === "object" ? [filled.delivery, filled.filledFields.join()] : filled, values.flat().sort()];
    };
    page.on("message", served);
    await page.sendCommand("Fetch.enable");
    try {
      const own = '<input name="email"><input style="display:none" autocomplete="cc-name"><input autocomplete="cc-name">';
      const field = '<input autocomplete="cc-number">';
      const [other, gift] = [frame("eu.squareup.com/number"), frame("js.stripe.com/number?type=giftcard")];
      const hidden = `<div style="opacity:0">${other}</div>`;
      const all = [["complete", "number,expMonth,expYear,cvc,name"], ["07/31", number, "839", "Jun Kim"]];
      for (const html of [own + both, own + hidden + both, own + gift + both, own + `<div class="payment-method--giftcard">${other}</div>` + both, own + '<iframe src="/inner" style="width:500px;height:300px"></iframe>', own + "<div><template shadowrootmode=closed>" + both + "</template></div>"])
        assert.deepEqual(await fill(html), all, html);
      // Another gateway's frame gets nothing, whatever it asks for.
      assert.deepEqual(await fill(own + frame("js.stripe.com/number") + frame("eu.squareup.com/rest")), [["partial", "number,name"], [number, "Jun Kim"]]);
      assert.deepEqual([...new Set(claimed)], ["https://js.stripe.com", "page"]);
      // What stops a fill while the frames are read keeps the card off the page and out of the frames.
      const stopAfter = async (allowed: number, html: string) => ((asks = allowed), await fill(html).finally(() => (asks = Infinity)));
      for (const [allowed, html] of [[0, own + both], [1, both], [0, field], [0, field + hidden]] as const) assert.deepEqual(await stopAfter(allowed, html), ["stopped", []], html);
      // Between two fields, what is typed already is told.
      for (const [allowed, names, held] of [[2, "name", ["Jun Kim"]], [3, "number,name", [number, "Jun Kim"]]] as const) assert.deepEqual(await stopAfter(allowed, own + both), [["partial", names], held]);
      // A field the agent names gets a part only when it asks for it. A sandboxed gateway and many frames change nothing.
      for (const html of ["", both]) assert.deepEqual(await fill('<input id="mine" name="gift">' + html, { number }, "mine"), html ? [["complete", "number"], [number]] : [["none", ""], []]);
      assert.deepEqual(await fill('<input name="cardNumber" id="mine">' + field + "<iframe></iframe>".repeat(65) + other.replace("<iframe", "<iframe sandbox"), { number }, "mine"), [["complete", "number"], [number]]);
      assert.deepEqual(await fill(both, { number, cvc: card.cvc }), [["complete", "number,cvc"], [number, "839"]]);
      assert.deepEqual(await fill(`<form>${field}</form>` + hidden, { number }), [["complete", "number"], [number]]);
      const late = other.replace("<iframe", '<p style="height:9000px"></p><iframe loading="lazy"');
      for (const html of [own + frame("js.stripe.com/rest"), both + other, field + both, both + late, own + gift, own + hidden, "<form><input autofocus></form><form>" + field + "</form>" + hidden])
        assert.deepEqual(await fill(html), ["card_form_unclear", []], html);
      for (const html of [frame("ads.shop.test"), frame("promo.test"), frame("js.stripe.com:8443/number") + frame("promo.test")]) assert.deepEqual(await fill(html), ["top_origin_mismatch", []], html);
      assert.deepEqual(await fill(frame("ads.test")), [["none", ""], []]);
      // A host the person blocked is no gateway.
      installAgentBrowserPolicy({ generation: 1, agentAccess: true, blockedBrowserHosts: ["stripe.com"], captureRedaction: "all" });
      assert.deepEqual(await fill(both), [["none", ""], []]);
    } finally {
      resetAgentBrowserPolicyFloor();
      installAgentBrowserPolicy({ generation: 1, agentAccess: true, blockedBrowserHosts: [], captureRedaction: "all" });
      page.off("message", served);
      await page.sendCommand("Fetch.disable");
    }
  });

  it("types only the username while the page keeps its password field out of sight", async () => {
    const login = { username: "jun", password: "pw-1" };
    const hidden = ["pw.style.display = 'none'", "pw.style.visibility = 'hidden'", "pw.setAttribute('aria-hidden', 'true')", "pw.style.cssText = 'position:fixed;width:0;height:0;border:0;padding:0'", "pw.style.cssText = 'position:absolute;left:-9999px'", "pw.style.opacity = '0'", "const box = document.createElement('div'); box.style.opacity = '0'; pw.before(box); box.append(pw); 1"];
    for (const hide of hidden) {
      await open("/steps");
      await evaluate(hide);
      for (const target of [undefined, await nodeId("mail")]) {
        assert.deepEqual(await helpers.fillLoginFields(TAB, target, login, origin), { delivery: "partial", filledFields: ["username"] }, hide);
        assert.deepEqual(await evaluate("[changes.mail, pw.value, changes.pw ?? null]"), ["jun", "", null], hide);
      }
      assert.equal(await helpers.fillSecretField(TAB, await nodeId("pw"), "pw-1", origin), "field_mismatch", hide);
      // The next step shows it.
      await evaluate("pw.removeAttribute('style'); pw.removeAttribute('aria-hidden'); pw.parentElement.style.opacity = '1'");
      assert.equal(await helpers.fillSecretField(TAB, await nodeId("pw"), "pw-1", origin), "ok");
      assert.equal(await evaluate("changes.pw"), "pw-1");
    }
    // A form that is hidden as a whole, or a password field that was named, is filled as before.
    await open("/steps");
    await evaluate("document.forms[0].style.display = 'none'");
    assert.deepEqual(await helpers.fillLoginFields(TAB, undefined, login, origin), { delivery: "complete", filledFields: ["username", "password"] });
    await open("/steps");
    await evaluate("pw.style.display = 'none'");
    assert.deepEqual(await helpers.fillLoginFields(TAB, await nodeId("pw"), login, origin), { delivery: "complete", filledFields: ["username", "password"] });
  });

  it("fills no frame of another site, whatever origin the frame's scripts claim", async () => {
    const frameId = await openFrame();
    const target = await nodeId("pw", frameId);
    // The hostile frame answers the in-page origin check with the origin the secret is bound to.
    await evaluate(`Object.defineProperty(Node.prototype, "ownerDocument", { get: () => ({ defaultView: { location: { origin: "${origin}" } } }) }); 1`, frameId);
    assert.equal(await helpers.fillSecretField(TAB, target, "stolen", origin, "secret", frameId), "origin_mismatch");
    assert.equal(await helpers.fillSecretField(TAB, target, "stolen", origin, "secret", "UNKNOWN-FRAME"), "target_gone");
    assert.equal(await evaluate("pw.value", frameId), "");
    const honest = await openFrame();
    assert.equal(await helpers.fillSecretField(TAB, await nodeId("pw", honest), "pw-1", cross, "secret", honest), "top_origin_mismatch");
    assert.equal(await evaluate("pw.value", honest), "");
  });

  it("keeps a secret out of a hostile page that a pending navigation brings in", async () => {
    for (const withTarget of [false, true]) {
      await open("/inner");
      await evaluate("pw.focus()");
      const target = withTarget ? await nodeId("pw") : undefined;
      let release: () => void = () => undefined;
      hostileGate = new Promise((resolve) => (release = resolve));
      const loaded = new Promise<void>((resolve) => {
        const listener = (_event: unknown, method: string): void => {
          if (method !== "Page.loadEventFired") return;
          page.off("message", listener);
          resolve();
        };
        page.on("message", listener);
      });
      const navigated = page.sendCommand("Page.navigate", { url: `${cross}/hostile` });
      const filling = helpers.fillSecretField(TAB, target, "stolen", origin);
      release();
      await navigated;
      const outcome = await filling;
      await loaded;
      assert.equal(await evaluate("pw.value"), "", `outcome ${String(outcome)}`);
    }
  });

  it("refuses a sandboxed frame of the same site", async () => {
    const sandboxed = await openFrame("/sandbox", false);
    const top = (await page.sendCommand("Page.getFrameTree")) as { frameTree: { frame: { id: string } } };
    // Reached as an observed frame would be, whatever the observation policy says about it.
    const attached = new Promise<string>((resolve) => {
      const listener = (_event: unknown, method: string, params: unknown): void => {
        if (method === "Target.attachedToTarget") resolve((params as { sessionId: string }).sessionId);
      };
      page.on("message", listener);
    });
    await page.sendCommand("Target.setAutoAttach", { autoAttach: false, waitForDebuggerOnStart: false, flatten: true });
    await page.sendCommand("Target.setAutoAttach", { autoAttach: true, waitForDebuggerOnStart: false, flatten: true });
    const sessionId = await attached;
    const inSandbox = (method: string, params?: Record<string, unknown>) => page.sendCommand(method, params, sessionId);
    const direct = createAutomationDomHelpers(async (_tab, frameId) => ({
      isDestroyed: () => false,
      isDevToolsOpened: () => false,
      send: frameId === undefined ? (method, params) => page.sendCommand(method, params) : inSandbox,
    }));
    const found = (await inSandbox("Runtime.evaluate", { expression: "pw" })) as { result: { objectId: string } };
    const { node } = (await inSandbox("DOM.describeNode", { objectId: found.result.objectId })) as { node: { backendNodeId: number } };
    assert.equal(await direct.fillSecretField(TAB, node.backendNodeId, "stolen", origin, "secret", sandboxed), "origin_mismatch");
    const held = (await inSandbox("Runtime.evaluate", { expression: "pw.value", returnByValue: true })) as { result: { value: string } };
    assert.equal(held.result.value, "");

  });

  it("refuses a hostile frame of another origin on the same site, however its reference names the frame", async () => {
    await open("/framed");
    const topFrame = ((await page.sendCommand("Page.getFrameTree")) as { frameTree: { frame: { id: string } } }).frameTree.frame.id;
    const described = (await page.sendCommand("DOM.describeNode", { backendNodeId: await nodeId("g"), depth: -1, pierce: true })) as { node: { frameId: string } };
    const hostileFrame = described.node.frameId;
    const world = (await page.sendCommand("Page.createIsolatedWorld", { frameId: hostileFrame })) as { executionContextId: number };
    const found = (await page.sendCommand("Runtime.evaluate", { contextId: world.executionContextId, expression: "document.getElementById('pw')" })) as { result: { objectId: string } };
    const { node } = (await page.sendCommand("DOM.describeNode", { objectId: found.result.objectId })) as { node: { backendNodeId: number } };
    router.setInProcessFrames(TAB, [topFrame, hostileFrame]);
    for (const claimed of [undefined, topFrame, hostileFrame]) assert.equal(await helpers.fillSecretField(TAB, node.backendNodeId, "stolen", origin, "secret", claimed), "origin_mismatch");
    const held = (await page.sendCommand("Runtime.evaluate", { contextId: world.executionContextId, expression: "document.getElementById('pw').value", returnByValue: true })) as { result: { value: string } };
    assert.equal(held.result.value, "");
    // A frame that really has the bound origin is filled.
    assert.equal(await helpers.fillSecretField(TAB, await nodeId("f.contentDocument.getElementById('pw')"), "pw-1", origin), "ok");
    assert.equal(await evaluate("f.contentDocument.getElementById('pw').value"), "pw-1");
  });

  it("calls a fill uncertain when its field's frame leaves the page on the input", async () => {
    await open("/dir");
    await evaluate("new Promise((done) => { document.body.innerHTML = '<iframe id=own src=/inner></iframe>'; own.onload = () => { own.contentWindow.pw.oninput = (e) => { window.got = e.target.value; own.remove(); }; done(1); }; })");
    const { node } = (await page.sendCommand("DOM.describeNode", { backendNodeId: await nodeId("own") })) as { node: { frameId: string } };
    router.setInProcessFrames(TAB, [node.frameId]);
    assert.equal(await helpers.fillSecretField(TAB, await nodeId("own.contentWindow.pw"), "pw-1", origin, "secret", node.frameId), "unknown_after_effect");
    assert.equal(await evaluate("got"), "pw-1");
  });

  it("types without the page's own hooks on the field", async () => {
    await open("/inner");
    await evaluate("pw._valueTracker = { setValue() { throw new Error('hook'); } }; Object.defineProperty(pw, 'value', { set() { throw new Error('hook'); } }); 1");
    assert.equal(await helpers.fillSecretField(TAB, await nodeId("pw"), "pw-1", origin), "ok");
    assert.equal(await evaluate("Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').get.call(pw)"), "pw-1");
  });

  it("uploads through a button under a transparent file input, and not when a dialog covers both", async () => {
    const file = await write("photo.png");
    await open("/covered");
    assert.equal(await helpers.uploadFiles(TAB, await nodeId("pick"), [file]), "ok");
    assert.equal(await evaluate("picked"), "photo.png");
    // A label under its own file input opens the same chooser, by an upload or by a left click.
    await open("/covered");
    await evaluate("pick.outerHTML = pick.outerHTML.replaceAll('button', 'label').replace('id=', 'for=\"over\" id='); 1");
    assert.equal(await helpers.probeClickTarget(TAB, await nodeId("pick")), "via_label");
    assert.equal(await helpers.uploadFiles(TAB, await nodeId("pick"), [file]), "ok");
    // Another control's input over the button is not the button's own: its upload must not get the file.
    for (const move of ["document.body.append(over)", "const d = document.createElement('div'); d.setAttribute('role', 'dialog'); pick.parentElement.append(d); d.append(over)", "pick.after(over); over.insertAdjacentHTML('afterend', '<input type=file>')", "const form = document.createElement('form'); form.innerHTML = '<input name=contains>'; const [button, input] = [pick, over]; button.parentElement.replaceWith(form); form.append(button, input)"]) {
      await open("/covered");
      await evaluate(`(() => { ${move}; })()`);
      assert.equal(await helpers.uploadFiles(TAB, await nodeId("pick"), [file]), "occluded", move);
      assert.equal(await evaluate("window.picked"), undefined);
    }
    await open("/covered");
    await evaluate(`document.body.insertAdjacentHTML("beforeend", '<div style="position:fixed;inset:0;z-index:9"></div>')`);
    assert.equal(await helpers.uploadFiles(TAB, await nodeId("pick"), [file]), "occluded");
  });

  it("uploads through a button that lies under a sticky header, and through none a banner keeps covered", async () => {
    const file = await write("photo.png");
    const bar = '<div id="bar" style="position:fixed;top:0;left:0;right:0;height:90px;z-index:9;background:#ccc"></div>';
    await open("/covered");
    await evaluate(`document.body.insertAdjacentHTML("beforeend", '${bar}<div style="height:3000px"></div>'); pick.parentElement.style.cssText = "position:absolute;top:1000px;left:0"; scrollTo(0, 1010)`);
    assert.equal(await helpers.probeClickTarget(TAB, await nodeId("pick")), "occluded_by_sticky");
    assert.equal(await helpers.uploadFiles(TAB, await nodeId("pick"), [file]), "ok");
    assert.equal(await evaluate("picked"), "photo.png");
    // At the top of the page there is nowhere to scroll to.
    await open("/covered");
    await evaluate(`document.body.insertAdjacentHTML("beforeend", '${bar}')`);
    assert.equal(await helpers.uploadFiles(TAB, await nodeId("pick"), [file]), "scrolled_occluded");
    assert.equal(await evaluate("window.picked"), undefined);
  });

  it("counts a sticky header of the parent page over an iframe as covering it", async () => {
    const frameId = await openFrame();
    const target = await nodeId("pick", frameId);
    await evaluate(`document.body.insertAdjacentHTML("beforeend", '<div style="position:fixed;top:0;left:0;right:0;height:200px;z-index:9"></div>')`);
    assert.equal(await helpers.probeClickTarget(TAB, target, { frameId, point: { x: 135, y: 105 } }), "occluded");
    // Also when a bar of the frame itself lies over the target.
    await evaluate(`document.body.insertAdjacentHTML('beforeend', '<div style="position:fixed;top:0;left:0;right:0;height:70px"></div>')`, frameId);
    assert.equal(await helpers.probeClickTarget(TAB, target, { frameId }), "occluded");
    await evaluate("document.body.lastElementChild.remove()");
    assert.equal(await helpers.probeClickTarget(TAB, target, { frameId }), "occluded_by_sticky");
  });

  it("tests the point a click goes to, also for a frame and for an input without any size", async () => {
    const frameId = await openFrame();
    await evaluate("pick.outerHTML = '<div style=\"width:200px;font:20px/40px monospace\"><input id=\"none\" type=\"checkbox\" style=\"position:absolute;top:5px;left:5px;width:0;height:0;margin:0;border:0;appearance:none\"><a id=\"link\" href=\"#\"><i style=\"display:inline-block;width:120px\"></i>one two three four</a></div>'; 1", frameId);
    await evaluate("document.body.insertAdjacentHTML('beforeend', '<form style=\"position:fixed;left:0;top:0;width:400px;height:70px;z-index:9\"><input name=\"matches\" hidden></form>'); 1");
    for (const id of ["link", "none"]) {
      const { quads } = (await router.sendForFrame(TAB, page, "DOM.getContentQuads", { backendNodeId: await nodeId(id, frameId) }, frameId)) as { quads: number[][] };
      const [left = 0, top = 0, right = 0, , , bottom = 0] = quads[0] ?? [];
      await evaluate("document.forms[0].style.height = '" + String((top + bottom) / 2 + 2) + "px'; 1");
      assert.equal(await helpers.probeClickTarget(TAB, await nodeId(id, frameId), { frameId, point: { x: (left + right) / 2, y: (top + bottom) / 2 } }), "occluded", id);
    }
  });

  it("finds the elements of an iframe a transform scales where the page draws them", async () => {
    await openFrame();
    for (const transform of ["scale(0.5)", "scale(1.5, 0.75)", "none"]) {
      // Chrome sends a click to the frame that was drawn there last, so the new place is drawn first.
      await evaluate(`f.style.transformOrigin = "0 0"; f.style.transform = "${transform}"; new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(() => done(1))))`);
      const frameId = ((await page.sendCommand("DOM.describeNode", { backendNodeId: await nodeId("f") })) as { node: { frameId: string } }).node.frameId;
      await evaluate("window.hits = 0; pick.onclick = () => { hits += 1; }; 1", frameId);
      const { quads } = (await router.sendForFrame(TAB, page, "DOM.getContentQuads", { backendNodeId: await nodeId("pick", frameId) }, frameId)) as { quads: number[][] };
      const [left = 0, top = 0, right = 0, , , bottom = 0] = quads[0] ?? [];
      // The upper left and lower right corners of the button: a wrong scale misses one of them.
      for (const [x, y] of [[left + 3, top + 3], [right - 3, bottom - 3]] as const)
        for (const type of ["mousePressed", "mouseReleased"]) await page.sendCommand("Input.dispatchMouseEvent", { type, x, y, button: "left", clickCount: 1 });
      assert.equal(await evaluate("hits", frameId), 2, transform);
    }
  });

  it("sees a parent dialog over an iframe, and answers from the frame when nothing covers it", async () => {
    const frameId = await openFrame();
    const target = await nodeId("pick", frameId);
    const point = { x: 50 + 5 + 80, y: 60 + 5 + 40 };
    assert.equal(await helpers.probeClickTarget(TAB, target, { frameId, point }), "visible");
    await evaluate(`document.body.insertAdjacentHTML("beforeend", '<div id="modal" style="position:fixed;inset:0;z-index:9"></div>')`);
    assert.equal(await helpers.probeClickTarget(TAB, target, { frameId, point }), "occluded");
    assert.equal(await helpers.probeClickTarget(TAB, target, { frameId }), "occluded", "the point is read from the target");
    await evaluate("modal.remove()");
    await evaluate(`document.body.insertAdjacentHTML("beforeend", '<div style="position:absolute;inset:0"></div>')`, frameId);
    assert.equal(await helpers.probeClickTarget(TAB, target, { frameId, point }), "occluded", "an overlay inside the frame");
  });

  it("chooses a file through a button in an iframe, and refuses a covered button without clicking", async () => {
    const file = await write("report.txt");
    const frameId = await openFrame();
    const button = await nodeId("pick", frameId);
    assert.equal(await helpers.uploadFiles(TAB, button, [file], frameId), "ok");
    assert.equal(await evaluate("picked", frameId), "report.txt");
    await evaluate("picked = ''; pick.addEventListener('mousedown', () => { window.pressed = true; }); 1", frameId);
    await evaluate(`document.body.insertAdjacentHTML("beforeend", '<div style="position:fixed;inset:0"></div>')`);
    assert.equal(await helpers.uploadFiles(TAB, button, [file], frameId), "occluded");
    assert.deepEqual(await evaluate("[picked, window.pressed === true]", frameId), ["", false]);
  });

  it("drops the files on a drop zone that opens no chooser, and only there", async () => {
    for (const [setup, answer, log] of [
      ["1", "unknown_after_effect", []], // The page only keeps the browser from opening a file.
      ["block(document.body)", "unknown_after_effect", []],
      ["block(window, true)", "unknown_after_effect", []],
      ["take(), zone.onclick = () => zone.replaceWith(zone.cloneNode(true))", "unknown_after_effect", []],
      ["take()", "unknown_after_effect", ["image/png0", "dropped", "photo.png:x"]],
      ["take(), zone.addEventListener('drop', (e) => e.preventDefault())", "ok", ["image/png0", "dropped", "photo.png:x"]],
    ] as const) {
      await open("/drop");
      assert.deepEqual([await helpers.uploadFiles(TAB, await nodeId(`${setup}, zone`), [await write("photo.png")]), await evaluate("log")], [answer, log], setup);
    }
  });

  it("uploads one directory to a webkitdirectory input only", async () => {
    const album = join(dir, "album");
    await mkdir(join(album, "sub"), { recursive: true });
    for (const name of ["a.txt", "sub/b.txt"]) await write(join("album", name));
    await open("/dir");
    assert.equal(await helpers.uploadFiles(TAB, await nodeId("plain"), [album], undefined, undefined, true), "params_not_allowed");
    assert.equal(await helpers.uploadFiles(TAB, await nodeId("dir"), [join(album, "a.txt")]), "params_not_allowed");
    const changed = evaluate("new Promise((resolve) => dir.addEventListener('change', () => resolve(picked), { once: true }))");
    assert.equal(await helpers.uploadFiles(TAB, await nodeId("dir"), [album], undefined, undefined, true), "ok");
    assert.equal(await changed, "album/a.txt,album/sub/b.txt");
  });
});
