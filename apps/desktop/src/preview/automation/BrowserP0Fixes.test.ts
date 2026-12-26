import assert from "node:assert/strict";
import { describe, it } from "node:test";
import type { DesktopPreviewTabState } from "../previewContracts.ts";
import { createTabLife, createTabStore } from "../TabLife.ts";
import { makeListenedWebContents, makeTestPort } from "../../test-fixtures/previewTestkit.ts";
import { createAutomationPorts, runtimeTabIdFor, type AutomationCdpSession, type AutomationTabSource } from "./AutomationPorts.ts";
import type { AutomationPort, CdpLease } from "./AutomationPort.ts";
import { decideFrame } from "../CaptureRedaction.ts";
import { decideLive } from "../RecordingRedaction.ts";
import { readObservationCookies } from "./ObservationMetadata.ts";
import { serveExtendedTabOp } from "../../screen/ScreenTabOps.ts";
import { buildObservationDraft, type DomSnapshot, type FrameTreeNode } from "./ObservationDraftBuilder.ts";
import { collectSafeInProcessFrameUrls, createOopifRouter, type FlattenedDebugger } from "./OopifRouting.ts";
import { isSensitiveField } from "@goat2/secret-redaction";

function makeTabState(tabId: string, url = "https://example.test/app", title = "Example App"): DesktopPreviewTabState {
  return {
    tabId,
    webContentsId: 11,
    navStatus: { kind: "Success", url, title },
    canGoBack: false,
    canGoForward: false,
    zoomFactor: 1,
    pictureInPicture: false,
    colorScheme: "system",
    audioMuted: false,
    audible: false,
    controller: "agent",
    capturing: false,
    unresponsive: false,
    downloading: false,
    slowLoading: false,
    updatedAt: "2026-12-07T00:00:00.000Z",
  };
}

function makeHarness(overrides?: Partial<AutomationTabSource>) {
  const states = new Map<string, DesktopPreviewTabState>();
  const listeners = new Set<(tabId: string, state: DesktopPreviewTabState) => void>();
  let cdpHandler: (method: string, params: Record<string, unknown>) => Promise<unknown> = async () => ({});

  const tabs: AutomationTabSource = {
    state: (tabId) => states.get(tabId) ?? null,
    subscribe: (listener) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    navigate: async () => undefined,
    goBack: async () => undefined,
    goForward: async () => undefined,
    observeSources: async () => {
      throw new Error("observeSources should not have been called");
    },
    querySelector: async () => {
      throw new Error("querySelector should not have been called");
    },
    cdp: async () => {
      const session: AutomationCdpSession = {
        send: async (method, params) => (method === "DOM.getDocument" ? { root: { nodeId: 1 } } : cdpHandler(method, params)),
        onEvent: () => () => undefined,
        onDetach: () => () => undefined,
        devtoolsOpen: () => false,
      };
      return session;
    },
    ...overrides,
  };

  const ports = createAutomationPorts({
    epoch: "0".repeat(32),
    newTabId: () => "tab-1",
    tabs,
    renderer: {
      open: ({ threadKey, tabId, url }) => {
        const runtimeTabId = runtimeTabIdFor(threadKey, tabId)!;
        const st = makeTabState(runtimeTabId, url, "Dialog Page");
        states.set(runtimeTabId, st);
        for (const fn of [...listeners]) fn(runtimeTabId, st);
        return true;
      },
      close: () => true,
    },
  });

  return {
    ports,
    setCdpHandler(fn: (method: string, params: Record<string, unknown>) => Promise<unknown>) {
      cdpHandler = fn;
    },
    setState(tabId: string, state: DesktopPreviewTabState) {
      states.set(tabId, state);
      for (const fn of [...listeners]) fn(tabId, state);
    },
  };
}

