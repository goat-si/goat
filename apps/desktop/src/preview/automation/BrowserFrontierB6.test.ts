import assert from "node:assert/strict";
import test from "node:test";
import { admitLeaseCall, checkCdpParams, createReceiptLedger, newAutomationEpoch, type AgentTabRef, type AutomationPort } from "./AutomationPort.ts";
import { createAutomationDomHelpers, type LiveSession } from "./AutomationDomHelpers.ts";
import { createAutomationActions } from "./AutomationActions.ts";
import { agentInputOptionsForCdp } from "../Input.ts";
import {
  classifyEditableInputViaCdp,
  setSpecializedInputViaCdp,
  uploadViaFileChooserIntercept,
  type FileChooserSession,
} from "./FileChooserAndInputs.ts";
import { buildObservationDraft } from "./ObservationDraftBuilder.ts";
import {
  dispatchRichTextSteps,
  normalizeInputText,
  splitRichTextRuns,
} from "../../screen/ScreenTabRichInput.ts";
import { recordScreenshotScale, toCssPoint, toLayoutCssPoint } from "../../screen/ScreenTabVerify.ts";
import { serveReadPageOp } from "../../screen/ScreenTabExtras.ts";

test("B6 rich input: NFC normalizes Korean NFD/combining accents and splits newline/tab only when enabled", () => {
  const nfdKorean = "한글 입력".normalize("NFD");
  assert.notEqual(nfdKorean, "한글 입력");
  assert.equal(normalizeInputText(nfdKorean), "한글 입력");
  assert.equal(normalizeInputText("cafe\u0301"), "café");

  // Rich editor: translates both Enter and Tab.
  const richSteps = splitRichTextRuns(`line1\r\n\t${nfdKorean}\rline3`, { translateEnter: true, translateTab: true });
  assert.deepEqual(richSteps, [
    { kind: "text", text: "line1" },
    { kind: "key", key: "Enter" },
    { kind: "key", key: "Tab" },
    { kind: "text", text: "한글 입력" },
    { kind: "key", key: "Enter" },
    { kind: "text", text: "line3" },
  ]);

  // Native <textarea>: translates Enter only; keeps literal \t inside Input.insertText so focus never jumps.
  const textareaSteps = splitRichTextRuns("a\n\tb", { translateEnter: true, translateTab: false });
  assert.deepEqual(textareaSteps, [
    { kind: "text", text: "a" },
    { kind: "key", key: "Enter" },
    { kind: "text", text: "\tb" },
  ]);

  // Native <input>: pure NFC Input.insertText (no Enter form submit, no Tab focus jump).
  const inputSteps = splitRichTextRuns(`a\t${nfdKorean}`, { translateEnter: false, translateTab: false });
  assert.deepEqual(inputSteps, [{ kind: "text", text: "a\t한글 입력" }]);
});

test("B6 rich input: dispatchRichTextSteps emits Input.insertText and real Enter/Tab key events", async () => {
  const sent: Array<{ method: string; params: Record<string, unknown>; requestId: string }> = [];
  const tabRef: AgentTabRef = { threadId: "t1", tabId: "tab-1", generation: 1 };

  const outcome = await dispatchRichTextSteps({
    text: "first\n\t한글".normalize("NFD"),
    primaryId: "req-rich",
    stepId: (suffix) => `req-rich:${suffix}`,
    translateEnter: true,
    translateTab: true,
    sendStep: async (method, params, requestId) => {
      sent.push({ method, params, requestId });
      return { receipt: { kind: "dispatched" as const, requestId, ref: tabRef, at: 1 } };
    },
    receiptToOutcome: (receipt) => ({ kind: "ok" as const, receipt }),
  });

  assert.equal(outcome.kind, "ok");
  assert.deepEqual(
    sent.map((s) => [s.method, s.params["text"] ?? s.params["key"] ?? s.params["type"]]),
    [
      ["Input.insertText", "first"],
      ["Input.dispatchKeyEvent", "\r"],
      ["Input.dispatchKeyEvent", "Enter"],
      ["Input.dispatchKeyEvent", "Tab"],
      ["Input.dispatchKeyEvent", "Tab"],
      ["Input.insertText", "한글"],
    ],
  );
  assert.equal(sent[1]?.params["windowsVirtualKeyCode"], 13);
  assert.equal(sent[3]?.params["windowsVirtualKeyCode"], 9);
  // The full CDP key events and their request ids: Enter is a keyDown carrying "\r", Tab a rawKeyDown.
  assert.deepEqual(
    sent.slice(1, 5).map((s) => [s.params, s.requestId]),
    [
      [{ type: "keyDown", key: "Enter", code: "Enter", windowsVirtualKeyCode: 13, nativeVirtualKeyCode: 13, text: "\r", unmodifiedText: "\r" }, "req-rich:t1"],
      [{ type: "keyUp", key: "Enter", code: "Enter", windowsVirtualKeyCode: 13, nativeVirtualKeyCode: 13 }, "req-rich:t1u"],
      [{ type: "rawKeyDown", key: "Tab", code: "Tab", windowsVirtualKeyCode: 9, nativeVirtualKeyCode: 9 }, "req-rich:t2"],
      [{ type: "keyUp", key: "Tab", code: "Tab", windowsVirtualKeyCode: 9, nativeVirtualKeyCode: 9 }, "req-rich:t2u"],
    ],
  );
  // P2 #9: Input.imeSetComposition is suppressed as agent input.
  assert.deepEqual(agentInputOptionsForCdp("Input.imeSetComposition", { text: "한" }), { kind: "key" });
});

