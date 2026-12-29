import assert from "node:assert/strict";
import { describe, it, mock, test } from "node:test";
import { isSensitiveField } from "@goat2/secret-redaction";
import { decideFrame } from "../CaptureRedaction.ts";
import { decideLive } from "../RecordingRedaction.ts";
import { admitLeaseCall, checkCdpParams, createReceiptLedger, newAutomationEpoch, type AgentTabRef } from "./AutomationPort.ts";
import { createAutomationDomHelpers } from "./AutomationDomHelpers.ts";
import { createAutomationActions } from "./AutomationActions.ts";
import { agentInputOptionsForCdp } from "../Input.ts";
import {
  classifyEditableInputViaCdp,
  setSpecializedInputViaCdp,
  uploadViaFileChooserIntercept,
  type FileChooserSession,
} from "./FileChooserAndInputs.ts";
import { snapshot } from "./testing/browserSnapshot.test.harness.ts";
import { buildObservationDraft } from "./ObservationDraftBuilder.ts";
import { dispatchRichTextSteps, normalizeInputText, splitRichTextRuns } from "../../screen/ScreenTabRichInput.ts";

test("B6 rich input: NFC normalizes Korean NFD/combining accents and splits newline/tab only when enabled", () => {
  const nfdKorean = "한글 입력".normalize("NFD");
  assert.notEqual(nfdKorean, "한글 입력");
  assert.equal(normalizeInputText(nfdKorean), "한글 입력");
  assert.equal(normalizeInputText("cafe\u0301"), "café");

  const richSteps = splitRichTextRuns(`line1\r\n\t${nfdKorean}\rline3`, { translateEnter: true, translateTab: true });
  assert.deepEqual(richSteps, [
    { kind: "text", text: "line1" }, { kind: "key", key: "Enter" }, { kind: "key", key: "Tab" },
    { kind: "text", text: "한글 입력" }, { kind: "key", key: "Enter" }, { kind: "text", text: "line3" },
  ]);

  // Native <textarea>: translates Enter only; keeps literal \t inside Input.insertText so focus never jumps.
  const textareaSteps = splitRichTextRuns("a\n\tb", { translateEnter: true, translateTab: false });
  assert.deepEqual(textareaSteps, [
    { kind: "text", text: "a" }, { kind: "key", key: "Enter" }, { kind: "text", text: "\tb" },
  ]);

  // Native <input>: pure NFC Input.insertText (no Enter form submit, no Tab focus jump).
  const inputSteps = splitRichTextRuns(`a\t${nfdKorean}`, { translateEnter: false, translateTab: false });
  assert.deepEqual(inputSteps, [{ kind: "text", text: "a\t한글 입력" }]);
});

