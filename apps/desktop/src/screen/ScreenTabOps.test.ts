// Wave A-2 tests for all 22 new ScreenRelay browser ops, CaptureRedaction screenshot integration,
// DeliverySession masking on status/list_tabs/select_tab/evaluate, and the golden end-to-end flow.
import { strict as assert } from "node:assert";
import * as fs from "node:fs/promises";
import * as os from "node:os";
import * as path from "node:path";
import { test } from "node:test";
import { createPreviewManager } from "../preview/Manager.ts";
import type { DesktopPreviewTabState } from "../preview/previewContracts.ts";
import type { PreviewPort } from "../preview/previewPort.ts";
import { deadlineClock, type AgentTabRef } from "../preview/automation/AutomationPort.ts";
import { createAutomationPorts, runtimeTabIdFor } from "../preview/automation/AutomationPorts.ts";
import { readyCdpStub } from "../preview/automation/testing/automationPorts.test.harness.ts";
import { makeArtifactPort, makeCaptureGuest, makeFakeCdp, pngImage, TOP_FRAME } from "../test-fixtures/captureTestkit.ts";
import { serveRequest } from "./ScreenRelay.ts";
import { serveExtendedTabOp } from "./ScreenTabOps.ts";

const EPOCH = "0123456789abcdef0123456789abcdef";
const THREAD = "goat2-local:thread-a2";
const OTHER_THREAD = "goat2-local:thread-other";
const reqId = (n: number) => `${EPOCH}.host0123456789abcdef-1:${n}`;

/** Minimal 24-byte PNG header carrying an IHDR chunk with exact width x height. */
function pngWithSize(width: number, height: number): Buffer {
  const buf = Buffer.alloc(33);
  Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]).copy(buf, 0);
  buf.writeUInt32BE(13, 8);
  buf.write("IHDR", 12, "ascii");
  buf.writeUInt32BE(width, 16);
  buf.writeUInt32BE(height, 20);
  return buf;
}

function makeObserveSources(options: {
  readonly frameId?: string;
  readonly url: string;
  readonly title: string;
  readonly text: string;
  readonly buttonName?: string;
  readonly secretValue?: string;
}) {
  const frameId = options.frameId ?? "frame-1";
  const strings = [
    "",
    "HTML",
    "BODY",
    "INPUT",
    "BUTTON",
    "P",
    "type",
    "password",
    "checkbox",
    "name",
    "api_key",
    "visible",
    "none",
    options.text,
    options.buttonName ?? "Submit",
    options.url,
    frameId,
  ];
  const idx = (s: string) => {
    let i = strings.indexOf(s);
    if (i === -1) {
      i = strings.length;
      strings.push(s);
    }
    return i;
  };
  const secretIdx = options.secretValue !== undefined ? idx(options.secretValue) : -1;
  return {
    snapshot: {
      strings,
      documents: [
        {
          documentURL: idx(options.url),
          frameId: idx(frameId),
          nodes: {
            parentIndex: [-1, 0, 1, 1, 1],
            nodeType: [9, 1, 1, 1, 3],
            nodeName: [idx("#document"), idx("BODY"), idx("INPUT"), idx("INPUT"), idx("#text")],
            backendNodeId: [1, 2, 10, 11, 12],
            attributes: [
              [],
              [],
              [idx("type"), idx("password"), idx("name"), idx("api_key")],
              [idx("type"), idx("checkbox")],
              [],
            ],
            inputChecked: { index: [3] },
            ...(secretIdx >= 0 ? { inputValue: { index: [2], value: [secretIdx] } } : {}),
          },
          layout: {
            nodeIndex: [2, 3, 4],
            bounds: [
              [10, 20, 200, 30],
              [10, 60, 100, 40],
              [10, 120, 300, 20],
            ],
            styles: [
              [idx("visible"), idx("none"), idx("none")],
              [idx("visible"), idx("none"), idx("none")],
              [idx("visible"), idx("none"), idx("none")],
            ],
            text: [-1, -1, idx(options.text)],
          },
        },
      ],
    },
    ax: [
      { backendDOMNodeId: 10, role: { value: "textbox" }, name: { value: "Secret" } },
      { backendDOMNodeId: 11, role: { value: "checkbox" }, name: { value: options.buttonName ?? "Agree" } },
      { backendDOMNodeId: 12, role: { value: "StaticText" }, name: { value: options.text } },
    ],
    frameTree: { frame: { id: frameId, url: options.url }, childFrames: [] },
    title: options.title,
    cookies: [{ name: "session", value: "super-secret-cookie-value-999" }],
  };
}

function makeFakeState(tabId: string, over: Partial<DesktopPreviewTabState> = {}): DesktopPreviewTabState {
  return {
    tabId,
    webContentsId: 42,
    navStatus: { kind: "Success", url: "https://example.test/app", title: "App" },
    canGoBack: false,
    canGoForward: false,
    zoomFactor: 1,
    pictureInPicture: false,
    colorScheme: "system",
    audioMuted: false,
    audible: false,
    controller: "agent",
    capturing: false,
    updatedAt: "now",
    ...over,
  };
}