describe("B1a/B1b: AutomationPorts dialog handling & observe fast-path", () => {
  it("B1a: returns refusal('no_open_dialog') without latching unknown_effect when Page.handleJavaScriptDialog throws No dialog is showing", async () => {
    const harness = makeHarness({
      answerJavaScriptDialog: () => false,
    });
    harness.setCdpHandler(async (method) => {
      if (method === "Page.handleJavaScriptDialog") {
        throw new Error("No dialog is showing");
      }
      return {};
    });
    const port = harness.ports.portFor("env-1:thr-1");
    const EPOCH = "0".repeat(32);
    const opened = await port.openAgentTab({ requestId: `${EPOCH}.c:1`, url: "https://example.test/app" });
    assert.ok(!("kind" in opened), `expected AgentTabRef, got ${JSON.stringify(opened)}`);

    const lease = await port.cdp(opened);
    assert.ok(!("kind" in lease));

    const res = await lease.send("Page.handleJavaScriptDialog", { accept: true }, `${EPOCH}.c:2`);
    assert.equal("kind" in res && res.kind, "refused");
    if ("kind" in res) {
      assert.equal(res.reason, "no_open_dialog");
    }

    // Must NOT have latched unknown_effect: subsequent mutation must still be admitted and dispatched!
    const next = await lease.send(
      "Input.dispatchMouseEvent",
      { type: "mouseMoved", x: 10, y: 10 },
      `${EPOCH}.c:3`,
    );
    assert.ok(!("kind" in next));
    assert.equal(next.receipt?.kind, "dispatched");
    lease.end();
  });

  it("B1b: short-circuits observe() when hasOpenDialog is true without calling observeSources or querySelector and masks dialog secrets", async () => {
    let observeSourcesCalls = 0;
    let querySelectorCalls = 0;
    const harness = makeHarness({
      hasOpenDialog: () => true,
      observedDialog: () => ({
        type: "prompt",
        message: "Enter token Bearer sk-proj-1234567890abcdef1234567890abcdef",
      }),
      observeSources: async () => {
        observeSourcesCalls += 1;
        return null;
      },
      querySelector: async () => {
        querySelectorCalls += 1;
        return null;
      },
    });
    const port = harness.ports.portFor("env-1:thr-2");
    const opened = await port.openAgentTab({ requestId: `${"0".repeat(32)}.c:10`, url: "https://example.test/dialog?token=secret12345" });
    assert.ok(!("kind" in opened), `expected AgentTabRef, got ${JSON.stringify(opened)}`);

    const obs = await port.observe(opened, { scope: "#main" });
    assert.ok(!("kind" in obs), `expected observation, got ${JSON.stringify(obs)}`);
    assert.equal(observeSourcesCalls, 0);
    assert.equal(querySelectorCalls, 0);
    assert.deepEqual(obs.elements, []);
    assert.equal(obs.title, "Dialog Page");
    assert.equal(obs.dialog?.type, "prompt");
    assert.ok(!obs.dialog?.message.includes("sk-proj-1234567890abcdef1234567890abcdef"));
    assert.ok(obs.dialog?.message.includes("[REDACTED]"));
    assert.ok(!obs.url.includes("secret12345"));
  });

  it("B3: refuses document.cookie and cookieStore in evaluate() before calling evaluateExpression", async () => {
    let evalCalls = 0;
    const harness = makeHarness({
      evaluateExpression: async () => {
        evalCalls += 1;
        return { value: "leaked" };
      },
    });
    const port = harness.ports.portFor("env-1:thr-b3");
    const EPOCH = "0".repeat(32);
    const opened = await port.openAgentTab({ requestId: `${EPOCH}.c:1`, url: "https://example.test/app" });
    assert.ok(!("kind" in opened));

    for (const [idx, expr] of [
      [2, "document.cookie"],
      [3, "document['coo' + 'kie']"],
      [4, "cookieStore.getAll()"],
    ] as const) {
      const res = await port.evaluate(`${EPOCH}.c:${idx}`, opened, expr);
      assert.equal(res.receipt.kind, "refused", `expected refused for ${expr}`);
      if (res.receipt.kind === "refused") {
        assert.equal(res.receipt.reason, "redaction_refused");
        assert.equal(res.receipt.nothingSent, true);
      }
    }
    assert.equal(evalCalls, 0);
  });
});

