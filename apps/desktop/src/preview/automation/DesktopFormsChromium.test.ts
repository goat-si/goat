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
import type { FrameTreeNode } from "./ObservationDraftBuilder.ts";
import { createOopifRouter } from "./OopifRouting.ts";
import { buildVirtualClipboardPasteExpression } from "./virtualClipboardPaste.ts";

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

const pages = (cross: string): Record<string, string> => ({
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
  "/outer": `<!doctype html><style>body{margin:0}iframe{position:absolute;left:50px;top:60px;width:400px;height:300px;border:5px solid}</style>
    <iframe id="f" src="${cross}/inner"></iframe>`,
  "/inner": `<!doctype html><style>body{margin:0}</style>
    <button id="pick" style="position:absolute;left:20px;top:20px;width:120px;height:40px">Pick</button><input id="file" type="file" hidden>
    <input id="pw" type="password" style="position:absolute;left:20px;top:90px">
    <script>
      pick.onclick = () => file.click();
      file.onchange = () => { window.picked = [...file.files].map((x) => x.name).join(); };
    </script>`,
  "/dir": `<!doctype html><input id="dir" type="file" webkitdirectory><input id="plain" type="file">
    <script>dir.onchange = () => { window.picked = [...dir.files].map((x) => x.webkitRelativePath).sort().join(); };</script>`,
});