test("golden end-to-end: open -> observe -> type_text -> press_key(Enter) -> wait_for -> redacted screenshot -> close", async (t) => {
  const logs: string[] = [];
  let guestRef: ReturnType<typeof makeCaptureGuest> | null = null;
  const png = pngWithSize(640, 480);
  const cdp = makeFakeCdp({ frames: [TOP_FRAME] });
  // Extend fake CDP command handler to support DOMSnapshot / AX / geometry / input methods for the full flow.
  const baseSend = cdp.debuggee.sendCommand;
  const cdpCommands: Array<{ method: string; params: Record<string, unknown> }> = [];
  let observeText = "Initial Page";
  cdp.debuggee.sendCommand = (async (method: string, params: Record<string, unknown> = {}, sessionId?: string) => {
    cdpCommands.push({ method, params });
    if (method === "Performance.enable" || method === "Performance.disable" || method === "Accessibility.disable") return {};
    if (method === "Performance.getMetrics") return { metrics: [{ name: "Nodes", value: 12 }] };
    if (method === "DOMSnapshot.captureSnapshot") {
      return makeObserveSources({ frameId: "top", url: "https://example.test/search", title: "Search", text: observeText }).snapshot;
    }
    if (method === "Accessibility.getFullAXTree") {
      return { nodes: makeObserveSources({ frameId: "top", url: "https://example.test/search", title: "Search", text: observeText }).ax };
    }
    if (method === "Page.getFrameTree" && sessionId === undefined) {
      return { frameTree: { frame: { id: "top", url: "https://example.test/search" }, childFrames: [] } };
    }
    if (method === "Network.getCookies") return { cookies: [] };
    if (method === "DOM.getContentQuads") return { quads: [[10, 20, 210, 20, 210, 50, 10, 50]] };
    if (method === "Input.dispatchKeyEvent" && params["key"] === "Enter" && params["type"] === "keyDown") {
      observeText = "Results Ready";
    }
    return baseSend(method, params, sessionId);
  }) as typeof cdp.debuggee.sendCommand;

  const guest = makeCaptureGuest({
    id: 42,
    capturePage: async () => pngImage(png),
    cdp,
  });
  guestRef = guest;

  const port: PreviewPort = {
    fromId: (id) => (id === 42 ? (guestRef?.wc as unknown as Electron.WebContents) : null),
    platform: "darwin",
    now: () => Date.UTC(2026, 11, 1, 12),
    setTimeout: (cb, ms) => setTimeout(cb, ms),
    clearTimeout: (h) => clearTimeout(h as ReturnType<typeof setTimeout>),
    log: (line) => logs.push(line),
  };
  const artifacts = makeArtifactPort();
  const manager = createPreviewManager(port, {
    artifacts,
    egress: { lookup: async () => [{ address: "93.184.216.34", family: 4 }] },
  });
  // The renderer's side of each agent tab request runs here; the test awaits it rather than a guessed number of turns.
  const spawned: Array<Promise<unknown>> = [];
  const rendererDone = () => Promise.all(spawned.splice(0));
  const offAgent = manager.subscribeAgentTabRequests((request) => {
    const rt = runtimeTabIdFor(request.threadKey, request.tabId)!;
    spawned.push(request.action === "open" ? manager.createTab(rt).then(() => manager.registerWebview(rt, 42)) : manager.closeTab(rt));
  });
  t.after(async () => { offAgent(); await manager.destroy(); });

  const automationPort = manager.automation.portFor(THREAD);
  const now = deadlineClock;
  const deadline = now() + 60_000;
  const openRes = await serveRequest(
    automationPort,
    `${manager.automation.epoch}.host0123456789abcdef-1:1`,
    { op: "open", url: "https://example.test/search" },
    deadline,
    now,
  );
  assert.equal(openRes.kind, "ok");
  const tabRef = openRes.tabRef!;
  await rendererDone();

  const obsRes = await serveRequest(
    automationPort,
    `${manager.automation.epoch}.host0123456789abcdef-1:2`,
    { op: "observe", tabRef },
    deadline,
    now,
  );
  assert.equal(obsRes.kind, "ok");

  const typeRes = await serveRequest(
    automationPort,
    `${manager.automation.epoch}.host0123456789abcdef-1:3`,
    { op: "type_text", tabRef, target: { kind: "ref", elementRef: { backendNodeId: 10 } }, text: "hello world" },
    deadline,
    now,
  );
  assert.equal(typeRes.kind, "ok");
  assert.equal(typeRes.receipt?.requestId, `${manager.automation.epoch}.host0123456789abcdef-1:3`);
  assert.ok(cdpCommands.some((c) => c.method === "Input.insertText" && c.params["text"] === "hello world"));

  const keyRes = await serveRequest(
    automationPort,
    `${manager.automation.epoch}.host0123456789abcdef-1:4`,
    { op: "press_key", tabRef, key: "Enter" },
    deadline,
    now,
  );
  assert.equal(keyRes.kind, "ok");
  assert.equal(keyRes.receipt?.requestId, `${manager.automation.epoch}.host0123456789abcdef-1:4`);

  const waitRes = await serveRequest(
    automationPort,
    `${manager.automation.epoch}.host0123456789abcdef-1:5`,
    { op: "wait_for", tabRef, condition: { text: "Results Ready" }, timeoutMs: 5_000 },
    deadline,
    now,
  );
  assert.equal(waitRes.kind, "ok");
  assert.equal((waitRes.value as { status: string; met: boolean }).status, "met");
  assert.equal((waitRes.value as { status: string; met: boolean }).met, true);

  const shotRes = await serveRequest(
    automationPort,
    `${manager.automation.epoch}.host0123456789abcdef-1:6`,
    { op: "screenshot", tabRef },
    deadline,
    now,
  );
  assert.equal(shotRes.kind, "ok");
  const shotVal = shotRes.value as { mimeType: string; base64: string; width: number; height: number };
  assert.equal(shotVal.mimeType, "image/png");
  assert.equal(shotVal.width, 640);
  assert.equal(shotVal.height, 480);
  assert.equal(shotVal.base64, png.toString("base64"));
  // CaptureRedaction ran its full verify + cleanup cycle and wrote NO unrequested file to disk!
  assert.equal(cdp.helperCalls.filter((h) => h.method === "verify").length, 3);
  assert.equal(cdp.helperCalls.at(-1)?.method, "cleanup");
  assert.equal(artifacts.writeFile.mock.callCount(), 0);

  // If CaptureRedaction verification fails, screenshot is refused with redaction_refused!
  cdp.setVerify("top", [{ ok: true, forced: 0, failures: 0 }, { ok: false, forced: 1, failures: 1 }]);
  const refusedShot = await serveRequest(
    automationPort,
    `${manager.automation.epoch}.host0123456789abcdef-1:7`,
    { op: "screenshot", tabRef },
    deadline,
    now,
  );
  assert.deepEqual(refusedShot, { kind: "refused", reason: "redaction_refused", diagnostic: { rule: "mask_moved", category: "none", phase: "verify", elementRole: "none", frameKind: "top" } });

  const closeRes = await serveRequest(
    automationPort,
    `${manager.automation.epoch}.host0123456789abcdef-1:8`,
    { op: "close", tabRef },
    deadline,
    now,
  );
  assert.equal(closeRes.kind, "ok");
  await rendererDone();
  const afterClose = await serveRequest(
    automationPort,
    `${manager.automation.epoch}.host0123456789abcdef-1:9`,
    { op: "status", tabRef },
    deadline,
    now,
  );
  assert.deepEqual(afterClose, { kind: "refused", reason: "tab_closed" });
});