describe("B2: TabLife target=_blank routing for agent vs person tabs", () => {
  it("adopts <a target=_blank> (foreground-tab) into ManagedPopupRegistry for agent-owned tabs while blocking IMDS egress and keeping person tabs on emitOpenLink", async () => {
    const kit = makeTestPort();
    const store = createTabStore(kit.port);
    const agentGuest = makeListenedWebContents(201);
    const personGuest = makeListenedWebContents(202);
    Object.assign(agentGuest.webContents, { getURL: () => "https://example.test/start" });
    Object.assign(personGuest.webContents, { getURL: () => "https://example.test/start" });

    let agentOpenHandler: ((details: Electron.HandlerDetails) => Electron.WindowOpenHandlerResponse) | undefined;
    let personOpenHandler: ((details: Electron.HandlerDetails) => Electron.WindowOpenHandlerResponse) | undefined;
    Object.assign(agentGuest.webContents, {
      setWindowOpenHandler: (fn: (details: Electron.HandlerDetails) => Electron.WindowOpenHandlerResponse) => {
        agentOpenHandler = fn;
      },
    });
    Object.assign(personGuest.webContents, {
      setWindowOpenHandler: (fn: (details: Electron.HandlerDetails) => Electron.WindowOpenHandlerResponse) => {
        personOpenHandler = fn;
      },
    });

    kit.setFromId((id) => (id === 201 ? agentGuest.webContents : id === 202 ? personGuest.webContents : null));
    const control = {
      attachGuestLifecycle: () => () => undefined,
      restoreControlSession: async () => undefined,
      detachControlSession: async () => undefined,
    };
    const openLinks: Array<{ tabId: string; url: string }> = [];
    const createdPopupHosts: Array<{ tabId: string; url: string }> = [];
    const life = createTabLife({
      port: kit.port,
      store,
      control: control as never,
      input: { attach: () => () => undefined } as never,
      screencast: { keepFrameCaptureWebContentsUnthrottled: async () => undefined } as never,
      mainWindow: () => undefined,
      isAgentTab: (tabId) => tabId === "agent-tab",
      createManagedPopupHost: (_opts, meta) => {
        createdPopupHosts.push({ tabId: meta.tabId, url: meta.url });
        const popupGuest = makeListenedWebContents(900 + createdPopupHosts.length);
        return {
          webContents: popupGuest.webContents as unknown as Electron.WebContents,
          destroy: () => undefined,
          isDestroyed: () => false,
        };
      },
    });
    life.subscribeOpenLinks((ev) => openLinks.push({ tabId: ev.tabId, url: ev.url }));

    await life.createTab("agent-tab");
    await life.registerWebview("agent-tab", 201);
    await life.createTab("person-tab");
    await life.registerWebview("person-tab", 202);
    assert.ok(agentOpenHandler && personOpenHandler);

    // 1. Agent tab <a target="_blank"> (foreground-tab) -> managed popup registered in listPopups()!
    const agentRes = agentOpenHandler({
      url: "https://example.test/new-tab",
      frameName: "_blank",
      features: "",
      disposition: "foreground-tab",
      referrer: { url: "https://example.test/start", policy: "default" },
    } as Electron.HandlerDetails);
    assert.equal(agentRes.action, "allow");
    assert.equal(openLinks.length, 0);
    if (agentRes.action === "allow" && agentRes.createWindow) {
      agentRes.createWindow({} as Electron.BrowserWindowConstructorOptions);
    }
    assert.equal(life.listPopups("agent-tab").length, 1);
    assert.equal(life.listPopups("agent-tab")[0]?.tabId, "agent-tab:popup:1");

    // 2. Agent tab IMDS blocked URL is STILL denied.
    const imdsRes = agentOpenHandler({
      url: "http://169.254.169.254/latest/meta-data/",
      frameName: "_blank",
      features: "",
      disposition: "foreground-tab",
      referrer: { url: "https://example.test/start", policy: "default" },
    } as Electron.HandlerDetails);
    assert.equal(imdsRes.action, "deny");

    // 3. Person tab <a target="_blank"> STILL routes through emitOpenLink and returns deny.
    const personRes = personOpenHandler({
      url: "https://example.test/person-link",
      frameName: "_blank",
      features: "",
      disposition: "foreground-tab",
      referrer: { url: "https://example.test/start", policy: "default" },
    } as Electron.HandlerDetails);
    assert.equal(personRes.action, "deny");
    assert.deepEqual(openLinks, [{ tabId: "person-tab", url: "https://example.test/person-link" }]);

    await life.closeTab("agent-tab");
    await life.closeTab("person-tab");
  });
});