test("B6 AutomationPort: Input.imeSetComposition is admitted with closed param schema", () => {
  const ok = checkCdpParams("Input.imeSetComposition", {
    text: "한",
    selectionStart: 1,
    selectionEnd: 1,
  });
  assert.equal("params" in ok, true);
  if ("params" in ok) {
    assert.deepEqual(ok.params, { text: "한", selectionStart: 1, selectionEnd: 1 });
  }

  const badExtra = checkCdpParams("Input.imeSetComposition", {
    text: "한",
    selectionStart: 1,
    selectionEnd: 1,
    rogue: true,
  });
  assert.equal("kind" in badExtra && badExtra.kind, "refused");
  if ("kind" in badExtra) {
    assert.equal(badExtra.reason, "params_not_allowed");
  }
});

test("B6 Page.fileChooserOpened: top-level arm/click, frame confinement, OOPIF delivery, post-click unknown_after_effect, and disarm", async () => {
  type MsgListener = (event: unknown, method: string, params: unknown, sessionId?: string) => void;
  const listeners = new Set<MsgListener>();
  const mainCalls: Array<{ method: string; params?: Record<string, unknown> | undefined }> = [];
  const frameCalls: Array<{ method: string; params?: Record<string, unknown> | undefined }> = [];
  let agentInputWrapped = 0;
  let chooserMode: "selectSingle" | "selectMultiple" = "selectSingle";
  let chooserFrameId = "main-frame-1";
  let chooserSessionId: string | undefined;
  let fireChooser = true;

  const session: FileChooserSession = {
    isDestroyed: () => false,
    isDevToolsOpened: () => false,
    onMessage: (l) => listeners.add(l),
    offMessage: (l) => listeners.delete(l),
    runAsAgentInput: async (_opts, fn) => {
      agentInputWrapped += 1;
      return await fn();
    },
    sendMain: async (method, params) => {
      mainCalls.push({ method, params });
      if (method === "Page.getFrameTree") return { frameTree: { frame: { id: "main-frame-1" } } };
      if (method === "Input.dispatchMouseEvent" && params?.["type"] === "mouseReleased" && fireChooser) {
        queueMicrotask(() => {
          for (const l of listeners) {
            l({}, "Page.fileChooserOpened", {
              frameId: chooserFrameId,
              backendNodeId: 777,
              mode: chooserMode,
            }, chooserSessionId);
          }
        });
      }
      return {};
    },
    send: async (method, params) => {
      frameCalls.push({ method, params });
      if (method === "DOM.getContentQuads") {
        return { quads: [[10, 20, 110, 20, 110, 60, 10, 60]] };
      }
      return {};
    },
  };

  // 1. Main-frame single file delivery works WITHOUT prior observe() (delivers via sendMain) and wraps click in runAsAgentInput.
  const single = await uploadViaFileChooserIntercept(session, 42, ["/tmp/staged/a.txt"], { tabId: "t-fc" });
  assert.equal(single, "ok");
  assert.equal(agentInputWrapped, 1);
  assert.equal(listeners.size, 0);
  assert.deepEqual(
    mainCalls.filter((c) => c.method === "Page.setInterceptFileChooserDialog").map((c) => c.params?.["enabled"]),
    [true, false],
  );
  const deliveredMain = mainCalls.find((c) => c.method === "DOM.setFileInputFiles");
  assert.deepEqual(deliveredMain?.params, { backendNodeId: 777, files: ["/tmp/staged/a.txt"] });

  // 2. Post-click selectSingle mismatch reports unknown_after_effect (never claims nothingSent) and disarms.
  mainCalls.length = 0;
  frameCalls.length = 0;
  const multiRefused = await uploadViaFileChooserIntercept(session, 42, ["/tmp/a.txt", "/tmp/b.txt"], { tabId: "t-fc" });
  assert.equal(multiRefused, "unknown_after_effect");
  assert.equal(mainCalls.some((c) => c.method === "DOM.setFileInputFiles"), false);
  assert.deepEqual(
    mainCalls.filter((c) => c.method === "Page.setInterceptFileChooserDialog").map((c) => c.params?.["enabled"]),
    [true, false],
  );

  // 3. Cross-frame chooser event (frameId mismatch) is rejected (ignored -> timeout -> unknown_after_effect).
  mainCalls.length = 0;
  chooserFrameId = "rogue-subframe";
  const crossFrame = await uploadViaFileChooserIntercept(session, 42, ["/tmp/a.txt"], {
    tabId: "t-fc",
    deadlineAt: performance.now() + 25,
  });
  assert.equal(crossFrame, "unknown_after_effect");
  assert.equal(mainCalls.some((c) => c.method === "DOM.setFileInputFiles"), false);

  // 4. OOPIF trigger arms & clicks on sendMain (top-level viewport coords) and delivers DOM.setFileInputFiles on frame session.send.
  mainCalls.length = 0;
  frameCalls.length = 0;
  chooserMode = "selectMultiple";
  chooserFrameId = "subframe-9";
  chooserSessionId = "child-sess-9";
  const multiOk = await uploadViaFileChooserIntercept(session, 42, ["/tmp/a.txt", "/tmp/b.txt"], {
    tabId: "t-fc",
    triggerFrameId: "subframe-9",
  });
  assert.equal(multiOk, "ok");
  assert.equal(mainCalls.some((c) => c.method === "Page.setInterceptFileChooserDialog" && c.params?.["enabled"] === true), true);
  assert.equal(mainCalls.some((c) => c.method === "Input.dispatchMouseEvent" && c.params?.["type"] === "mousePressed"), true);
  const subDelivered = frameCalls.find((c) => c.method === "DOM.setFileInputFiles");
  assert.deepEqual(subDelivered?.params, { backendNodeId: 777, files: ["/tmp/a.txt", "/tmp/b.txt"] });

  // 5. Non-opening button returns unknown_after_effect after click and disarms cleanly.
  mainCalls.length = 0;
  fireChooser = false;
  const timedOut = await uploadViaFileChooserIntercept(session, 42, ["/tmp/a.txt"], {
    tabId: "t-fc",
    deadlineAt: performance.now() + 25,
  });
  assert.equal(timedOut, "unknown_after_effect");
  assert.equal(listeners.size, 0);
  assert.deepEqual(
    mainCalls.filter((c) => c.method === "Page.setInterceptFileChooserDialog").map((c) => c.params?.["enabled"]),
    [true, false],
  );
});