test("B6 rich input: dispatchRichTextSteps emits Input.insertText and real Enter/Tab key events", async () => {
  const sent: Array<{ method: string; params: Record<string, unknown>; requestId: string }> = [];
  const tabRef: AgentTabRef = { threadId: "t1", tabId: "tab-1", generation: 1 };

  const outcome = await dispatchRichTextSteps({
    text: "first\n\t한글".normalize("NFD"), translateEnter: true, translateTab: true,
    primaryId: "req-rich", stepId: suffix => `req-rich:${suffix}`,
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
  const enter = { key: "Enter", code: "Enter", windowsVirtualKeyCode: 13, nativeVirtualKeyCode: 13 };
  const tab = { key: "Tab", code: "Tab", windowsVirtualKeyCode: 9, nativeVirtualKeyCode: 9 };
  assert.deepEqual(
    sent.slice(1, 5).map((s) => [s.params, s.requestId]),
    [
      [{ type: "keyDown", ...enter, text: "\r", unmodifiedText: "\r" }, "req-rich:t1"],
      [{ type: "keyUp", ...enter }, "req-rich:t1u"],
      [{ type: "rawKeyDown", ...tab }, "req-rich:t2"],
      [{ type: "keyUp", ...tab }, "req-rich:t2u"],
    ],
  );
  // P2 #9: Input.imeSetComposition is suppressed as agent input.
  assert.deepEqual(agentInputOptionsForCdp("Input.imeSetComposition", { text: "한" }), { kind: "key" });
});

test("B6 AutomationPort: Input.imeSetComposition is admitted with closed param schema", () => {
  const params = { text: "한", selectionStart: 1, selectionEnd: 1 };
  const ok = checkCdpParams("Input.imeSetComposition", { ...params });
  assert.ok("params" in ok);
  assert.deepEqual(ok.params, params);
  const bad = checkCdpParams("Input.imeSetComposition", { ...params, rogue: true });
  assert.ok("kind" in bad);
  assert.equal(bad.kind, "refused");
  assert.equal(bad.reason, "params_not_allowed");
});

// Execute the actual injected CDP function against the fixture's DOM element.
function domSession(nodeName: string, attributes: string[], element: object) {
  const node = { nodeName, attributes };
  const calls: string[] = [];
  const session: FileChooserSession = {
    isDestroyed: () => false,
    isDevToolsOpened: () => false,
    send: async (method, params) => {
      calls.push(method);
      if (method === "DOM.describeNode") return { node };
      if (method === "DOM.resolveNode") return { object: { objectId: "obj-1" } };
      if (method !== "Runtime.callFunctionOn") return {};
      const args = (params?.["arguments"] as Array<{ value: unknown }>) ?? [];
      const fn = new Function("return (" + String(params?.["functionDeclaration"]) + ")")();
      return { result: { value: fn.apply(element, args.map((arg) => arg.value)) } };
    },
  };
  return { session, node, calls };
}

test("B6 AutomationActions ledger: setSpecializedInputValue reserves/replays ledger and leaves non-specialized id free", async () => {
  const epoch = newAutomationEpoch();
  const ledger = createReceiptLedger(epoch, 64).forThread("env:t1");
  const tabRef: AgentTabRef = { threadId: "env:t1", tabId: "tab-1", generation: 1 };
  const write = mock.fn(async () => "ok");
  const latch = mock.fn();
  let probeKind = "rich_editor";
  const url = "https://app.example/";
  const { setSpecializedInputValue: setSpec } = createAutomationActions({
    threadKey: tabRef.threadId,
    now: () => 1000,
    live: () => ({ state: { url, title: "App" }, tab: { ...tabRef, url, destroyed: false } }),
    ledger: () => ledger,
    fence: {},
    collabGuards: { checkMutationAllowed: () => null, latchUnknownEffect: latch },
    tabs: { classifyEditableInput: async () => probeKind, setSpecializedInputValue: write },
  } as unknown as Parameters<typeof createAutomationActions>[0]);
  assert.ok(setSpec);

  // Non-specialized input does NOT reserve requestId in ledger.
  const nonSpec = await setSpec(`${epoch}.c:1`, tabRef, 10, "hi");
  assert.equal("status" in nonSpec && nonSpec.status, "not_specialized");
  assert.equal(ledger.get(`${epoch}.c:1`).kind, "unknown");
  assert.equal(write.mock.callCount(), 0);

  // Specialized input reserves & settles ledger; retrying same requestId replays receipt without re-mutating.
  probeKind = "specialized";
  const first = await setSpec(`${epoch}.c:2`, tabRef, 10, "2026-12-11");
  assert.equal("status" in first && first.status, "ok");
  assert.equal(write.mock.callCount(), 1);
  assert.equal(ledger.get(`${epoch}.c:2`).kind, "dispatched");

  const replay = await setSpec(`${epoch}.c:2`, tabRef, 10, "2026-12-11");
  assert.equal("kind" in replay && replay.kind, "dispatched");
  assert.equal(write.mock.callCount(), 1);
  assert.equal(latch.mock.callCount(), 0);

  // classifyEditableInputViaCdp distinguishes plain TEXTAREA vs Monaco's hidden <textarea> inside .monaco-editor.
  let inMonaco = false;
  const { session } = domSession("TEXTAREA", [], {
    nodeType: 1, tagName: "TEXTAREA", isContentEditable: false, closest: () => (inMonaco ? {} : null),
  });
  assert.equal(await classifyEditableInputViaCdp(session, 12), "native_textarea");
  inMonaco = true;
  assert.equal(await classifyEditableInputViaCdp(session, 12), "rich_editor");
  assert.equal(typeof admitLeaseCall, "function");
});

test("B6 AutomationDomHelpers: disabled trigger/file-input refused; disabled select/option/optgroup refused", async () => {
  const option = (value: string, label: string, disabled = false, groupDisabled = false) => ({
    value, label, textContent: label, disabled, selected: value === "a",
    closest: () => groupDisabled ? { disabled: true } : null,
  });
  const select = {
    tagName: "SELECT", value: "a", disabled: true, multiple: false, dispatchEvent: () => true,
    options: [option("a", "Alpha"), option("b", "Beta", true), option("c", "Gamma", false, true), option("d", "Delta")],
  };
  const { session, node, calls } = domSession("BUTTON", ["aria-disabled", "true"], select);
  const helpers = createAutomationDomHelpers(async () => session);
  assert.equal(await helpers.uploadFiles("tab-1", 10, ["/tmp/a.txt"]), "field_mismatch");
  assert.equal(calls.includes("Page.setInterceptFileChooserDialog"), false);

  node.nodeName = "SELECT";
  for (const [value, expected] of [["a", "field_mismatch"], ["b", "field_mismatch"], ["c", "field_mismatch"], ["d", "ok"]] as const) {
    select.disabled = value === "a";
    node.attributes = select.disabled ? ["disabled", ""] : [];
    assert.equal(await helpers.selectOption("tab-1", 20, { value }), expected, value);
  }
});

test("B6 specialized inputs: date/color/range use owner-realm setter + _valueTracker; text returns not_specialized", async () => {
  const events: string[] = [];
  let trackerResetTo: string | null = null;
  let assignedValue = "2026-01-01";
  class FakeInput {
    tagName = "INPUT";
    disabled = false;
    readOnly = false;
    ownerDocument = { defaultView: { HTMLInputElement: FakeInput } };
    _valueTracker = { setValue: (v: string) => { trackerResetTo = v; } };
    get value() { return assignedValue; }
    set value(v: string) { assignedValue = v; }
    dispatchEvent(event: Event) {
      events.push(event.type);
      return true;
    }
  }
  const { session, node } = domSession("INPUT", ["type", "date"], new FakeInput());
  assert.equal(await setSpecializedInputViaCdp(session, 55, "2026-12-11"), "ok");
  assert.equal(assignedValue, "2026-12-11");
  assert.equal(trackerResetTo, "2026-01-01");
  assert.deepEqual(events, ["input", "change"]);

  node.attributes = ["type", "text"];
  assert.equal(await setSpecializedInputViaCdp(session, 55, "hello"), "not_specialized");
  node.attributes = ["type", "range", "disabled", ""];
  assert.equal(await setSpecializedInputViaCdp(session, 55, "50"), "field_mismatch");
  node.nodeName = "TEXTAREA";
  node.attributes = [];
  assert.equal(await setSpecializedInputViaCdp(session, 55, "hello"), "not_specialized");
});

function chooserFixture(frameId: string, multiple = false, nested = false) {
  type Listener = Parameters<NonNullable<FileChooserSession["onMessage"]>>[0];
  const listeners = new Set<Listener>();
  const armed: unknown[] = [];
  const clicks: unknown[] = [];
  const mainFiles: unknown[] = [];
  const frameFiles: unknown[] = [];
  let wrapped = 0;
  function emit(backendNodeId: number, sessionId?: string) {
    const mode = multiple ? "selectMultiple" : "selectSingle";
    for (const listener of listeners) {
      listener({}, "Page.fileChooserOpened", { frameId, backendNodeId, mode }, sessionId);
    }
  }
  const session = {
    isDestroyed: () => false,
    isDevToolsOpened: () => false,
    onMessage: (listener) => listeners.add(listener),
    offMessage: (listener) => listeners.delete(listener),
    ...(nested ? { chooserSessionId: () => "current" } : {
      runAsAgentInput: async (_opts, fn) => {
        wrapped += 1;
        return fn();
      },
    }),
    sendMain: async (method, params) => {
      if (!nested && method === "Page.getFrameTree") return { frameTree: { frame: { id: "main-frame-1" } } };
      if (method === "Page.setInterceptFileChooserDialog") armed.push(params?.["enabled"]);
      if (method === "DOM.setFileInputFiles") mainFiles.push(params);
      if (method === "Input.dispatchMouseEvent") {
        clicks.push(params?.["type"]);
        if (params?.["type"] === "mouseReleased" && frameId) {
          if (nested) {
            emit(20, "previous");
            emit(30, "current");
          } else {
            queueMicrotask(() => emit(777, multiple ? "child-sess-9" : undefined));
          }
        }
      }
      return {};
    },
    send: async (method, params) => {
      if (method === "DOM.getContentQuads") {
        return { quads: [nested ? [0, 0, 80, 0, 80, 40, 0, 40] : [10, 20, 110, 20, 110, 60, 10, 60]] };
      }
      if (nested && method === "Page.setInterceptFileChooserDialog" && params?.["enabled"]) emit(10, "current");
      if (method === "DOM.setFileInputFiles") frameFiles.push(params);
      return {};
    },
  } satisfies FileChooserSession;
  return { session, listeners, armed, clicks, mainFiles, frameFiles, get wrapped() { return wrapped; } };
}

test("B6 Page.fileChooserOpened: top-level arm/click, frame confinement, OOPIF delivery, post-click unknown_after_effect, and disarm", async () => {
  const pair = ["/tmp/a.txt", "/tmp/b.txt"];
  const main = "main-frame-1";
  const child = "subframe-9";
  for (const [frame, files, expected] of [
    [main, ["/tmp/staged/a.txt"], "ok"],
    [main, pair, "unknown_after_effect"],
    ["rogue-subframe", ["/tmp/a.txt"], "unknown_after_effect"],
    [child, pair, "ok"],
    ["", ["/tmp/a.txt"], "unknown_after_effect"],
  ] as const) {
    const fixture = chooserFixture(frame, frame === child);
    const result = await uploadViaFileChooserIntercept(fixture.session, 42, [...files], {
      tabId: "t-fc",
      ...(frame === child ? { triggerFrameId: child } : {}),
      ...(!frame || frame === "rogue-subframe" ? { deadlineAt: performance.now() + 25 } : {}),
    });
    assert.equal(result, expected, frame);
    assert.equal(fixture.wrapped, 1);
    assert.equal(fixture.listeners.size, 0);
    assert.deepEqual(fixture.armed, [true, false]);
    assert.ok(fixture.clicks.includes("mousePressed"));
    const delivery = [{ backendNodeId: 777, files }];
    assert.deepEqual(fixture.mainFiles, frame === main && expected === "ok" ? delivery : []);
    assert.deepEqual(fixture.frameFiles, frame === child ? delivery : []);
  }
});

test("nested chooser ignores events during arming and late events from another session", async () => {
  const { session, frameFiles, listeners } = chooserFixture("inner", false, true);
  assert.equal(await uploadViaFileChooserIntercept(session, 42, ["staged.txt"], { triggerFrameId: "inner" }), "ok");
  assert.deepEqual(frameFiles, [{ backendNodeId: 30, files: ["staged.txt"] }]);
  assert.equal(listeners.size, 0);
});

type InputField = { attrs: Record<string, string>; value?: string; role: string; name: string; size: [number, number] };

// DOM and AX ids start at 3, after the two ancestors without layout boxes.
function observeInputs(id: string, url: string, title: string, fields: InputField[]) {
  const inputs = fields.map(({ attrs, size, value }, i) => ({
    attrs, ...(value !== undefined && { value }), type: 1 as const, name: "INPUT", parent: 1, bounds: [0, 40 * i, ...size] as [number, number, number, number],
  }));
  return buildObservationDraft({
    ref: { threadId: "thr-" + id, tabId: "tab-" + id, generation: 1 },
    surfaceGeneration: 1, title, isSensitiveField,
    snapshot: snapshot([{ url, frameId: "main", nodes: [
      { type: 1, name: "HTML", parent: -1, laidOut: false }, { type: 1, name: "BODY", parent: 0, laidOut: false }, ...inputs,
    ] }]),
    frameTree: { frame: { id: "main", url } },
    ax: fields.map(({ role, name }, i) => ({
      frameId: "main", backendDOMNodeId: i + 3, role: { value: role }, name: { value: name },
    })),
  });
}

describe("B4: <input type=file> ObservationDraftBuilder naming without leaking selected filename", () => {
  it("emits 'Choose File' fallback for unnamed file input and never leaks Chromium axName when filled", () => {
    const { draft } = observeInputs("b4", "https://example.test/upload", "Upload", [
      {
        attrs: { "type": "file" }, value: "C:\\fakepath\\secret-tax-return.pdf",
        role: "button", name: "Choose File: secret-tax-return.pdf", size: [120, 30],
      },
      { attrs: { "type": "file", "placeholder": "Drop PDF here" }, role: "button", name: "", size: [120, 30] },
    ]);
    for (const [id, filled, name] of [[3, true, "Choose File"], [4, false, "Drop PDF here"]] as const) {
      const input = draft.elements.find(e => e.backendNodeId === id);
      assert.ok(input);
      assert.deepEqual([input.field?.kind, input.field?.filled, input.name], ["file", filled, name]);
      assert.ok(!input.name?.includes("secret-tax-return.pdf"));
    }
  });
});

describe("P0 #2 (BD-203): Korean sensitive field masking on desktop primary paths", () => {
  it("marks Korean placeholder/aria-label/AX-named text fields sensitive in ObservationDraftBuilder, CaptureRedaction, and RecordingRedaction while excluding checkboxes", () => {
    const { draft, sensitiveValues } = observeInputs("kor", "https://bank.example.kr/login", "로그인", [
      {
        attrs: { "type": "text", "placeholder": "비밀번호 입력" }, value: "korSecretPass99",
        role: "textbox", name: "", size: [200, 32],
      },
      {
        attrs: { "type": "text", "id": "otp-korean" }, value: "918273",
        role: "textbox", name: "인증번호", size: [200, 32],
      },
      { attrs: { "type": "checkbox", "aria-label": "비밀번호 표시" }, role: "checkbox", name: "비밀번호 표시", size: [20, 20] },
    ]);
    assert.equal(draft.elements.find((e) => e.backendNodeId === 3)?.sensitive, true);
    assert.equal(draft.elements.find((e) => e.backendNodeId === 4)?.sensitive, true);
    assert.equal(draft.elements.find((e) => e.backendNodeId === 5)?.sensitive, undefined);
    assert.ok(sensitiveValues.includes("korSecretPass99"));
    assert.ok(sensitiveValues.includes("918273"));

    const field = { type: "text", autocomplete: null, name: null, id: null, value: "plain-text" };
    const capDecision = decideFrame({
      fields: [
        { ...field, index: 0, placeholder: "카드번호 입력" },
        { ...field, index: 1, ariaLabel: "주민등록번호" },
        { ...field, index: 2, label: "계좌번호" },
        { ...field, index: 3, type: "checkbox", ariaLabel: "비밀번호 저장", value: "on" },
        { ...field, index: 4, placeholder: "검색어", value: "날씨" },
      ],
      texts: [], used: 0, overflow: false,
    });
    assert.deepEqual(capDecision.show, [3, 4]);

    // RecordingRedaction.decideLive masks Korean-labeled fields too.
    const liveDecision = decideLive({
      fields: [
        { ...field, index: 0, title: "보안카드", value: "1234" },
        { ...field, index: 1, placeholder: "이름", value: "홍길동" },
      ],
      texts: [],
    });
    assert.deepEqual(liveDecision.show, [1]);
  });
});