describe("B4: <input type=file> ObservationDraftBuilder naming without leaking selected filename", () => {
  it("emits 'Choose File' fallback for unnamed file input and never leaks Chromium axName when filled", () => {
    const strings = [
      "",
      "https://example.test/upload",
      "main",
      "HTML",
      "BODY",
      "INPUT",
      "type",
      "file",
      "placeholder",
      "Drop PDF here",
      "C:\\fakepath\\secret-tax-return.pdf",
      "visible",
      "none",
      "read-only",
    ];
    const s = (v: string) => strings.indexOf(v);
    const snapshot: DomSnapshot = {
      strings,
      documents: [
        {
          documentURL: s("https://example.test/upload"),
          frameId: s("main"),
          nodes: {
            parentIndex: [-1, 0, 1, 1],
            nodeType: [1, 1, 1, 1],
            nodeName: [s("HTML"), s("BODY"), s("INPUT"), s("INPUT")],
            backendNodeId: [1, 2, 3, 4],
            attributes: [
              [],
              [],
              [s("type"), s("file")],
              [s("type"), s("file"), s("placeholder"), s("Drop PDF here")],
            ],
            inputValue: {
              index: [2],
              value: [s("C:\\fakepath\\secret-tax-return.pdf")],
            },
          },
          layout: {
            nodeIndex: [2, 3],
            styles: [
              [s("visible"), s("none"), s("read-only")],
              [s("visible"), s("none"), s("read-only")],
            ],
            bounds: [
              [0, 0, 120, 30],
              [0, 40, 120, 30],
            ],
            text: [-1, -1],
          },
        },
      ],
    };
    const frameTree: FrameTreeNode = {
      frame: { id: "main", url: "https://example.test/upload" },
    };
    const { draft } = buildObservationDraft({
      ref: { threadId: "thr-b4", tabId: "tab-b4", generation: 1 },
      surfaceGeneration: 1,
      title: "Upload",
      snapshot,
      ax: [
        { frameId: "main", backendDOMNodeId: 3, role: { value: "button" }, name: { value: "Choose File: secret-tax-return.pdf" } },
        { frameId: "main", backendDOMNodeId: 4, role: { value: "button" }, name: { value: "" } },
      ],
      frameTree,
      isSensitiveField,
    });
    const el3 = draft.elements.find((e) => e.backendNodeId === 3);
    const el4 = draft.elements.find((e) => e.backendNodeId === 4);
    assert.ok(el3 && el4);
    assert.equal(el3.field?.kind, "file");
    assert.equal(el3.field?.filled, true);
    assert.equal(el3.name, "Choose File");
    assert.ok(!el3.name?.includes("secret-tax-return.pdf"));
    assert.equal(el4.field?.kind, "file");
    assert.equal(el4.field?.filled, false);
    assert.equal(el4.name, "Drop PDF here");
  });
});