test("B6 AutomationActions ledger: setSpecializedInputValue reserves/replays ledger and leaves non-specialized id free", async () => {
  const epoch = newAutomationEpoch();
  const ledger = createReceiptLedger(epoch, 64).forThread("env:t1");
  const tabRef: AgentTabRef = { threadId: "env:t1", tabId: "tab-1", generation: 1 };
  let writeCount = 0;
  let latched = 0;
  let probeKind: "specialized" | "rich_editor" = "rich_editor";
  const actions = createAutomationActions({
    threadKey: "env:t1",
    now: () => 1000,
    live: () => ({ state: { url: "https://app.example/", title: "App" }, tab: { tabId: "tab-1", threadId: "env:t1", generation: 1, url: "https://app.example/", destroyed: false } }) as never,
    ledger: () => ledger,
    fence: {} as never,
    collabGuards: {
      checkMutationAllowed: () => null,
      latchUnknownEffect: () => { latched += 1; },
    } as never,
    tabs: {
      classifyEditableInput: async () => probeKind,
      setSpecializedInputValue: async () => {
        writeCount += 1;
        return "ok";
      },
    } as never,
  } as unknown as Parameters<typeof createAutomationActions>[0]);

  const setSpec = actions.setSpecializedInputValue;
  assert.ok(setSpec);

  // Non-specialized input does NOT reserve requestId in ledger.
  const nonSpec = await setSpec(`${epoch}.c:1`, tabRef, 10, "hi");
  assert.equal("status" in nonSpec && nonSpec.status, "not_specialized");
  assert.equal(ledger.get(`${epoch}.c:1`).kind, "unknown");
  assert.equal(writeCount, 0);

  // Specialized input reserves & settles ledger; retrying same requestId replays receipt without re-mutating.
  probeKind = "specialized";
  const first = await setSpec(`${epoch}.c:2`, tabRef, 10, "2026-12-11");
  assert.equal("status" in first && first.status, "ok");
  assert.equal(writeCount, 1);
  assert.equal(ledger.get(`${epoch}.c:2`).kind, "dispatched");

  const replay = await setSpec(`${epoch}.c:2`, tabRef, 10, "2026-12-11");
  assert.equal("kind" in replay && replay.kind, "dispatched");
  assert.equal(writeCount, 1);
  assert.equal(latched, 0);

  // classifyEditableInputViaCdp distinguishes plain TEXTAREA vs Monaco's hidden <textarea> inside .monaco-editor.
  let inMonaco = false;
  const textareaSession: FileChooserSession = {
    isDestroyed: () => false,
    isDevToolsOpened: () => false,
    send: async (method, params) => {
      if (method === "DOM.describeNode") return { node: { nodeName: "TEXTAREA", attributes: [] } };
      if (method === "DOM.resolveNode") return { object: { objectId: "obj-ta" } };
      if (method === "Runtime.callFunctionOn") {
        const fn = new Function("return (" + String(params?.["functionDeclaration"] ?? "") + ")")() as () => string;
        const el = { nodeType: 1, tagName: "TEXTAREA", isContentEditable: false, closest: () => (inMonaco ? {} : null) };
        return { result: { value: fn.call(el) } };
      }
      return {};
    },
  };
  assert.equal(await classifyEditableInputViaCdp(textareaSession, 12), "native_textarea");
  inMonaco = true;
  assert.equal(await classifyEditableInputViaCdp(textareaSession, 12), "rich_editor");
  assert.equal(typeof admitLeaseCall, "function");
});

