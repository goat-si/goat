// Contract tests for the P3-B automation port core (AutomationPort.ts): closed lease, projections, closed params, clipboard block, ledger.
import { strict as assert } from "node:assert";
import { test } from "node:test";
import {
  CDP_ALLOWED_EVENTS,
  CDP_ALLOWED_METHODS,
  checkLeaseCall,
  createBoundedQueue,
  createReceiptLedger,
  admitLeaseCall,
  checkCdpParams,
  EFFECTING_CDP_METHODS,
  newAutomationEpoch,
  toAutomationNavState,
  projectCdpEvent,
  projectCdpResult,
  REQUEST_ID_PATTERN,
  type AgentTabRef,
  type AutomationEvent,
} from "./AutomationPort.ts";

const ref: AgentTabRef = { threadId: "t1", tabId: "tab1", generation: 3 };
const live: { threadId: string; generation: number; controller: "agent" | "human" | "none"; devtoolsOpen: boolean } = { threadId: "t1", generation: 3, controller: "agent", devtoolsOpen: false };
const dispatched = (requestId: string) => ({ kind: "dispatched" as const, requestId, ref, at: 1 });
const SECRET = "hunter2";
const E = newAutomationEpoch();

test("closed CDP allowlist: only input/dialogs/geometry allowed; content/pixel/evaluate/reload methods and events blocked", () => {
  assert.deepEqual([...CDP_ALLOWED_METHODS].sort(), [
    "DOM.getBoxModel", "DOM.getContentQuads", "DOM.scrollIntoViewIfNeeded",
    "Input.dispatchDragEvent", "Input.dispatchKeyEvent", "Input.dispatchMouseEvent", "Input.dispatchTouchEvent",
    "Input.imeSetComposition", "Input.insertText", "Page.getLayoutMetrics", "Page.handleJavaScriptDialog",
  ]);
  for (const method of ["Page.reload", "Page.captureScreenshot", "Page.printToPDF", "Runtime.evaluate", "DOM.getOuterHTML", "Network.getCookies", "Target.attachToTarget", "constructor", "__proto__"]) {
    assert.equal(CDP_ALLOWED_METHODS.has(method), false, method);
    assert.equal(checkLeaseCall({ boundThreadId: "t1", ref, current: live, leaseLive: true, method })?.reason, "method_not_allowed", method);
    assert.equal(projectCdpResult(method, {}), null, method);
  }
  for (const event of ["Runtime.consoleAPICalled", "Page.frameNavigated", "Network.responseReceived", "hasOwnProperty"]) {
    assert.equal(CDP_ALLOWED_EVENTS.has(event), false, event);
    assert.equal(projectCdpEvent(event, {}), null, event);
  }
});

test("projections drop page strings/URLs/titles/inherited properties and keep only schema fields", () => {
  const box = projectCdpResult("DOM.getBoxModel", {
    model: { content: [0, 0, 10, 0, 10, 5, 0, 5], width: 10, height: 5, shapeOutside: { bounds: [1], shape: [SECRET] }, note: SECRET },
    extra: SECRET,
  });
  assert.deepEqual(box, { model: { content: [0, 0, 10, 0, 10, 5, 0, 5], width: 10, height: 5 } });
  assert.deepEqual(projectCdpResult("DOM.getBoxModel", Object.create({ width: 7, model: { width: 7 } }) as object), {});
  for (const method of EFFECTING_CDP_METHODS) assert.deepEqual(projectCdpResult(method, { anything: SECRET }), {}, method);
  assert.deepEqual(projectCdpEvent("Page.javascriptDialogOpening", { url: "https://a/?p=" + SECRET, message: SECRET, type: "prompt", defaultPrompt: SECRET, hasBrowserHandler: false }), { type: "prompt", hasBrowserHandler: false });
  assert.deepEqual(projectCdpEvent("Page.javascriptDialogClosed", { result: true, userInput: SECRET }), { result: true });
  const nav = toAutomationNavState({ kind: "LoadFailed", url: "https://x/?p=" + SECRET, title: SECRET, code: -105, description: SECRET }, { canGoBack: true, canGoForward: false });
  assert.deepEqual(nav, { phase: "failed", errorCode: -105, canGoBack: true, canGoForward: false });
});