describe("P0 #1 (BD-216 / BD-201): Cookie httpOnly preservation & cross-origin frame cookies", () => {
  it("preserves boolean httpOnly on readObservationCookies and supports multiple frame URLs", async () => {
    const sentUrls: unknown[] = [];
    const res = await readObservationCookies(
      async (method, params) => {
        assert.equal(method, "Network.getCookies");
        sentUrls.push(params["urls"]);
        return {
          cookies: [
            { name: "sid", value: "AbCdEf1234567890", httpOnly: true },
            { name: "theme", value: "dark-mode-pref", httpOnly: false },
            { name: "legacy", value: "xyz1234567890" },
          ],
        };
      },
      ["https://top.example/app", "https://widget.example/embed"] as unknown as string,
    );
    assert.equal(res.cookiesComplete, true);
    assert.deepEqual(sentUrls[0], ["https://top.example/app", "https://widget.example/embed"]);
    assert.deepEqual(res.cookies, [
      { name: "sid", value: "AbCdEf1234567890", httpOnly: true },
      { name: "theme", value: "dark-mode-pref", httpOnly: false },
      { name: "legacy", value: "xyz1234567890" },
    ]);
  });

  it("collects cookies from stitched non-sensitive OOPIF sessions and safe in-process child frame URLs", async () => {
    const strings = ["", "https://top.example/", "main", "https://widget.example/frame", "child-inproc", "https://accounts.google.com/auth", "child-sens"];
    const s = (v: string) => strings.indexOf(v);
    const snap: DomSnapshot = {
      strings,
      documents: [
        { documentURL: s("https://top.example/"), frameId: s("main"), nodes: {}, layout: { nodeIndex: [], styles: [], bounds: [], text: [] } },
        { documentURL: s("https://widget.example/frame"), frameId: s("child-inproc"), nodes: {}, layout: { nodeIndex: [], styles: [], bounds: [], text: [] } },
        { documentURL: s("https://accounts.google.com/auth"), frameId: s("child-sens"), nodes: {}, layout: { nodeIndex: [], styles: [], bounds: [], text: [] } },
      ],
    };
    const tree: FrameTreeNode = {
      frame: { id: "main", url: "https://top.example/" },
      childFrames: [
        { frame: { id: "child-inproc", parentId: "main", url: "https://widget.example/frame" } },
        { frame: { id: "child-sens", parentId: "main", url: "https://accounts.google.com/auth" } },
      ],
    };
    const safeUrls = collectSafeInProcessFrameUrls(snap, tree);
    assert.ok(safeUrls.includes("https://widget.example/frame"));
    assert.ok(!safeUrls.includes("https://accounts.google.com/auth"));

    // OOPIF stitcher collects Network.getCookies (preserving httpOnly) for non-sensitive OOPIF sessions.
    const router = createOopifRouter();
    let msgListener: ((event: unknown, method: string, params: unknown, sessionId?: string) => void) | undefined;
    const dbg: FlattenedDebugger = {
      on(_ev, listener) {
        msgListener = listener;
      },
      off() {
        msgListener = undefined;
      },
      async sendCommand(method, params, sessionId) {
        if (method === "Target.setAutoAttach" && params?.["autoAttach"] === true) {
          msgListener?.({}, "Target.attachedToTarget", {
            sessionId: "oopif-sess-1",
            targetInfo: {
              targetId: "oopif-frame-1",
              type: "iframe",
              url: "https://embed.example/panel",
              parentFrameId: "main",
            },
          });
          return {};
        }
        if (method === "DOM.getFrameOwner") return { backendNodeId: 10 };
        if (method === "DOM.describeNode") return { node: { attributes: ["id", "embed"] } };
        if (method === "DOM.getBoxModel") return { model: { content: [0, 0, 200, 0, 200, 100, 0, 100] } };
        if (sessionId === "oopif-sess-1" && method === "DOMSnapshot.captureSnapshot") {
          return {
            strings: ["", "https://embed.example/panel", "oopif-frame-1"],
            documents: [{ documentURL: 1, frameId: 2, nodes: {}, layout: { nodeIndex: [], styles: [], bounds: [], text: [] } }],
          };
        }
        if (sessionId === "oopif-sess-1" && method === "Accessibility.getFullAXTree") return { nodes: [] };
        if (sessionId === "oopif-sess-1" && method === "Page.getFrameTree") {
          return { frameTree: { frame: { id: "oopif-frame-1", parentId: "main", url: "https://embed.example/panel" } } };
        }
        if (method === "Network.getCookies") {
          return {
            cookies: [{ name: "embed_sid", value: "OopifSecretCookie98765", httpOnly: true }],
          };
        }
        return {};
      },
    };
    const oopifTree: FrameTreeNode = {
      frame: { id: "main", url: "https://top.example/" },
      childFrames: [{ frame: { id: "oopif-frame-1", parentId: "main", url: "https://embed.example/panel" } }],
    };
    const stitcher = router.createOopifStitcher("tab-oopif", dbg, oopifTree);
    const stitched = await stitcher({
      ref: { threadId: "thr-oopif", tabId: "tab-oopif", generation: 1 },
      surfaceGeneration: 1,
      url: "https://top.example/",
      title: "Top",
      frames: [
        { frameId: "main", parentFrameId: null, url: "https://top.example/" },
        { frameId: "oopif-frame-1", parentFrameId: "main", omitted: "cross_origin" },
      ],
      elements: [],
    });
    assert.deepEqual(stitched.cookies, [{ name: "embed_sid", value: "OopifSecretCookie98765", httpOnly: true }]);
  });
});