test("B6 AutomationDomHelpers: disabled trigger/file-input refused; disabled select/option/optgroup refused", async () => {
  const capturedCalls: Array<{ method: string; params?: Record<string, unknown> | undefined }> = [];
  let describeAttrs: string[] = [];
  let describeTag = "BUTTON";

  const fakeSession: LiveSession = {
    isDestroyed: () => false,
    isDevToolsOpened: () => false,
    send: async (method, params) => {
      capturedCalls.push({ method, params });
      if (method === "DOM.describeNode") {
        return { node: { nodeName: describeTag, attributes: describeAttrs } };
      }
      if (method === "DOM.resolveNode") {
        return { object: { objectId: "obj-1" } };
      }
      if (method === "Runtime.callFunctionOn") {
        const fnDecl = String(params?.["functionDeclaration"] ?? "");
        const args = (params?.["arguments"] as Array<{ value: unknown }>) ?? [];
        // Execute the injected selectOption function against a fake disabled/enabled <select>.
        const fn = new Function("return (" + fnDecl + ")")() as (
          targetValue: string | null,
          targetLabel: string | null,
          targetValues: string[] | null,
        ) => string;
        const disabledOptgroup = { disabled: true };
        const fakeSelect = {
          tagName: "SELECT",
          disabled: describeAttrs.includes("disabled"),
          multiple: describeAttrs.includes("multiple"),
          value: "a",
          options: [
            { value: "a", label: "Alpha", textContent: "Alpha", disabled: false, selected: true, closest: () => null },
            { value: "b", label: "Beta", textContent: "Beta", disabled: true, selected: false, closest: () => null },
            { value: "c", label: "Gamma", textContent: "Gamma", disabled: false, selected: false, closest: () => disabledOptgroup },
            { value: "d", label: "Delta", textContent: "Delta", disabled: false, selected: false, closest: () => null },
          ],
          dispatchEvent: () => true,
        };
        const value = fn.call(
          fakeSelect,
          args[0]?.value as string | null,
          args[1]?.value as string | null,
          args[2]?.value as string[] | null,
        );
        return { result: { value } };
      }
      return {};
    },
  };

  const helpers = createAutomationDomHelpers(async () => fakeSession);

  // Disabled button upload trigger is refused BEFORE touching file chooser or clicking.
  describeTag = "BUTTON";
  describeAttrs = ["aria-disabled", "true"];
  assert.equal(await helpers.uploadFiles("tab-1", 10, ["/tmp/a.txt"]), "field_mismatch");
  assert.equal(capturedCalls.some((c) => c.method === "Page.setInterceptFileChooserDialog"), false);

  // Disabled <select> refused.
  describeTag = "SELECT";
  describeAttrs = ["disabled", ""];
  assert.equal(await helpers.selectOption("tab-1", 20, { value: "a" }), "field_mismatch");

  // Disabled <option> and <optgroup disabled> refused; enabled option succeeds.
  describeAttrs = [];
  assert.equal(await helpers.selectOption("tab-1", 20, { value: "b" }), "field_mismatch");
  assert.equal(await helpers.selectOption("tab-1", 20, { value: "c" }), "field_mismatch");
  assert.equal(await helpers.selectOption("tab-1", 20, { value: "d" }), "ok");
});