test("lease gating checks tab, thread ownership, generation, devtools, controller=agent, and requestId on effecting methods", () => {
  const reason = (over: Partial<typeof live> | null, leaseLive = true, boundThreadId = "t1") =>
    checkLeaseCall({ boundThreadId, ref, current: over === null ? null : { ...live, ...over }, leaseLive })?.reason ?? null;
  assert.equal(reason(null), "tab_closed");
  assert.equal(reason({ threadId: "t2" }), "not_owner");
  assert.equal(reason({}, true, "t2"), "not_owner");
  assert.equal(reason({ generation: 4 }), "stale_generation");
  assert.equal(reason({ devtoolsOpen: true }), "devtools_open");
  assert.equal(reason({}, false), "lease_lost");
  assert.equal(reason({ controller: "human" }), "user_in_control");
  assert.equal(reason({ controller: "none" }), "not_in_control");
  for (const method of EFFECTING_CDP_METHODS) {
    assert.equal(checkLeaseCall({ boundThreadId: "t1", ref, current: live, leaseLive: true, method })?.reason, "request_id_required", method);
  }
  assert.equal(checkLeaseCall({ boundThreadId: "t1", ref, current: live, leaseLive: true, method: "DOM.getBoxModel" }), null);
});

test("closed param schemas block extra keys, drag files/URIs, clipboard shortcuts, middle-click paste, hidden keys, getters, and oversize inputs", () => {
  const refused = (method: string, params: Record<string, unknown>) => (checkCdpParams(method, params) as { reason?: string }).reason;
  assert.equal(refused("Page.handleJavaScriptDialog", { accept: true, scriptToEvaluateOnLoad: "evil()" }), "params_not_allowed");
  assert.equal(refused("Input.dispatchDragEvent", { type: "drop", x: 1, y: 2, data: { items: [], files: ["/etc/passwd"], dragOperationsMask: 1 } }), "params_not_allowed");
  assert.equal(refused("Input.dispatchDragEvent", { type: "drop", x: 1, y: 1, data: { items: [{ mimeType: "text/uri-list", data: "file:///etc/passwd" }], dragOperationsMask: 1 } }), "params_not_allowed");
  assert.equal(refused("DOM.getBoxModel", { objectId: "1.2.3" }), "params_not_allowed");
  assert.equal(refused("Input.dispatchMouseEvent", JSON.parse('{"type":"mouseMoved","x":1,"y":1,"__proto__":{"evil":1}}')), "params_not_allowed");
  assert.equal(refused("Input.dispatchMouseEvent", { type: "mouseReleased", x: 1, y: 1, button: "middle" }), "params_not_allowed");
  assert.equal(refused("Input.insertText", { text: "a".repeat(70_000) }), "params_not_allowed");
  for (const command of ["paste", "pasteAndMatchStyle", "copy", "cut", "yank"]) {
    assert.equal(refused("Input.dispatchKeyEvent", { type: "rawKeyDown", commands: [command] }), "params_not_allowed", command);
  }
  for (const params of [
    { type: "rawKeyDown", modifiers: 2, key: "v", windowsVirtualKeyCode: 86 },
    { type: "keyDown", modifiers: 4, key: "c" },
    { type: "keyDown", modifiers: 2, code: "KeyX" },
    { type: "keyDown", modifiers: 8, key: "Insert" },
  ]) {
    assert.equal(refused("Input.dispatchKeyEvent", params), "params_not_allowed", JSON.stringify(params));
  }
  const hidden = { accept: true };
  Object.defineProperty(hidden, "scriptToEvaluateOnLoad", { value: "x", enumerable: false });
  assert.equal(refused("Page.handleJavaScriptDialog", hidden), "params_not_allowed");
  const getter = {};
  Object.defineProperty(getter, "accept", { get: () => true, enumerable: true });
  assert.equal(refused("Page.handleJavaScriptDialog", getter), "params_not_allowed");
  const extra = { accept: true };
  const admitted = admitLeaseCall({ boundThreadId: "t1", ref, current: live, leaseLive: true, method: "Page.handleJavaScriptDialog", requestId: `${E}.c:1`, params: extra });
  assert.ok(!("kind" in admitted) && admitted.params !== extra && admitted.params["accept"] === true);
});