test("all 22 new ops work over AutomationPorts + ScreenRelay with masking, ledger idempotency, and safety refusals", async (t) => {
  const tabs = new Map<string, DesktopPreviewTabState>();
  const listeners = new Set<(id: string, state: DesktopPreviewTabState) => void>();
  const sentCdp: Array<{ method: string; params: Record<string, unknown> }> = [];
  const reloads: boolean[] = [];
  const uploads: Array<{ backendNodeId: number; files: ReadonlyArray<string> }> = [];
  const selects: Array<{ backendNodeId: number; value?: string; label?: string }> = [];
  const textSelects: Array<{ backendNodeId: number; text: string }> = [];
  let evalResult: unknown = { greeting: "hello super-secret-cookie-value-999" };
  let nextTab = 0;

  const setTab = (id: string, state: DesktopPreviewTabState) => {
    tabs.set(id, state);
    for (const l of [...listeners]) l(id, state);
  };

  const ports = createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => `tab-${++nextTab}`,
    renderer: {
      open: ({ threadKey, tabId, url }) => {
        const rt = runtimeTabIdFor(threadKey, tabId)!;
        queueMicrotask(() =>
          setTab(rt, makeFakeState(rt, { navStatus: { kind: "Success", url, title: "Title super-secret-cookie-value-999" } })),
        );
        return true;
      },
      close: ({ threadKey, tabId }) => {
        const rt = runtimeTabIdFor(threadKey, tabId)!;
        const last = tabs.get(rt);
        tabs.delete(rt);
        if (last) for (const l of [...listeners]) l(rt, { ...last, webContentsId: null, navStatus: { kind: "Idle" } });
      },
    },
    tabs: {
      state: (id) => tabs.get(id) ?? null,
      subscribe: (l) => (listeners.add(l), () => listeners.delete(l)),
      navigate: async () => undefined,
      goBack: async () => undefined,
      goForward: async () => undefined,
      reload: async (_id, ignoreCache) => void reloads.push(ignoreCache),
      observeSources: async () =>
        makeObserveSources({
          url: "https://example.test/page?s=super-secret-cookie-value-999",
          title: "Page super-secret-cookie-value-999",
          text: "Visible body text",
          buttonName: "Go",
          secretValue: "my-password-123",
        }),
      cdp: async () => ({
        devtoolsOpen: () => false,
        onEvent: () => () => undefined,
        onDetach: () => () => undefined,
        send: async (method, params) => {
          if (method === "DOM.getDocument") return { root: { nodeId: 1 } };
          sentCdp.push({ method, params });
          if (method === "DOM.getContentQuads") return { quads: [[10, 20, 110, 20, 110, 60, 10, 60]] };
          if (method === "Page.getLayoutMetrics") return { cssLayoutViewport: { pageX: 0, pageY: 0, clientWidth: 800, clientHeight: 600 } };
          return {};
        },
      }),
      captureRedactedPng: async () => ({ png: pngWithSize(320, 240), width: 320, height: 240 }),
      querySelector: async (_id, selector) => ({ backendNodeId: selector === "#missing" ? null : selector === "#file" ? 20 : 11 }),
      uploadFiles: async (_id, backendNodeId, files, _frameId, _deadlineAt, directory) => {
        if (backendNodeId !== 20) return "field_mismatch";
        // As the DOM action does for an input without webkitdirectory.
        if (directory === true) return "params_not_allowed";
        uploads.push({ backendNodeId, files });
        return "ok";
      },
      selectOption: async (_id, backendNodeId, opts) => {
        selects.push({ backendNodeId, ...opts });
        return "ok";
      },
      selectTextInNode: async (_id, backendNodeId, opts) => {
        textSelects.push({ backendNodeId, text: opts.text });
        return "ok";
      },
      evaluateExpression: async () => ({ value: evalResult }),
    },
  });

  t.after(() => ports.destroy());
  const port = ports.portFor(THREAD);
  const otherPort = ports.portFor(OTHER_THREAD);
  const now = deadlineClock;
  const deadline = now() + 60_000;

  const openA = await serveRequest(port, reqId(1), { op: "open", url: "https://example.test/page?s=super-secret-cookie-value-999" }, deadline, now);
  assert.equal(openA.kind, "ok");
  const refA: AgentTabRef = openA.tabRef!;

  // Seed DeliverySession secrets via observe so cookie/field secrets are remembered for this thread.
  const obs = await serveRequest(port, reqId(2), { op: "observe", tabRef: refA }, deadline, now);
  assert.equal(obs.kind, "ok");

  // list_tabs & select_tab mask URLs/titles and isolate threads.
  const listed = await serveRequest(port, reqId(3), { op: "list_tabs" }, deadline, now);
  assert.equal(listed.kind, "ok");
  const listedTabs = (listed.value as { tabs: Array<{ tabId: string; url: string; title: string; kept: boolean }> }).tabs;
  assert.equal(listedTabs.length, 1);
  assert.ok(!listedTabs[0]!.url.includes("super-secret-cookie-value-999"));
  assert.ok(!listedTabs[0]!.title.includes("super-secret-cookie-value-999"));
  const otherListed = await serveRequest(otherPort, reqId(4), { op: "list_tabs" }, deadline, now);
  assert.deepEqual((otherListed as { value: { tabs: unknown[] } }).value.tabs, []);

  const selected = await serveRequest(port, reqId(5), { op: "select_tab", tabId: refA.tabId }, deadline, now);
  assert.equal(selected.kind, "ok");
  assert.deepEqual(selected.tabRef, refA);
  assert.ok(!(selected.value as { url: string }).url.includes("super-secret-cookie-value-999"));

  // claim & keep
  const claimed = await serveRequest(port, reqId(6), { op: "claim", tabRef: refA }, deadline, now);
  assert.equal(claimed.kind, "ok");
  assert.deepEqual(claimed.value, { claimed: true, controller: "agent" });
  const kept = await serveRequest(port, reqId(7), { op: "keep", tabRef: refA, reason: "for inspection" }, deadline, now);
  assert.equal(kept.kind, "ok");
  assert.deepEqual(kept.value, { kept: true, reason: "for inspection" });

  // status & read_page
  const statusRes = await serveRequest(port, reqId(8), { op: "status", tabRef: refA }, deadline, now);
  assert.equal(statusRes.kind, "ok");
  assert.equal((statusRes.value as { kept: boolean }).kept, true);
  assert.ok(!(statusRes.value as { url: string }).url.includes("super-secret-cookie-value-999"));

  const readRes = await serveRequest(port, reqId(9), { op: "read_page", tabRef: refA, maxChars: 200 }, deadline, now);
  assert.equal(readRes.kind, "ok");
  assert.match((readRes.value as { text: string }).text, /Visible body text/);

  // click + replay idempotency (second call with same reqId does not dispatch again)
  const clickId = reqId(10);
  const cdpBeforeClick = sentCdp.length;
  const click1 = await serveRequest(
    port,
    clickId,
    { op: "click", tabRef: refA, target: { kind: "selector", selector: "button" }, button: "left", count: 2, modifiers: ["shift"] },
    deadline,
    now,
  );
  assert.equal(click1.kind, "ok");
  assert.equal(click1.receipt?.requestId, clickId);
  const cdpAfterClick = sentCdp.length;
  const clickReplay = await serveRequest(
    port,
    clickId,
    { op: "click", tabRef: refA, target: { kind: "selector", selector: "button" }, button: "left", count: 2, modifiers: ["shift"] },
    deadline,
    now,
  );
  assert.equal(clickReplay.kind, "ok");
  assert.equal(clickReplay.receipt?.requestId, clickId);
  assert.equal(sentCdp.filter((c) => c.method === "Input.dispatchMouseEvent").length, sentCdp.slice(0, cdpAfterClick).filter((c) => c.method === "Input.dispatchMouseEvent").length);
  assert.ok(cdpAfterClick > cdpBeforeClick);

  // hover, scroll (viewport center + point), set_value, drag
  assert.equal((await serveRequest(port, reqId(11), { op: "hover", tabRef: refA, target: { kind: "point", point: { x: 50, y: 60 } } }, deadline, now)).kind, "ok");
  assert.equal((await serveRequest(port, reqId(12), { op: "scroll", tabRef: refA, deltaY: 250 }, deadline, now)).kind, "ok");
  assert.ok(sentCdp.some((c) => c.method === "Input.dispatchMouseEvent" && c.params["type"] === "mouseWheel" && c.params["x"] === 400 && c.params["y"] === 300));
  assert.equal((await serveRequest(port, reqId(13), { op: "set_value", tabRef: refA, target: { kind: "point", point: { x: 20, y: 20 } }, text: "abc" }, deadline, now)).kind, "ok");
  assert.equal((await serveRequest(port, reqId(14), { op: "drag", tabRef: refA, from: { kind: "point", point: { x: 10, y: 10 } }, to: { kind: "point", point: { x: 90, y: 90 } } }, deadline, now)).kind, "ok");

  // press_key blocks clipboard shortcuts (Ctrl+V / Meta+C)
  const blockedPaste = await serveRequest(port, reqId(15), { op: "press_key", tabRef: refA, key: "v", modifiers: ["ctrl"] }, deadline, now);
  assert.deepEqual(blockedPaste, { kind: "refused", reason: "params_not_allowed" });

  // select_text, select, upload, reload, dialog
  assert.equal((await serveRequest(port, reqId(16), { op: "select_text", tabRef: refA, target: { kind: "ref", elementRef: { backendNodeId: 12 } }, text: "Visible", selection: "text" }, deadline, now)).kind, "ok");
  assert.equal(textSelects.length, 1);
  assert.equal((await serveRequest(port, reqId(17), { op: "select", tabRef: refA, target: { kind: "selector", selector: "select" }, value: "us" }, deadline, now)).kind, "ok");
  assert.equal(selects.length, 1);
  const uploadDir = await fs.mkdtemp(path.join(os.tmpdir(), "goat2-upload-test-"));
  const uploadFile = path.join(uploadDir, "a.txt");
  await fs.writeFile(uploadFile, "hello");
  try {
    assert.equal((await serveRequest(port, reqId(18), { op: "upload", tabRef: refA, target: { kind: "selector", selector: "#file" }, files: [uploadFile] }, deadline, now)).kind, "ok");
    assert.equal(uploads.length, 1);
    // upload on non-file input -> field_mismatch
    assert.deepEqual(
      await serveRequest(port, reqId(19), { op: "upload", tabRef: refA, target: { kind: "ref", elementRef: { backendNodeId: 11 } }, files: [uploadFile] }, deadline, now),
      { kind: "refused", reason: "field_mismatch" },
    );
    // upload with relative, nonexistent, directory, or control-char path -> params_not_allowed pre-send
    for (const [idx, badPath] of ["relative.txt", path.join(uploadDir, "missing.txt"), uploadDir, "/tmp/a\n.txt"].entries()) {
      assert.deepEqual(
        await serveRequest(port, reqId(200 + idx), { op: "upload", tabRef: refA, target: { kind: "selector", selector: "#file" }, files: [badPath] }, deadline, now),
        { kind: "refused", reason: "params_not_allowed" },
        badPath,
      );
    }
    assert.equal(uploads.length, 1);
  } finally {
    await fs.rm(uploadDir, { recursive: true, force: true });
  }
  assert.equal((await serveRequest(port, reqId(21), { op: "reload", tabRef: refA, ignoreCache: true }, deadline, now)).kind, "ok");
  assert.deepEqual(reloads, [true], "the guest reloads itself");
  assert.equal((await serveRequest(port, reqId(22), { op: "dialog", tabRef: refA, accept: true, promptText: "yes" }, deadline, now)).kind, "ok");

  // verify_state & wait_for timeout
  const verified = await serveRequest(
    port,
    reqId(23),
    {
      op: "verify_state",
      tabRef: refA,
      condition: { loadState: "loaded", text: "Visible body text", target: { kind: "ref", elementRef: { backendNodeId: 11 } }, checked: true, enabled: true },
    },
    deadline,
    now,
  );
  assert.equal(verified.kind, "ok");
  assert.equal((verified.value as { met: boolean }).met, true);

  const timedOut = await serveRequest(
    port,
    reqId(24),
    { op: "wait_for", tabRef: refA, condition: { text: "Never Appears" }, timeoutMs: 0 },
    deadline,
    now,
  );
  assert.equal(timedOut.kind, "ok");
  assert.equal((timedOut.value as { status: string; met: boolean }).status, "timeout");
  assert.equal((timedOut.value as { status: string; met: boolean }).met, false);

  // evaluate masks secrets via DeliverySession and caps expression size at 16 KiB
  const evalOk = await serveRequest(port, reqId(25), { op: "evaluate", tabRef: refA, expression: "1 + 1" }, deadline, now);
  assert.equal(evalOk.kind, "ok");
  const evalVal = (evalOk.value as { result: { greeting: string } }).result.greeting;
  assert.ok(!evalVal.includes("super-secret-cookie-value-999"), "evaluate result must be masked through DeliverySession");
  const evalTooBig = await serveRequest(port, reqId(26), { op: "evaluate", tabRef: refA, expression: "x".repeat(16_385) }, deadline, now);
  assert.deepEqual(evalTooBig, { kind: "refused", reason: "params_not_allowed" });

  // screenshot
  const shot = await serveRequest(port, reqId(27), { op: "screenshot", tabRef: refA }, deadline, now);
  assert.equal(shot.kind, "ok");
  assert.equal((shot.value as { width: number; height: number }).width, 320);

  // select_text accepts 0-based occurrence (prelude.js convention) and role= selector works in wait_for.
  assert.equal(
    (
      await serveRequest(
        port,
        reqId(28),
        { op: "select_text", tabRef: refA, target: { kind: "ref", elementRef: { backendNodeId: 12 } }, text: "Visible", occurrence: 0 },
        deadline,
        now,
      )
    ).kind,
    "ok",
  );
  const roleWait = await serveRequest(
    port,
    reqId(29),
    { op: "wait_for", tabRef: refA, condition: { target: { kind: "selector", selector: "role=checkbox" }, checked: true }, timeoutMs: 5_000 },
    deadline,
    now,
  );
  assert.equal(roleWait.kind, "ok");
  assert.equal((roleWait.value as { met: boolean }).met, true);

  // select_tab matches masked URLs only (never raw unmasked secret query params)
  assert.deepEqual(
    await serveRequest(port, reqId(290), { op: "select_tab", url: "super-secret-cookie-value-999" }, deadline, now),
    { kind: "refused", reason: "tab_closed" },
  );

});