test("B6 specialized inputs: date/color/range use owner-realm setter + _valueTracker; text returns not_specialized", async () => {
  let nodeName = "INPUT";
  let attrs = ["type", "date"];
  let trackerResetTo: string | null = null;
  let assignedValue = "2026-01-01";
  const events: string[] = [];

  const session: FileChooserSession = {
    isDestroyed: () => false,
    isDevToolsOpened: () => false,
    send: async (method, params) => {
      if (method === "DOM.describeNode") return { node: { nodeName, attributes: attrs } };
      if (method === "DOM.resolveNode") return { object: { objectId: "obj-date" } };
      if (method === "Runtime.callFunctionOn") {
        const fnDecl = String(params?.["functionDeclaration"] ?? "");
        const nextVal = ((params?.["arguments"] as Array<{ value: unknown }>)?.[0]?.value as string) ?? "";
        const FakeInputCtor = function () {};
        Object.defineProperty(FakeInputCtor.prototype, "value", {
          configurable: true,
          get() {
            return assignedValue;
          },
          set(v: string) {
            assignedValue = v;
          },
        });
        const fakeEl = Object.create(FakeInputCtor.prototype) as Record<string, unknown>;
        fakeEl["tagName"] = "INPUT";
        fakeEl["disabled"] = false;
        fakeEl["readOnly"] = false;
        fakeEl["ownerDocument"] = { defaultView: { HTMLInputElement: FakeInputCtor } };
        fakeEl["_valueTracker"] = {
          setValue: (v: string) => {
            trackerResetTo = v;
          },
        };
        fakeEl["dispatchEvent"] = (ev: { type: string }) => {
          events.push(ev.type);
          return true;
        };
        const fn = new Function("return (" + fnDecl + ")")() as (v: string) => string;
        return { result: { value: fn.call(fakeEl, nextVal) } };
      }
      return {};
    },
  };

  assert.equal(await setSpecializedInputViaCdp(session, 55, "2026-12-11"), "ok");
  assert.equal(assignedValue, "2026-12-11");
  assert.equal(trackerResetTo, "2026-01-01");
  assert.deepEqual(events, ["input", "change"]);

  // Ordinary text input returns not_specialized so rich keyboard path runs.
  attrs = ["type", "text"];
  assert.equal(await setSpecializedInputViaCdp(session, 55, "hello"), "not_specialized");

  // Disabled range input is refused with field_mismatch.
  attrs = ["type", "range", "disabled", ""];
  assert.equal(await setSpecializedInputViaCdp(session, 55, "50"), "field_mismatch");

  // Textarea is not specialized.
  nodeName = "TEXTAREA";
  attrs = [];
  assert.equal(await setSpecializedInputViaCdp(session, 55, "hello"), "not_specialized");
});