describe("P0 #2 (BD-203): Korean sensitive field masking on desktop primary paths", () => {
  it("marks Korean placeholder/aria-label/AX-named text fields sensitive in ObservationDraftBuilder, CaptureRedaction, and RecordingRedaction while excluding checkboxes", () => {
    const strings = [
      "",
      "https://bank.example.kr/login",
      "main",
      "HTML",
      "BODY",
      "INPUT",
      "type",
      "text",
      "checkbox",
      "placeholder",
      "비밀번호 입력",
      "aria-label",
      "비밀번호 표시",
      "id",
      "otp-korean",
      "korSecretPass99",
      "918273",
      "visible",
      "none",
      "read-only",
    ];
    const s = (v: string) => strings.indexOf(v);
    const snapshot: DomSnapshot = {
      strings,
      documents: [
        {
          documentURL: s("https://bank.example.kr/login"),
          frameId: s("main"),
          nodes: {
            parentIndex: [-1, 0, 1, 1, 1],
            nodeType: [1, 1, 1, 1, 1],
            nodeName: [s("HTML"), s("BODY"), s("INPUT"), s("INPUT"), s("INPUT")],
            backendNodeId: [1, 2, 3, 4, 5],
            attributes: [
              [],
              [],
              [s("type"), s("text"), s("placeholder"), s("비밀번호 입력")],
              [s("type"), s("text"), s("id"), s("otp-korean")],
              [s("type"), s("checkbox"), s("aria-label"), s("비밀번호 표시")],
            ],
            inputValue: {
              index: [2, 3],
              value: [s("korSecretPass99"), s("918273")],
            },
          },
          layout: {
            nodeIndex: [2, 3, 4],
            styles: [
              [s("visible"), s("none"), s("read-only")],
              [s("visible"), s("none"), s("read-only")],
              [s("visible"), s("none"), s("read-only")],
            ],
            bounds: [
              [0, 0, 200, 32],
              [0, 40, 200, 32],
              [0, 80, 20, 20],
            ],
            text: [-1, -1, -1],
          },
        },
      ],
    };
    const { draft, sensitiveValues } = buildObservationDraft({
      ref: { threadId: "thr-kor", tabId: "tab-kor", generation: 1 },
      surfaceGeneration: 1,
      title: "로그인",
      snapshot,
      ax: [
        { frameId: "main", backendDOMNodeId: 3, role: { value: "textbox" }, name: { value: "" } },
        { frameId: "main", backendDOMNodeId: 4, role: { value: "textbox" }, name: { value: "인증번호" } },
        { frameId: "main", backendDOMNodeId: 5, role: { value: "checkbox" }, name: { value: "비밀번호 표시" } },
      ],
      frameTree: { frame: { id: "main", url: "https://bank.example.kr/login" } },
      isSensitiveField,
    });
    assert.equal(draft.elements.find((e) => e.backendNodeId === 3)?.sensitive, true);
    assert.equal(draft.elements.find((e) => e.backendNodeId === 4)?.sensitive, true);
    assert.equal(draft.elements.find((e) => e.backendNodeId === 5)?.sensitive, undefined);
    assert.ok(sensitiveValues.includes("korSecretPass99"));
    assert.ok(sensitiveValues.includes("918273"));

    // CaptureRedaction.decideFrame masks Korean-labeled fields, allows checkbox & ordinary fields.
    const capDecision = decideFrame({
      fields: [
        { index: 0, type: "text", autocomplete: null, name: null, id: null, placeholder: "카드번호 입력", value: "plain-text" },
        { index: 1, type: "text", autocomplete: null, name: null, id: null, ariaLabel: "주민등록번호", value: "plain-text" },
        { index: 2, type: "text", autocomplete: null, name: null, id: null, label: "계좌번호", value: "plain-text" },
        { index: 3, type: "checkbox", autocomplete: null, name: null, id: null, ariaLabel: "비밀번호 저장", value: "on" },
        { index: 4, type: "text", autocomplete: null, name: null, id: null, placeholder: "검색어", value: "날씨" },
      ],
      texts: [],
      used: 0,
      overflow: false,
    });
    assert.deepEqual(capDecision.show, [3, 4]);

    // RecordingRedaction.decideLive masks Korean-labeled fields too.
    const liveDecision = decideLive({
      fields: [
        { index: 0, type: "text", autocomplete: null, name: null, id: null, title: "보안카드", value: "1234" },
        { index: 1, type: "text", autocomplete: null, name: null, id: null, placeholder: "이름", value: "홍길동" },
      ],
      texts: [],
    });
    assert.deepEqual(liveDecision.show, [1]);
  });
});