test("evaluate post-dispatch timeout settles as unknown (never claims nothingSent)", async (t) => {
  const states = new Map<string, DesktopPreviewTabState>();
  const subs = new Set<(id: string, state: DesktopPreviewTabState) => void>();
  const emit = (id: string, state: DesktopPreviewTabState) => {
    states.set(id, state);
    for (const listener of subs) listener(id, state);
  };
  let nextId = 0;
  const ports = createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => `eval-tab-${++nextId}`,
    renderer: {
      open: ({ threadKey, tabId, url }) => {
        const runtimeTabId = runtimeTabIdFor(threadKey, tabId)!;
        queueMicrotask(() => {
          emit(runtimeTabId, {
            tabId: runtimeTabId,
            webContentsId: 404,
            navStatus: { kind: "Success", url, title: "Eval" },
            canGoBack: false,
            canGoForward: false,
            zoomFactor: 1,
            pictureInPicture: false,
            colorScheme: "system",
            audioMuted: false,
            audible: false,
            controller: "agent",
            capturing: false,
            updatedAt: "2026-12-01T00:00:00.000Z",
          });
        });
      },
      close: () => undefined,
    },
    tabs: {
      state: (id) => states.get(id) ?? null,
      subscribe: (listener) => {
        subs.add(listener);
        return () => subs.delete(listener);
      },
      navigate: async () => undefined,
      goBack: async () => undefined,
      goForward: async () => undefined,
      observeSources: async () =>
        makeObserveSources({
          url: "https://example.test/",
          title: "Eval",
          text: "Eval body",
          secretValue: "fresh-password-secret-888",
        }),
      cdp: async () => readyCdpStub(),
      evaluateExpression: async () => "expired",
    },
  });
  t.after(() => ports.destroy());
  const port = ports.portFor(THREAD);
  const open = await serveRequest(port, reqId(100), { op: "open", url: "https://example.test/" }, deadlineClock() + 60_000, deadlineClock);
  assert.equal(open.kind, "ok");
  const timedOut = await serveRequest(
    port,
    reqId(101),
    { op: "evaluate", tabRef: open.tabRef!, expression: "while (true) {}" },
    deadlineClock() + 60_000,
    deadlineClock,
  );
  assert.deepEqual(timedOut, { kind: "unknown", reason: "lost_channel" });
});