test("B6 Canvas DPR & pinch-zoom visualViewport: toCssPoint scales screenshot coords accurately", () => {
  const port = {} as AutomationPort;
  const tabRef: AgentTabRef = { threadId: "t1", tabId: "tab-canvas", generation: 2 };

  // Retina DPR = 2 (no pinch-zoom): 2880x1800 screenshot over 1440x900 CSS viewport.
  recordScreenshotScale(port, tabRef, 2880, 1800, 1440, 900, {
    offsetX: 0,
    offsetY: 0,
    scale: 1,
    width: 1440,
    height: 900,
  });
  assert.deepEqual(
    toCssPoint(port, tabRef, { x: 400, y: 300, coordinateSpace: "screenshot" }),
    { x: 200, y: 150 },
  );
  // CSS-space point passes through untouched.
  assert.deepEqual(
    toCssPoint(port, tabRef, { x: 400, y: 300, coordinateSpace: "css" }),
    { x: 400, y: 300 },
  );

  // Retina DPR = 2 + pinch-zoom scale = 2 (visual viewport 720x450 at offset 120, 80).
  recordScreenshotScale(port, tabRef, 2880, 1800, 1440, 900, {
    offsetX: 120,
    offsetY: 80,
    scale: 2,
    width: 720,
    height: 450,
  });
  // Pointer dispatch (Input.dispatchMouseEvent) expects visual-viewport CSS coords WITHOUT + offsetX/Y.
  assert.deepEqual(
    toCssPoint(port, tabRef, { x: 1440, y: 900, coordinateSpace: "screenshot" }),
    { x: 360, y: 225 },
  );
  // Layout bounding-box hit-testing (getBoundingClientRect()) DOES add + offsetX/Y.
  assert.deepEqual(
    toLayoutCssPoint(port, tabRef, { x: 1440, y: 900, coordinateSpace: "screenshot" }),
    { x: 480, y: 305 },
  );
});

test("B6 Lit / nested open + closed Shadow DOM with <slot>: buildObservationDraft and tab.read() return complete composed text", async () => {
  // Construct a DOMSnapshot with:
  //   0: #document
  //   1: MY-CARD (Lit host, open shadow root at node 2 + slotted light-DOM child text at node 6)
  //   2: #document-fragment (open shadow root of MY-CARD)
  //   3: H2 ("Lit Header") -> text node 4
  //   5: SLOT (projects node 6)
  //   6: SPAN ("Slotted Light Content") -> text node 7
  //   8: CLOSED-HOST (closed shadow root at node 9)
  //   9: #document-fragment (closed shadow root)
  //  10: BUTTON ("Closed Action") -> text node 11
  const strings = [
    "",
    "#document",
    "MY-CARD",
    "#document-fragment",
    "H2",
    "#text",
    "Lit Header",
    "SLOT",
    "SPAN",
    "Slotted Light Content",
    "CLOSED-HOST",
    "BUTTON",
    "Closed Action",
    "open",
    "closed",
    "visible",
    "block",
    "1",
    "0",
    "normal",
    "none",
    "auto",
    "https://lit.example/",
    "Lit Page",
    "main",
  ];
  const s = (v: string) => strings.indexOf(v);
  const snapshot = {
    strings,
    documents: [
      {
        frameId: s("main"),
        documentURL: s("https://lit.example/"),
        title: s("Lit Page"),
        nodes: {
          parentIndex: [-1, 0, 1, 2, 3, 2, 1, 6, 0, 8, 9, 10],
          nodeType: [9, 1, 11, 1, 3, 1, 1, 3, 1, 11, 1, 3],
          nodeName: [
            s("#document"),
            s("MY-CARD"),
            s("#document-fragment"),
            s("H2"),
            s("#text"),
            s("SLOT"),
            s("SPAN"),
            s("#text"),
            s("CLOSED-HOST"),
            s("#document-fragment"),
            s("BUTTON"),
            s("#text"),
          ],
          nodeValue: [-1, -1, -1, -1, s("Lit Header"), -1, -1, s("Slotted Light Content"), -1, -1, -1, s("Closed Action")],
          backendNodeId: [1, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20],
          attributes: [[], [], [], [], [], [], [], [], [], [], [], []],
          shadowRootType: { index: [2, 9], value: [s("open"), s("closed")] },
        },
        layout: {
          nodeIndex: [1, 3, 4, 6, 7, 8, 10, 11],
          bounds: [
            [0, 0, 400, 200],
            [10, 10, 200, 30],
            [10, 10, 200, 30],
            [10, 50, 250, 24],
            [10, 50, 250, 24],
            [10, 90, 200, 40],
            [10, 90, 120, 36],
            [10, 90, 120, 36],
          ],
          text: [-1, -1, s("Lit Header"), -1, s("Slotted Light Content"), -1, -1, s("Closed Action")],
          styles: [
            [s("visible"), s("block"), s("1"), s("0"), s("normal"), s("none"), s("auto")],
            [s("visible"), s("block"), s("1"), s("0"), s("normal"), s("none"), s("auto")],
            [s("visible"), s("block"), s("1"), s("0"), s("normal"), s("none"), s("auto")],
            [s("visible"), s("block"), s("1"), s("0"), s("normal"), s("none"), s("auto")],
            [s("visible"), s("block"), s("1"), s("0"), s("normal"), s("none"), s("auto")],
            [s("visible"), s("block"), s("1"), s("0"), s("normal"), s("none"), s("auto")],
            [s("visible"), s("block"), s("1"), s("0"), s("normal"), s("none"), s("auto")],
            [s("visible"), s("block"), s("1"), s("0"), s("normal"), s("none"), s("auto")],
          ],
        },
      },
    ],
  };

  const tabRef: AgentTabRef = { threadId: "t1", tabId: "tab-lit", generation: 1 };
  const { draft } = buildObservationDraft({
    ref: tabRef,
    surfaceGeneration: 1,
    title: "Lit Page",
    frameTree: { frame: { id: "main", url: "https://lit.example/" } },
    snapshot,
    ax: [],
    isSensitiveField: () => false,
    viewport: { width: 1280, height: 800 },
  });

  const texts = draft.elements.map((e) => e.text ?? e.name ?? "").join(" | ");
  assert.ok(texts.includes("Lit Header"), `expected Lit Header in: ${texts}`);
  assert.ok(texts.includes("Slotted Light Content"), `expected Slotted Light Content in: ${texts}`);
  assert.ok(texts.includes("Closed Action"), `expected Closed Action in: ${texts}`);

  // Verify serveReadPageOp (tab.read()) surfaces all three texts cleanly.
  const fakePort = {
    observe: async () => ({
      version: 1 as const,
      ref: tabRef,
      surfaceGeneration: 1,
      url: "https://lit.example/",
      title: "Lit Page",
      viewport: { width: 1280, height: 800, scrollX: 0, scrollY: 0 },
      frames: draft.frames,
      elements: draft.elements,
      omitted: { total: 0, byReason: {} },
      truncated: false,
    }),
  } as unknown as AutomationPort;

  const readOut = await serveReadPageOp({
    port: fakePort,
    tabRef,
    id: "req-read",
    request: { op: "read_page", tabRef },
    deadline: Date.now() + 5_000,
    now: () => Date.now(),
    maxReplyBytes: 256 * 1024,
  });
  assert.equal(readOut.kind, "ok");
  const readVal = readOut.value as { text: string; lines: ReadonlyArray<string> };
  assert.ok(readVal.text.includes("Lit Header"), readVal.text);
  assert.ok(readVal.text.includes("Slotted Light Content"), readVal.text);
  assert.ok(readVal.text.includes("Closed Action"), readVal.text);
});