test("bounded queue delivers one overflow notice and ends subscription", () => {
  const delivered: AutomationEvent[] = [];
  let ended = 0;
  const queue = createBoundedQueue(2, (event) => delivered.push(event), () => (ended += 1));
  for (let i = 0; i < 4; i++) queue.push({ kind: "overflow", dropped: 0 });
  queue.drain();
  assert.deepEqual(delivered, [{ kind: "overflow", dropped: 3 }]);
  assert.equal(ended, 1);
  assert.equal(queue.ended, true);
});

test("receipt ledger: atomic reservation, op binding, monotonic receipts, eviction floor, thread isolation, and epoch_changed", () => {
  const root = createReceiptLedger(E, 2);
  const ledger = root.forThread("t1");
  const other = root.forThread("t2");
  assert.deepEqual(ledger.get(`${E}.c:1`), { kind: "unknown", requestId: `${E}.c:1`, reason: "not_in_ledger" });
  assert.equal(ledger.reserve(`${E}.c:1`, "click#1").kind, "new");
  assert.equal(ledger.reserve(`${E}.c:1`, "click#1").kind, "replay");
  const reused = ledger.reserve(`${E}.c:1`, "type#2");
  assert.ok(reused.kind === "refused" && reused.receipt.reason === "request_id_reused");
  ledger.settle(`${E}.c:1`, dispatched(`${E}.c:1`));
  assert.equal(ledger.settle(`${E}.c:1`, { kind: "refused", reason: "lease_lost", nothingSent: true, message: "late" }).kind, "dispatched");
  assert.equal(other.get(`${E}.c:1`).kind, "unknown");
  assert.ok(REQUEST_ID_PATTERN.test(`${E}.host-7:42`) && !REQUEST_ID_PATTERN.test("host7:42"));

  // Evicted IDs never re-dispatch; in-flight reservations are never evicted.
  for (const seq of [2, 3, 4]) { ledger.reserve(`${E}.c:${seq}`, `op${seq}`); ledger.settle(`${E}.c:${seq}`, dispatched(`${E}.c:${seq}`)); }
  const evicted = ledger.reserve(`${E}.c:1`, "click#1");
  assert.ok(evicted.kind === "replay" && evicted.receipt.kind === "unknown");
  assert.equal(ledger.reserve(`${E}.c:5`, "op5").kind, "new");
  for (const seq of [6, 7, 8]) { ledger.reserve(`${E}.c:${seq}`, "x"); ledger.settle(`${E}.c:${seq}`, dispatched(`${E}.c:${seq}`)); }
  assert.equal(ledger.reserve(`${E}.c:5`, "op5").kind, "replay");

  // openAgentTab replay survives eviction and stops after forgetTab.
  const openLedger = createReceiptLedger(E, 1).forThread("t1");
  assert.equal(openLedger.reserveOpen(`${E}.o:1`, "t1|https://a").kind, "new");
  assert.equal(openLedger.reserveOpen(`${E}.o:1`, "t1|https://evil").kind, "refused");
  openLedger.settleOpen(`${E}.o:1`, ref);
  for (const seq of [2, 3]) { openLedger.reserve(`${E}.o:${seq}`, "x"); openLedger.settle(`${E}.o:${seq}`, dispatched(`${E}.o:${seq}`)); }
  const replay = openLedger.reserveOpen(`${E}.o:1`, "t1|https://a");
  assert.ok(replay.kind === "tab" && replay.ref.tabId === ref.tabId);
  openLedger.forgetTab(ref.tabId);
  assert.notEqual(openLedger.reserveOpen(`${E}.o:1`, "t1|https://a").kind, "new");

  // New epoch after desktop restart returns epoch_changed and never dispatches.
  const after = createReceiptLedger(newAutomationEpoch(), 8).forThread("t1");
  const old = after.reserve(`${E}.c:1`, "click#1");
  assert.ok(old.kind === "replay" && old.receipt.kind === "unknown" && old.receipt.reason === "epoch_changed");
  const oldOpen = after.reserveOpen(`${E}.o:1`, "https://a");
  assert.ok(oldOpen.kind === "unknown" && oldOpen.receipt.reason === "epoch_changed");
});