test("P1-1: multi-step CDP ops return unknown (never refused/nothingSent) after an earlier step dispatched", async () => {
  const { serveExtendedTabOp } = await import("./ScreenTabOps.ts");
  const ref: AgentTabRef = { threadId: THREAD, tabId: "tab-1", generation: 1 };
  const makeFakePort = (refuseOnCall: number) => {
    let callCount = 0;
    return {
      version: 1,
      threadId: THREAD,
      epoch: EPOCH,
      cdp: async () => ({
        leaseId: "lease-1",
        ref,
        send: async (method: string, _params?: Record<string, unknown>, requestId?: string) => {
          callCount += 1;
          if (callCount === refuseOnCall) {
            return { kind: "refused" as const, reason: "user_in_control" as const, nothingSent: true as const, message: "taken over" };
          }
          if (method === "DOM.getContentQuads") return { result: { quads: [[10, 10, 50, 10, 50, 50, 10, 50]] } };
          return {
            result: {},
            ...(requestId ? { receipt: { kind: "dispatched" as const, requestId, ref, at: 1 } } : {}),
          };
        },
        end: () => undefined,
      }),
    } as unknown as Parameters<typeof serveExtendedTabOp>[0]["port"];
  };

  // set_value: click (move+press+release=3) + selectAll (4, 5) + Backspace (6, 7) dispatched, insertText (8) refused -> unknown
  assert.deepEqual(
    await serveExtendedTabOp({
      port: makeFakePort(8),
      op: "set_value",
      id: reqId(200),
      tabRef: ref,
      request: { op: "set_value", tabRef: ref, target: { kind: "point", point: { x: 20, y: 20 } }, text: "new" },
      deadline: deadlineClock() + 60_000,
      now: deadlineClock,
      maxReplyBytes: 1_000_000,
    }),
    { kind: "unknown", reason: "lost_channel" },
  );

  // press_key: keyDown (1) dispatched, keyUp (2) refused -> unknown
  assert.deepEqual(
    await serveExtendedTabOp({
      port: makeFakePort(2),
      op: "press_key",
      id: reqId(201),
      tabRef: ref,
      request: { op: "press_key", tabRef: ref, key: "Enter" },
      deadline: deadlineClock() + 60_000,
      now: deadlineClock,
      maxReplyBytes: 1_000_000,
    }),
    { kind: "unknown", reason: "lost_channel" },
  );

  // click(count:2): move (1) + click1 press/release (2,3) dispatched, click2 press (4) refused -> unknown
  assert.deepEqual(
    await serveExtendedTabOp({
      port: makeFakePort(4),
      op: "click",
      id: reqId(202),
      tabRef: ref,
      request: { op: "click", tabRef: ref, target: { kind: "point", point: { x: 20, y: 20 } }, count: 2 },
      deadline: deadlineClock() + 60_000,
      now: deadlineClock,
      maxReplyBytes: 1_000_000,
    }),
    { kind: "unknown", reason: "lost_channel" },
  );

  // drag: move (1) + press (2) dispatched, mid move (3) refused -> unknown
  assert.deepEqual(
    await serveExtendedTabOp({
      port: makeFakePort(3),
      op: "drag",
      id: reqId(203),
      tabRef: ref,
      request: { op: "drag", tabRef: ref, from: { kind: "point", point: { x: 10, y: 10 } }, to: { kind: "point", point: { x: 80, y: 80 } } },
      deadline: deadlineClock() + 60_000,
      now: deadlineClock,
      maxReplyBytes: 1_000_000,
    }),
    { kind: "unknown", reason: "lost_channel" },
  );

  // scrollIntoViewIfNeeded (1) dispatched, getContentQuads/getBoxModel (2,3) refused -> unknown
  assert.deepEqual(
    await serveExtendedTabOp({
      port: makeFakePort(3),
      op: "click",
      id: reqId(204),
      tabRef: ref,
      request: { op: "click", tabRef: ref, target: { kind: "ref", elementRef: { backendNodeId: 11 } } },
      deadline: deadlineClock() + 60_000,
      now: deadlineClock,
      maxReplyBytes: 1_000_000,
    }),
    { kind: "unknown", reason: "lost_channel" },
  );
});