test("nested chooser ignores events during arming and late events from another session", async () => {
  const listeners = new Set<Parameters<NonNullable<FileChooserSession["onMessage"]>>[0]>();
  const emit = (id: number, session: string) => {
    for (const listener of listeners) listener({}, "Page.fileChooserOpened", {
      frameId: "inner", backendNodeId: id, mode: "selectSingle",
    }, session);
  };
  const delivered: unknown[] = [];
  const session = {
    isDestroyed: () => false,
    isDevToolsOpened: () => false,
    chooserSessionId: () => "current",
    onMessage: (listener) => listeners.add(listener),
    offMessage: (listener) => listeners.delete(listener),
    sendMain: async (method, params) => {
      if (method === "Input.dispatchMouseEvent" && params?.["type"] === "mouseReleased") {
        emit(20, "previous");
        emit(30, "current");
      }
      return {};
    },
    send: async (method, params) => {
      if (method === "DOM.getContentQuads") return { quads: [[0, 0, 80, 0, 80, 40, 0, 40]] };
      if (method === "Page.setInterceptFileChooserDialog" && params?.["enabled"]) emit(10, "current");
      if (method === "DOM.setFileInputFiles") delivered.push(params?.["backendNodeId"]);
      return {};
    },
  } satisfies FileChooserSession & { chooserSessionId: () => string };
  assert.equal(await uploadViaFileChooserIntercept(session, 42, ["staged.txt"], { triggerFrameId: "inner" }), "ok");
  assert.deepEqual(delivered, [30]);
  assert.equal(listeners.size, 0);
});