describe("P0 #3 (BD-209-R1): Managed popup JS dialogs & type_text/set_value/drag dialog guard", () => {
  it("installs jsDialogs on managed popup WebContents and resolves popup tabId in hasOpenDialog/observedDialog/answerJavaScriptDialog", async () => {
    const kit = makeTestPort();
    const store = createTabStore(kit.port);
    const openerGuest = makeListenedWebContents(301);
    Object.assign(openerGuest.webContents, { getURL: () => "https://example.test/start" });
    let openHandler: ((details: Electron.HandlerDetails) => Electron.WindowOpenHandlerResponse) | undefined;
    Object.assign(openerGuest.webContents, {
      setWindowOpenHandler: (fn: (details: Electron.HandlerDetails) => Electron.WindowOpenHandlerResponse) => {
        openHandler = fn;
      },
    });
    kit.setFromId((id) => (id === 301 ? openerGuest.webContents : null));

    const popupListeners = new Map<string, (...args: unknown[]) => void>();
    const popupGuest = makeListenedWebContents(399);
    const origOn = popupGuest.webContents.on;
    Object.assign(popupGuest.webContents, {
      getURL: () => "https://example.test/popup",
      removeAllListeners: () => undefined,
      on: (event: string, fn: (...args: unknown[]) => void) => {
        popupListeners.set(event, fn);
        return origOn.call(popupGuest.webContents, event, fn);
      },
    });

    const life = createTabLife({
      port: kit.port,
      store,
      control: {
        attachGuestLifecycle: () => () => undefined,
        restoreControlSession: async () => undefined,
        detachControlSession: async () => undefined,
      } as never,
      input: { attach: () => () => undefined } as never,
      screencast: { keepFrameCaptureWebContentsUnthrottled: async () => undefined } as never,
      mainWindow: () => undefined,
      isAgentTab: () => true,
      createManagedPopupHost: () => ({
        webContents: popupGuest.webContents as unknown as Electron.WebContents,
        destroy: () => undefined,
        isDestroyed: () => false,
      }),
    });
    await life.createTab("opener-tab");
    await life.registerWebview("opener-tab", 301);
    assert.ok(openHandler);

    const res = openHandler({
      url: "https://example.test/popup",
      frameName: "auth",
      features: "width=400,height=500",
      disposition: "new-window",
      referrer: { url: "https://example.test/start", policy: "default" },
    } as Electron.HandlerDetails);
    assert.equal(res.action, "allow");
    if (res.action === "allow" && res.createWindow) {
      res.createWindow({} as Electron.BrowserWindowConstructorOptions);
    }
    const popupTabId = "opener-tab:popup:1";
    const runDialog = popupListeners.get("-run-dialog");
    assert.ok(runDialog, "jsDialogs must be installed on managed popup WebContents");

    const waitHandle = life.waitForDialogOpen(popupTabId);
    let settledAnswer: [boolean, string] | null = null;
    runDialog(
      { dialogType: "confirm", messageText: "Proceed in popup?", defaultPromptText: "" },
      (ok: boolean, text: string) => {
        settledAnswer = [ok, text];
      },
    );
    const waited = await waitHandle.promise;
    assert.equal(waited.message, "Proceed in popup?");
    assert.equal(life.hasOpenDialog(popupTabId), true);
    // seq numbers each dialog from 1 in this controller (B7 dialog sequencing); this popup's confirm is the first.
    assert.deepEqual(life.observedDialog(popupTabId), { seq: 1, type: "confirm", message: "Proceed in popup?", origin: "https://example.test", url: "https://example.test/popup" });
    assert.equal(life.answerJavaScriptDialog(popupTabId, { accept: true }), true);
    assert.deepEqual(settledAnswer, [true, ""]);
    assert.equal(life.hasOpenDialog(popupTabId), false);
    await life.closeTab("opener-tab");
  });

  it("attaches pendingDialog and dialog_opened verification in ScreenTabOps for type_text, set_value, and drag", async () => {
    const tabRef = { threadId: "env-1:thr-dlg", tabId: "tab-dlg", generation: 1 };
    const EPOCH = "0".repeat(32);

    for (const [op, request, seq] of [
      ["type_text", { text: "hello" }, 1],
      ["set_value", { target: { kind: "point", point: { x: 50, y: 50 } }, text: "world" }, 2],
      ["drag", { path: [{ x: 10, y: 10 }, { x: 80, y: 80 }], html5: false }, 3],
    ] as const) {
      let dialogOpened = false;
      const lease: CdpLease = {
        leaseId: `lease-${seq}`,
        ref: tabRef,
        send: async (method, _params, requestId) => {
          if (
            method === "Input.insertText" ||
            method === "Input.dispatchMouseEvent"
          ) {
            dialogOpened = true;
          }
          return {
            result: {},
            ...(requestId ? { receipt: { kind: "dispatched" as const, requestId, ref: tabRef, at: 1 } } : {}),
          };
        },
        end: () => undefined,
      };
      const fakePort = {
        cdp: async () => lease,
        observe: async () => ({
          version: 1,
          ref: tabRef,
          surfaceGeneration: 1,
          url: "https://example.test/form",
          title: "Form",
          frames: [{ frameId: "main", parentFrameId: null, url: "https://example.test/form" }],
          elements: [],
          truncated: false,
          omitted: { total: 0, byReason: {} },
          limits: { maxElements: 100, maxFrames: 10, maxSelected: 10, maxTextChars: 1000, maxNameChars: 100, maxRunChars: 100, maxUrlChars: 100 },
          delivery: { recipient: tabRef.threadId, seq: 1, historyReset: false },
        }),
        pendingDialog: async () => (dialogOpened ? { type: "confirm" as const, message: `Opened by ${op}` } : null),
      } as unknown as AutomationPort;

      const out = await serveExtendedTabOp({
        port: fakePort,
        op,
        id: `${EPOCH}.c:${seq}`,
        tabRef,
        request: request as Record<string, unknown>,
        deadline: 10_000,
        now: () => 0,
        maxReplyBytes: 1_000_000,
      });
      assert.equal(out.kind, "ok", `${op} should succeed`);
      if (out.kind === "ok") {
        const val = out.value as {
          pendingDialog?: { type: string; message: string };
          _verification?: { verdict: string; evidence: string[] };
        };
        assert.deepEqual(val.pendingDialog, { type: "confirm", message: `Opened by ${op}` }, `${op} must return pendingDialog`);
        assert.equal(val._verification?.verdict, "confirmed", `${op} must confirm dialog_opened`);
        assert.ok(val._verification?.evidence.includes("observed:dialog_opened"), `${op} evidence must include dialog_opened`);
      }
    }
  });
});