test("P1-2 & P1-3: evaluate refreshes fresh secrets on never-observed tab, masks object keys, and returns unknown when oversized", async (t) => {
  const { serveExtendedTabOp } = await import("./ScreenTabOps.ts");
  const states = new Map<string, DesktopPreviewTabState>();
  const subs = new Set<(id: string, state: DesktopPreviewTabState) => void>();
  const emit = (id: string, state: DesktopPreviewTabState) => {
    states.set(id, state);
    for (const listener of subs) listener(id, state);
  };
  let nextId = 0;
  let evalPayload: unknown = JSON.parse(
    '{"cookie":"session=super-secret-cookie-value-999","password":"fresh-password-secret-888","super-secret-cookie-value-999":"key-carried-secret","__proto__":{"polluted":true}}',
  );
  const ports = createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => `sec-tab-${++nextId}`,
    renderer: {
      open: ({ threadKey, tabId, url }) => {
        const runtimeTabId = runtimeTabIdFor(threadKey, tabId)!;
        queueMicrotask(() => emit(runtimeTabId, makeFakeState(runtimeTabId, { navStatus: { kind: "Success", url, title: "Secret" } })));
      },
      close: () => undefined,
    },
    tabs: {
      state: (id) => states.get(id) ?? null,
      subscribe: (listener) => {
        subs.add(listener);
        return () => subs.delete(listener);
      },
      navigate: async () => undefined,
      goBack: async () => undefined,
      goForward: async () => undefined,
      observeSources: async () =>
        makeObserveSources({
          url: "https://example.test/",
          title: "Secret",
          text: "Body",
          secretValue: "fresh-password-secret-888",
        }),
      cdp: async () => readyCdpStub(),
      evaluateExpression: async () => ({ value: evalPayload }),
    },
  });
  t.after(() => ports.destroy());
  const port = ports.portFor(THREAD);
  const open = await serveRequest(port, reqId(300), { op: "open", url: "https://example.test/" }, deadlineClock() + 60_000, deadlineClock);
  assert.equal(open.kind, "ok");

  // Never called observe() on this tab: evaluate must still refresh cookies & live password values and mask keys + values.
  const evaluated = await serveRequest(
    port,
    reqId(301),
    { op: "evaluate", tabRef: open.tabRef!, expression: "readPageState()" },
    deadlineClock() + 60_000,
    deadlineClock,
  );
  assert.equal(evaluated.kind, "ok");
  const serialized = JSON.stringify(evaluated.value);
  assert.ok(!serialized.includes("super-secret-cookie-value-999"), `cookie leaked: ${serialized}`);
  assert.ok(!serialized.includes("fresh-password-secret-888"), `password leaked: ${serialized}`);
  const resultObj = (evaluated.value as { result: Record<string, unknown> }).result;
  assert.equal(Object.prototype.hasOwnProperty.call(resultObj, "__proto__"), true);
  assert.equal(({} as Record<string, unknown>)["polluted"], undefined);

  // Oversized result after execution must return unknown (never refused / nothingSent).
  evalPayload = { payload: "x".repeat(500) };
  const oversized = await serveExtendedTabOp({
    port,
    op: "evaluate",
    id: reqId(302),
    tabRef: open.tabRef!,
    request: { op: "evaluate", tabRef: open.tabRef!, expression: "'x'.repeat(500)" },
    deadline: deadlineClock() + 60_000,
    now: deadlineClock,
    maxReplyBytes: 64,
  });
  assert.deepEqual(oversized, { kind: "unknown", reason: "lost_channel" });
});