describe("form helpers on real Chrome", { skip: TEST_CHROME === undefined ? "no Chrome or Chromium installed" : false }, () => {
  let page: HeadlessPage;
  let server: NodeHttp.Server;
  let origin = "";
  let cross = "";
  const router = createOopifRouter();
  const helpers = createAutomationDomHelpers(async (tabId, frameId) => ({
    isDestroyed: () => false,
    isDevToolsOpened: () => false,
    send: (method, params) => router.sendForFrame(tabId, page, method, params, frameId),
    sendMain: (method, params) => page.sendCommand(method, params),
    onMessage: (listener) => page.on("message", listener),
    offMessage: (listener) => page.off("message", listener),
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
  const open = async (path: string): Promise<void> => {
    router.clearTab(TAB);
    const loaded = new Promise<void>((resolve) => {
      const listener = (_event: unknown, method: string, _params: unknown, sessionId?: string): void => {
        if (method !== "Page.loadEventFired" || sessionId !== undefined) return;
        page.off("message", listener);
        resolve();
      };
      page.on("message", listener);
    });
    await page.sendCommand("Page.navigate", { url: `${origin}${path}` });
    await loaded;
  };
  /** Records the iframe through the stitcher observe() uses, and answers its frame id. */
  const openFrame = async (): Promise<string> => {
    await open("/outer");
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
    assert.ok(draft.frames.some((frame) => frame.frameId === described.node.frameId && frame.omitted === undefined), "the iframe was observed");
    return described.node.frameId;
  };

  before(async () => {
    server = NodeHttp.createServer((request, response) => {
      const port = (server.address() as AddressInfo).port;
      response.writeHead(200, { "content-type": "text/html; charset=utf-8" });
      response.end(pages(`http://localhost:${port}`)[request.url ?? ""] ?? "");
    });
    await new Promise<void>((resolve) => server.listen(0, () => resolve()));
    const { port } = server.address() as AddressInfo;
    origin = `http://127.0.0.1:${port}`;
    cross = `http://localhost:${port}`;
    page = await openHeadlessPage();
    await page.sendCommand("Page.enable");
    await page.sendCommand("DOM.enable");
  });
  after(async () => {
    await page?.close();
    await new Promise<void>((resolve) => server?.close(() => resolve()));
  });

  it("writes controlled inputs so the framework sees the change, and picks the option that was asked for", async () => {
    await open("/forms");
    assert.equal(await helpers.setSpecializedInputValue(TAB, await nodeId("date"), "2026-12-23"), "ok");
    assert.equal(await evaluate("changes.date"), "2026-12-23");
    assert.equal(await helpers.selectOption(TAB, await nodeId("dup"), { label: "Second" }), "ok");
    assert.equal(await evaluate("dup.selectedIndex"), 1);
  });

  it("pastes into fields without a text selection and leaves a field that rejects the text unchanged", async () => {
    await open("/forms");
    const paste = async (id: string, text: string) => {
      await evaluate(`${id}.focus()`);
      return (await evaluate(buildVirtualClipboardPasteExpression(text))) as { insertedFallback: boolean };
    };
    assert.equal((await paste("mail", "goat.test")).insertedFallback, true);
    assert.equal(await evaluate("changes.mail"), "a@goat.test");
    assert.equal((await paste("num", "abc")).insertedFallback, false);
    assert.equal(await evaluate("num.value"), "7");
    assert.equal((await paste("box", "abc")).insertedFallback, false);
    assert.equal(await evaluate("box.value"), "on");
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

  it("fills a frame only when its real origin matches, whatever the frame's scripts claim", async () => {
    const frameId = await openFrame();
    const target = await nodeId("pw", frameId);
    // The hostile frame answers the in-page origin check with the origin the secret is bound to.
    await evaluate(`Object.defineProperty(Node.prototype, "ownerDocument", { get: () => ({ defaultView: { location: { origin: "${origin}" } } }) }); 1`, frameId);
    assert.equal(await helpers.fillSecretField(TAB, target, "stolen", origin, "secret", frameId), "origin_mismatch");
    assert.equal(await helpers.fillSecretField(TAB, target, "stolen", origin, "secret", "UNKNOWN-FRAME"), "origin_mismatch");
    assert.equal(await evaluate("pw.value", frameId), "");
    const honest = await openFrame();
    assert.equal(await helpers.fillSecretField(TAB, await nodeId("pw", honest), "pw-1", cross, "secret", honest), "ok");
    assert.equal(await evaluate("pw.value", honest), "pw-1");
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
    const dir = await mkdtemp(join(tmpdir(), "goat2-forms-"));
    try {
      const file = join(dir, "report.txt");
      await writeFile(file, "x");
      const frameId = await openFrame();
      const button = await nodeId("pick", frameId);
      assert.equal(await helpers.uploadFiles(TAB, button, [file], frameId), "ok");
      assert.equal(await evaluate("picked", frameId), "report.txt");
      await evaluate("picked = ''; pick.addEventListener('mousedown', () => { window.pressed = true; }); 1", frameId);
      await evaluate(`document.body.insertAdjacentHTML("beforeend", '<div style="position:fixed;inset:0"></div>')`);
      assert.equal(await helpers.uploadFiles(TAB, button, [file], frameId), "occluded");
      assert.deepEqual(await evaluate("[picked, window.pressed === true]", frameId), ["", false]);
    } finally {
      await rm(dir, { recursive: true, force: true });
    }
  });

  it("uploads one directory to a webkitdirectory input only", async () => {
    const dir = await mkdtemp(join(tmpdir(), "goat2-forms-"));
    try {
      const album = join(dir, "album");
      await mkdir(join(album, "sub"), { recursive: true });
      await writeFile(join(album, "a.txt"), "a");
      await writeFile(join(album, "sub", "b.txt"), "b");
      await open("/dir");
      assert.equal(await helpers.uploadFiles(TAB, await nodeId("plain"), [album], undefined, undefined, true), "params_not_allowed");
      assert.equal(await helpers.uploadFiles(TAB, await nodeId("dir"), [join(album, "a.txt")]), "params_not_allowed");
      const changed = evaluate("new Promise((resolve) => dir.addEventListener('change', () => resolve(picked), { once: true }))");
      assert.equal(await helpers.uploadFiles(TAB, await nodeId("dir"), [album], undefined, undefined, true), "ok");
      assert.equal(await changed, "album/a.txt,album/sub/b.txt");
    } finally {
      await rm(dir, { recursive: true, force: true });
    }
  });
});