test("throw-after-dispatch maps effecting new ops to unknown/lost_channel and read new ops to refused/unavailable", async () => {
  const boom = async () => {
    throw new Error("boom");
  };
  const throwingPort = {
    version: 1,
    threadId: THREAD,
    epoch: EPOCH,
    cdp: boom,
    capturePng: boom,
    listTabs: boom,
    selectTab: boom,
    claimTab: boom,
    keepTab: boom,
    tabStatus: boom,
    observe: boom,
    querySelector: boom,
    selectOption: boom,
    selectText: boom,
    uploadFiles: boom,
    evaluate: boom,
    reload: boom,
  } as unknown as Parameters<typeof serveRequest>[0];
  const ref: AgentTabRef = { threadId: THREAD, tabId: "tab-1", generation: 1 };
  const now = () => 0;
  const deadline = 10_000;

  for (const op of [
    { op: "click", tabRef: ref, target: { kind: "point", point: { x: 1, y: 1 } } },
    { op: "hover", tabRef: ref, target: { kind: "point", point: { x: 1, y: 1 } } },
    { op: "type_text", tabRef: ref, text: "hi" },
    { op: "press_key", tabRef: ref, key: "Enter" },
    { op: "scroll", tabRef: ref, deltaY: 10 },
    { op: "set_value", tabRef: ref, target: { kind: "point", point: { x: 1, y: 1 } }, text: "a" },
    { op: "drag", tabRef: ref, from: { kind: "point", point: { x: 1, y: 1 } }, to: { kind: "point", point: { x: 2, y: 2 } } },
    { op: "select_text", tabRef: ref, target: { kind: "ref", elementRef: { backendNodeId: 1 } }, text: "a" },
    { op: "select", tabRef: ref, target: { kind: "ref", elementRef: { backendNodeId: 1 } }, value: "a" },
    { op: "upload", tabRef: ref, target: { kind: "ref", elementRef: { backendNodeId: 1 } }, files: ["/tmp/a"] },
    { op: "reload", tabRef: ref },
    { op: "dialog", tabRef: ref, accept: true },
    { op: "claim", tabRef: ref },
    { op: "keep", tabRef: ref },
    { op: "evaluate", tabRef: ref, expression: "1" },
  ]) {
    assert.deepEqual(await serveRequest(throwingPort, reqId(1), op, deadline, now), { kind: "unknown", reason: "lost_channel" }, op.op);
  }

  for (const op of [
    { op: "screenshot", tabRef: ref },
    { op: "list_tabs" },
    { op: "select_tab", tabId: "tab-1" },
    { op: "status", tabRef: ref },
    { op: "read_page", tabRef: ref },
    { op: "verify_state", tabRef: ref, condition: { loadState: "loaded" } },
    { op: "wait_for", tabRef: ref, condition: { loadState: "loaded" } },
  ]) {
    assert.deepEqual(await serveRequest(throwingPort, reqId(1), op, deadline, now), { kind: "refused", reason: "unavailable" }, op.op);
  }
});

test("Retina 2x and >1280px screenshot points scale accurately to CSS pixels for click, scroll, drag, and wait_for", async (t) => {
  const states = new Map<string, DesktopPreviewTabState>();
  const subs = new Set<(id: string, state: DesktopPreviewTabState) => void>();
  const mouseEvents: Array<Record<string, unknown>> = [];
  let captureAnswer:
    | { readonly png: Uint8Array; readonly width: number; readonly height: number; readonly cssWidth?: number; readonly cssHeight?: number }
    | "capture_timeout"
    | "capture_surface_unavailable" = { png: pngWithSize(800, 536), width: 800, height: 536, cssWidth: 400, cssHeight: 268 };
  const ports = createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => "retina-tab-1",
    renderer: {
      open: ({ threadKey, tabId, url }) => {
        const runtimeTabId = runtimeTabIdFor(threadKey, tabId)!;
        queueMicrotask(() => {
          const state: DesktopPreviewTabState = {
            tabId: runtimeTabId, webContentsId: 505, navStatus: { kind: "Success", url, title: "Retina" },
            canGoBack: false, canGoForward: false, zoomFactor: 1, pictureInPicture: false, colorScheme: "system",
            audioMuted: false, audible: false, controller: "agent", capturing: false, updatedAt: "2026-12-02T00:00:00.000Z",
          };
          states.set(runtimeTabId, state);
          for (const listener of subs) listener(runtimeTabId, state);
        });
      },
      close: () => undefined,
    },
    tabs: {
      state: (id) => states.get(id) ?? null,
      subscribe: (listener) => {
        subs.add(listener);
        return () => subs.delete(listener);
      },
      navigate: async () => undefined,
      goBack: async () => undefined,
      goForward: async () => undefined,
      captureRedactedPng: async () => captureAnswer,
      observeSources: async () => makeObserveSources({ url: "https://retina.test/", title: "Retina", text: "Hello" }),
      cdp: async () => ({
        devtoolsOpen: () => false,
        onEvent: () => () => undefined,
        onDetach: () => () => undefined,
        send: async (method, params) => {
          if (method === "DOM.getDocument") return { root: { nodeId: 1 } };
          if (method === "Input.dispatchMouseEvent") mouseEvents.push(params ?? {});
          return {};
        },
      }),
    },
  });
  t.after(() => ports.destroy());
  const port = ports.portFor(THREAD);
  const open = await serveRequest(port, reqId(400), { op: "open", url: "https://retina.test/" }, deadlineClock() + 60_000, deadlineClock);
  assert.equal(open.kind, "ok");
  const ref = open.tabRef!;

  // Case 1: unresized 2x Retina PNG (800x536 pixels for 400x268 CSS viewport) -> scale = 2.0 for screenshot-pixel points only
  const shot1 = await serveRequest(port, reqId(401), { op: "screenshot", tabRef: ref }, deadlineClock() + 60_000, deadlineClock);
  assert.equal(shot1.kind, "ok");
  const shotPt = (x: number, y: number) => ({ x, y, coordinateSpace: "screenshot" as const });
  assert.equal((await serveRequest(port, reqId(402), { op: "click", tabRef: ref, target: { kind: "point", point: shotPt(140, 100) } }, deadlineClock() + 60_000, deadlineClock)).kind, "ok");
  const clickPress = mouseEvents.find((ev) => ev["type"] === "mousePressed");
  assert.deepEqual([clickPress?.["x"], clickPress?.["y"]], [70, 50]);

  // Unmarked CSS point { x, y } after a screenshot MUST NOT be divided by screenshot DPR.
  mouseEvents.length = 0;
  assert.equal((await serveRequest(port, reqId(4021), { op: "click", tabRef: ref, target: { kind: "point", point: { x: 140, y: 100 } } }, deadlineClock() + 60_000, deadlineClock)).kind, "ok");
  const cssPress = mouseEvents.find((ev) => ev["type"] === "mousePressed");
  assert.deepEqual([cssPress?.["x"], cssPress?.["y"]], [140, 100]);

  mouseEvents.length = 0;
  assert.equal((await serveRequest(port, reqId(403), { op: "scroll", tabRef: ref, target: { kind: "point", point: shotPt(140, 100) }, deltaY: 120 }, deadlineClock() + 60_000, deadlineClock)).kind, "ok");
  assert.deepEqual([mouseEvents[0]?.["x"], mouseEvents[0]?.["y"]], [70, 50]);

  mouseEvents.length = 0;
  assert.equal((await serveRequest(port, reqId(404), { op: "drag", tabRef: ref, from: { kind: "point", point: shotPt(140, 100) }, to: { kind: "point", point: shotPt(280, 200) } }, deadlineClock() + 60_000, deadlineClock)).kind, "ok");
  const dragPress = mouseEvents.find((ev) => ev["type"] === "mousePressed");
  const dragRelease = mouseEvents.find((ev) => ev["type"] === "mouseReleased");
  assert.deepEqual([dragPress?.["x"], dragPress?.["y"], dragRelease?.["x"], dragRelease?.["y"]], [70, 50, 140, 100]);

  // Element backendNodeId 12 (Submit button) has CSS bounds (10, 10, 100, 30) -> screenshot point [100, 50] scales to CSS (50, 25).
  const hitWait = await serveRequest(
    port,
    reqId(405),
    { op: "wait_for", tabRef: ref, condition: { target: { kind: "point", point: shotPt(100, 50) }, state: "visible" }, timeoutMs: 0 },
    deadlineClock() + 60_000,
    deadlineClock,
  );
  assert.equal(hitWait.kind, "ok");
  assert.equal((hitWait.value as { met: boolean }).met, true);

  // Case 2: wide >1280px viewport capped at 1280x720 for 1920x1080 CSS -> scale = 1280/1920 = 2/3
  captureAnswer = { png: pngWithSize(1280, 720), width: 1280, height: 720, cssWidth: 1920, cssHeight: 1080 };
  assert.equal((await serveRequest(port, reqId(406), { op: "screenshot", tabRef: ref }, deadlineClock() + 60_000, deadlineClock)).kind, "ok");
  mouseEvents.length = 0;
  assert.equal((await serveRequest(port, reqId(407), { op: "click", tabRef: ref, target: { kind: "point", point: shotPt(640, 360) } }, deadlineClock() + 60_000, deadlineClock)).kind, "ok");
  const widePress = mouseEvents.find((ev) => ev["type"] === "mousePressed");
  assert.deepEqual([widePress?.["x"], widePress?.["y"]], [960, 540]);

  // Case 3: oversized screenshot exceeding maxReplyBytes refuses with "image_too_large" (not opaque "unavailable").
  const tooLarge = await serveExtendedTabOp({
    port,
    op: "screenshot",
    id: reqId(408),
    tabRef: ref,
    request: { op: "screenshot", tabRef: ref },
    deadline: deadlineClock() + 60_000,
    now: deadlineClock,
    maxReplyBytes: 64,
  });
  assert.deepEqual(tooLarge, { kind: "refused", reason: "image_too_large" });

  // Case 4: diagnostic capture failure reasons propagate instead of collapsing to "unavailable".
  captureAnswer = "capture_timeout";
  assert.deepEqual(await serveRequest(port, reqId(409), { op: "screenshot", tabRef: ref }, deadlineClock() + 60_000, deadlineClock), { kind: "refused", reason: "capture_timeout" });
  captureAnswer = "capture_surface_unavailable";
  assert.deepEqual(await serveRequest(port, reqId(410), { op: "screenshot", tabRef: ref }, deadlineClock() + 60_000, deadlineClock), { kind: "refused", reason: "capture_surface_unavailable" });
});
