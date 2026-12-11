// Contract tests for the P3-B automation port core (AutomationPort.ts): closed lease, projections, queue, ledger.
import { strict as assert } from "node:assert";
import { test } from "node:test";
import {
  AUTOMATION_PORT_VERSION,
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

test("version 1", () => assert.equal(AUTOMATION_PORT_VERSION, 1));

test("the lease is closed: input, reload, dialogs and geometry only; no content, pixel or evaluate method", () => {
  assert.deepEqual([...CDP_ALLOWED_METHODS].sort(), [
    "DOM.getBoxModel",
    "DOM.getContentQuads",
    "DOM.scrollIntoViewIfNeeded",
    "Input.dispatchDragEvent",
    "Input.dispatchKeyEvent",
    "Input.dispatchMouseEvent",
    "Input.dispatchTouchEvent",
    "Input.imeSetComposition",
    "Input.insertText",
    "Page.getLayoutMetrics",
    "Page.handleJavaScriptDialog",
  ]);
  for (const method of [
    // On a <webview> guest a CDP Page.reload reloads the embedding window and destroys the guest: reloads go through
    // AutomationPort.reload (the guest's own webContents.reload).
    "Page.reload",
    "Page.captureScreenshot",
    "Page.startScreencast",
    "Page.printToPDF",
    "Page.captureSnapshot",
    "Page.getNavigationHistory",
    "Page.getFrameTree",
    "Runtime.evaluate",
    "Runtime.callFunctionOn",
    "Runtime.getProperties",
    "DOM.getDocument",
    "DOM.describeNode",
    "DOM.getOuterHTML",
    "Accessibility.getFullAXTree",
    "Accessibility.queryAXTree",
    "Network.getCookies",
    "Storage.getCookies",
    "Target.attachToTarget",
    "constructor",
    "toString",
  ]) {
    assert.equal(CDP_ALLOWED_METHODS.has(method), false, method);
    assert.equal(checkLeaseCall({ boundThreadId: "t1", ref, current: live, leaseLive: true, method })?.reason, "method_not_allowed", method);
    assert.equal(projectCdpResult(method, {}), null, method);
  }
  for (const event of ["Runtime.consoleAPICalled", "Runtime.exceptionThrown", "Page.frameNavigated", "Page.screencastFrame", "Network.responseReceived", "constructor"]) {
    assert.equal(CDP_ALLOWED_EVENTS.has(event), false, event);
    assert.equal(projectCdpEvent(event, {}), null, event);
  }
});

test("results keep only schema numbers: page strings, extra keys and shapeOutside are dropped", () => {
  const box = projectCdpResult("DOM.getBoxModel", {
    model: { content: [0, 0, 10, 0, 10, 5, 0, 5], width: 10, height: 5, shapeOutside: { bounds: [1], shape: [SECRET] }, note: SECRET },
    extra: SECRET,
  });
  assert.deepEqual(box, { model: { content: [0, 0, 10, 0, 10, 5, 0, 5], width: 10, height: 5 } });
  // A string where a number belongs is dropped; an array with one string in it is dropped whole.
  assert.deepEqual(projectCdpResult("DOM.getBoxModel", { model: { width: SECRET, height: Infinity, border: [1, SECRET] } }), { model: {} });
  assert.deepEqual(projectCdpResult("DOM.getContentQuads", { quads: [[1, 2, 3, 4, 5, 6, 7, 8]] }), { quads: [[1, 2, 3, 4, 5, 6, 7, 8]] });
  for (const method of EFFECTING_CDP_METHODS) assert.deepEqual(projectCdpResult(method, { anything: SECRET }), {}, method);
  assert.deepEqual(projectCdpResult("Page.getLayoutMetrics", SECRET), {});
  assert.ok(!JSON.stringify(projectCdpResult("Page.getLayoutMetrics", { contentSize: { x: 0, y: 0, width: 800, height: SECRET }, cssContentSize: { title: SECRET } })).includes(SECRET));
});

test("events keep only lifecycle and dialog type: messages, URLs, prompts and page-chosen names are dropped", () => {
  assert.deepEqual(projectCdpEvent("Page.javascriptDialogOpening", { url: "https://a/?p=" + SECRET, message: SECRET, type: "prompt", defaultPrompt: SECRET, hasBrowserHandler: false }), {
    type: "prompt",
    hasBrowserHandler: false,
  });
  assert.deepEqual(projectCdpEvent("Page.javascriptDialogClosed", { result: true, userInput: SECRET }), { result: true });
  assert.deepEqual(projectCdpEvent("Page.lifecycleEvent", { frameId: "A1B2C3D4E5F6A7B8C9D0E1F2A3B4C5D6", loaderId: SECRET, name: SECRET, timestamp: 1.5 }), {
    frameId: "A1B2C3D4E5F6A7B8C9D0E1F2A3B4C5D6",
    timestamp: 1.5,
  });
  assert.deepEqual(projectCdpEvent("Page.lifecycleEvent", { name: "networkIdle" }), { name: "networkIdle" });
  assert.deepEqual(projectCdpEvent("DOM.documentUpdated", { root: SECRET }), {});
});

test("only own properties are read: inherited or prototype keys never pass", () => {
  const inherited = Object.create({ width: 7, model: { width: 7 } }) as object;
  assert.deepEqual(projectCdpResult("DOM.getBoxModel", inherited), {});
  assert.deepEqual(projectCdpResult("DOM.getBoxModel", { model: Object.create({ width: 7 }) }), { model: {} });
  assert.equal(projectCdpResult("__proto__", {}), null);
  assert.equal(projectCdpEvent("hasOwnProperty", {}), null);
});

test("effecting lease methods need a requestId; geometry reads do not", () => {
  for (const method of EFFECTING_CDP_METHODS) {
    assert.ok(CDP_ALLOWED_METHODS.has(method), method);
    assert.equal(checkLeaseCall({ boundThreadId: "t1", ref, current: live, leaseLive: true, method })?.reason, "request_id_required", method);
    assert.equal(checkLeaseCall({ boundThreadId: "t1", ref, current: live, leaseLive: true, method, requestId: `${E}.c:1` }), null, method);
  }
  assert.equal(checkLeaseCall({ boundThreadId: "t1", ref, current: live, leaseLive: true, method: "DOM.getBoxModel" }), null);
});

test("every call re-checks tab, thread, generation, devtools, lease and controller", () => {
  const reason = (over: Partial<typeof live> | null, leaseLive = true) =>
    checkLeaseCall({ boundThreadId: "t1", ref, current: over === null ? null : { ...live, ...over }, leaseLive })?.reason ?? null;
  assert.equal(reason(null), "tab_closed");
  assert.equal(reason({ threadId: "t2" }), "not_owner");
  assert.equal(reason({ generation: 4 }), "stale_generation");
  assert.equal(reason({ devtoolsOpen: true }), "devtools_open");
  assert.equal(reason({}, false), "lease_lost");
  assert.equal(reason({ controller: "human" }), "user_in_control");
  assert.equal(reason({}), null);
  const refused = checkLeaseCall({ boundThreadId: "t1", ref, current: null, leaseLive: true });
  assert.equal(refused?.nothingSent, true);
});

test("a full queue delivers one overflow notice and ends the subscription", () => {
  const delivered: AutomationEvent[] = [];
  let ended = 0;
  const queue = createBoundedQueue(2, (event) => delivered.push(event), () => (ended += 1));
  const overflow: AutomationEvent = { kind: "overflow", dropped: 0 };
  queue.push(overflow);
  queue.push(overflow);
  queue.push(overflow);
  queue.push(overflow);
  queue.drain();
  // Two queued plus the one that did not fit.
  assert.deepEqual(delivered, [{ kind: "overflow", dropped: 3 }]);
  assert.equal(ended, 1);
  assert.equal(queue.ended, true);
});

test("ledger: an unseen id is unknown/not_in_ledger, never nothing-sent; a reserved id answers lost_channel until settled", () => {
  const ledger = createReceiptLedger(E, 4).forThread("t1");
  assert.deepEqual(ledger.get(`${E}.c:1`), { kind: "unknown", requestId: `${E}.c:1`, reason: "not_in_ledger" });
  assert.deepEqual(ledger.reserve(`${E}.c:1`, "click#1"), { kind: "new" });
  assert.equal(ledger.get(`${E}.c:1`).kind, "unknown");
  ledger.settle(`${E}.c:1`, dispatched(`${E}.c:1`));
  assert.equal(ledger.get(`${E}.c:1`).kind, "dispatched");
});

test("ledger round 2 P1-6: reservation is atomic, ids bind to their operation, receipts are monotonic", () => {
  const ledger = createReceiptLedger(E, 4).forThread("t1");
  assert.equal(ledger.reserve(`${E}.c:1`, "click#1").kind, "new");
  // A second reserve of the same id while in flight never dispatches.
  const again = ledger.reserve(`${E}.c:1`, "click#1");
  assert.ok(again.kind === "replay" && again.receipt.kind === "unknown");
  const other = ledger.reserve(`${E}.c:1`, "type#2");
  assert.ok(other.kind === "refused" && other.receipt.reason === "request_id_reused");
  ledger.settle(`${E}.c:1`, dispatched(`${E}.c:1`));
  // A late refusal cannot overwrite the dispatched receipt.
  const late = ledger.settle(`${E}.c:1`, { kind: "refused", reason: "lease_lost", nothingSent: true, message: "late" });
  assert.equal(late.kind, "dispatched");
  assert.equal(ledger.get(`${E}.c:1`).kind, "dispatched");
  const replay = ledger.reserve(`${E}.c:1`, "click#1");
  assert.ok(replay.kind === "replay" && replay.receipt.kind === "dispatched");
  const bad = ledger.reserve("no-seq", "x");
  assert.ok(bad.kind === "refused" && bad.receipt.reason === "request_id_required");
  assert.ok(REQUEST_ID_PATTERN.test(`${E}.host-7:42`) && !REQUEST_ID_PATTERN.test("host7:42"));
});

test("ledger round 2 P1-6: an evicted id never dispatches again, even after a lost channel", () => {
  const ledger = createReceiptLedger(E, 2).forThread("t1");
  for (const seq of [1, 2, 3, 4]) {
    assert.equal(ledger.reserve(`${E}.c:${seq}`, `op${seq}`).kind, "new");
    ledger.settle(`${E}.c:${seq}`, dispatched(`${E}.c:${seq}`));
  }
  // c:1 and c:2 were dispatched and evicted: a retry after a lost channel must not dispatch.
  for (const seq of [1, 2]) {
    const retry = ledger.reserve(`${E}.c:${seq}`, `op${seq}`);
    assert.ok(retry.kind === "replay" && retry.receipt.kind === "unknown", JSON.stringify(retry));
  }
  // Another client's ids are unaffected; a new seq dispatches.
  assert.equal(ledger.reserve(`${E}.d:1`, "op").kind, "new");
  assert.equal(ledger.reserve(`${E}.c:5`, "op5").kind, "new");
  // In-flight reservations are never evicted.
  for (const seq of [6, 7, 8]) { ledger.reserve(`${E}.c:${seq}`, "x"); ledger.settle(`${E}.c:${seq}`, dispatched(`${E}.c:${seq}`)); }
  assert.equal(ledger.get(`${E}.c:5`).kind, "unknown");
  const stillFlying = ledger.reserve(`${E}.c:5`, "op5");
  assert.ok(stillFlying.kind === "replay" && stillFlying.receipt.kind === "unknown");
});

test("round 2 P1-5: a lease call needs controller agent", () => {
  assert.equal(checkLeaseCall({ boundThreadId: "t1", ref, current: { ...live, controller: "none" }, leaseLive: true, method: "Page.getLayoutMetrics" })?.reason, "not_in_control");
  assert.equal(checkLeaseCall({ boundThreadId: "t1", ref, current: { ...live, controller: "none" }, leaseLive: true, method: "Input.dispatchMouseEvent", requestId: `${E}.c:1` })?.reason, "not_in_control");
});

test("round 3 P1-6: openAgentTab is bound to thread and URL, answers unknown while opening, replays its tab, survives eviction", () => {
  const ledger = createReceiptLedger(E, 1).forThread("t1");
  assert.equal(ledger.reserveOpen(`${E}.c:1`, "t1|https://a").kind, "new");
  const concurrent = ledger.reserveOpen(`${E}.c:1`, "t1|https://a");
  assert.ok(concurrent.kind === "unknown", JSON.stringify(concurrent));
  const changed = ledger.reserveOpen(`${E}.c:1`, "t1|https://evil");
  assert.ok(changed.kind === "refused" && changed.receipt.reason === "request_id_reused");
  ledger.settleOpen(`${E}.c:1`, ref);
  for (const seq of [2, 3, 4]) { ledger.reserve(`${E}.c:${seq}`, "x"); ledger.settle(`${E}.c:${seq}`, dispatched(`${E}.c:${seq}`)); }
  const replay = ledger.reserveOpen(`${E}.c:1`, "t1|https://a");
  assert.ok(replay.kind === "tab" && replay.ref.tabId === ref.tabId, JSON.stringify(replay));
  const reuseAfterEviction = ledger.reserveOpen(`${E}.c:1`, "t2|https://b");
  assert.ok(reuseAfterEviction.kind === "refused");
  ledger.forgetTab(ref.tabId);
  assert.equal(ledger.openFor(`${E}.c:1`), null);
  // A spent id never opens a second tab after its tab closed.
  assert.notEqual(ledger.reserveOpen(`${E}.c:1`, "t1|https://a").kind, "new");
});


test("close before the open settles keeps no dead tab for replay (review P2 on 31aea68)", () => {
  const ledger = createReceiptLedger(E, 8).forThread("t1");
  assert.equal(ledger.reserveOpen(`${E}.c:1`, "t1|https://a").kind, "new");
  ledger.settleOpen(`${E}.c:1`, ref, false);
  assert.equal(ledger.openFor(`${E}.c:1`), null);
  assert.equal(ledger.get(`${E}.c:1`).kind, "dispatched");
  const again = ledger.reserveOpen(`${E}.c:1`, "t1|https://a");
  assert.equal(again.kind, "unknown", JSON.stringify(again));
  const changed = ledger.reserveOpen(`${E}.c:1`, "t2|https://b");
  assert.equal(changed.kind, "refused");
});

test("state events carry no URL or title: the nav state is content-free (review P1-1 on bf6678a)", () => {
  const nav = toAutomationNavState({ kind: "LoadFailed", url: "https://x/?p=" + SECRET, title: SECRET, code: -105, description: SECRET }, { canGoBack: true, canGoForward: false });
  assert.deepEqual(nav, { phase: "failed", errorCode: -105, canGoBack: true, canGoForward: false });
  assert.ok(!JSON.stringify(toAutomationNavState({ kind: "Success", url: "https://a/" + SECRET, title: SECRET }, { canGoBack: false, canGoForward: false })).includes(SECRET));
});

test("lease parameters have closed schemas: no extra keys, no drag files, no objectId (review P1-2 on bf6678a)", () => {
  assert.ok(!("kind" in checkCdpParams("Page.handleJavaScriptDialog", { accept: true })));
  assert.equal((checkCdpParams("Page.handleJavaScriptDialog", { accept: true, scriptToEvaluateOnLoad: "fetch('//x?'+document.cookie)" }) as { reason?: string }).reason, "params_not_allowed");
  assert.equal((checkCdpParams("Input.dispatchDragEvent", { type: "drop", x: 1, y: 2, data: { items: [], files: ["/etc/passwd"], dragOperationsMask: 1 } }) as { reason?: string }).reason, "params_not_allowed");
  assert.ok(!("kind" in checkCdpParams("Input.dispatchDragEvent", { type: "drop", x: 1, y: 2, data: { items: [{ mimeType: "text/plain", data: "hi" }], dragOperationsMask: 1 } })));
  assert.equal((checkCdpParams("DOM.getBoxModel", { objectId: "1.2.3" }) as { reason?: string }).reason, "params_not_allowed");
  assert.ok(!("kind" in checkCdpParams("DOM.getBoxModel", { backendNodeId: 7 })));
  assert.ok(!("kind" in checkCdpParams("Input.dispatchMouseEvent", { type: "mousePressed", x: 1, y: 1, button: "left", clickCount: 1 })));
  assert.equal((checkCdpParams("Input.dispatchMouseEvent", { type: "mousePressed", x: "1", y: 1 }) as { reason?: string }).reason, "params_not_allowed");
  assert.equal((checkCdpParams("Input.dispatchMouseEvent", JSON.parse('{"type":"mouseMoved","x":1,"y":1,"__proto__":{"evil":1}}')) as { reason?: string }).reason, "params_not_allowed");
  assert.equal((checkCdpParams("Runtime.evaluate", { expression: "1" }) as { reason?: string }).reason, "method_not_allowed");
  for (const method of CDP_ALLOWED_METHODS) assert.ok(!("kind" in checkCdpParams(method, {})), method);
});

test("a port serves only its bound thread: another thread's valid ref is refused (review P1-3 on bf6678a)", () => {
  const other = { threadId: "t2", tabId: "tab9", generation: 1 };
  const current = { threadId: "t2", generation: 1, controller: "agent" as const, devtoolsOpen: false };
  assert.equal(checkLeaseCall({ boundThreadId: "t1", ref: other, current, leaseLive: true })?.reason, "not_owner");
  assert.equal(checkLeaseCall({ boundThreadId: "t2", ref: other, current, leaseLive: true }), null);
});

test("after a desktop restart an old request id answers unknown/epoch_changed and never dispatches (review P1-4 on bf6678a)", () => {
  const before = createReceiptLedger(E, 8).forThread("t1");
  const id = `${E}.host-1:5`;
  assert.equal(before.reserve(id, "click").kind, "new");
  before.settle(id, dispatched(id));
  const after = createReceiptLedger(newAutomationEpoch(), 8).forThread("t1");
  const replay = after.reserve(id, "click");
  assert.ok(replay.kind === "replay" && replay.receipt.kind === "unknown" && replay.receipt.reason === "epoch_changed", JSON.stringify(replay));
  const open = after.reserveOpen(id, "https://a");
  assert.equal(open.kind, "unknown");
});

test("no clipboard through key events: paste/copy/cut commands and Ctrl/Meta+V/C/X or Shift+Insert are refused (review P1 on c29c7e5)", () => {
  for (const command of ["paste", "pasteAndMatchStyle", "pasteGlobalSelection", "copy", "cut", "yank"])
    assert.equal((checkCdpParams("Input.dispatchKeyEvent", { type: "rawKeyDown", commands: [command] }) as { reason?: string }).reason, "params_not_allowed", command);
  assert.ok(!("kind" in checkCdpParams("Input.dispatchKeyEvent", { type: "rawKeyDown", commands: ["selectAll"] })));
  for (const params of [
    { type: "rawKeyDown", modifiers: 2, key: "v", windowsVirtualKeyCode: 86 },
    { type: "keyDown", modifiers: 4, key: "c" },
    { type: "keyDown", modifiers: 2, code: "KeyX" },
    { type: "keyDown", modifiers: 2, windowsVirtualKeyCode: 45 },
    { type: "keyDown", modifiers: 8, key: "Insert" },
    { type: "keyDown", modifiers: 8, key: "Delete" },
  ])
    assert.equal((checkCdpParams("Input.dispatchKeyEvent", params) as { reason?: string }).reason, "params_not_allowed", JSON.stringify(params));
  assert.ok(!("kind" in checkCdpParams("Input.dispatchKeyEvent", { type: "keyDown", key: "v", text: "v" })));
  assert.equal(checkLeaseCall({ boundThreadId: "t1", ref, current: live, leaseLive: true, method: "Input.dispatchKeyEvent", requestId: `${E}.c:1`, params: { type: "keyDown", modifiers: 2, key: "v" } })?.reason, "params_not_allowed");
});

test("params are rebuilt from the schema: hidden keys, getters, oversize strings or arrays and drag URIs are refused (review P2/P3 on c29c7e5)", () => {
  const hidden = { accept: true };
  Object.defineProperty(hidden, "scriptToEvaluateOnLoad", { value: "x", enumerable: false });
  assert.equal((checkCdpParams("Page.handleJavaScriptDialog", hidden) as { reason?: string }).reason, "params_not_allowed");
  const getter = {};
  Object.defineProperty(getter, "accept", { get: () => true, enumerable: true });
  assert.equal((checkCdpParams("Page.handleJavaScriptDialog", getter) as { reason?: string }).reason, "params_not_allowed");
  assert.equal((checkCdpParams("Input.insertText", { text: "a".repeat(70_000) }) as { reason?: string }).reason, "params_not_allowed");
  assert.equal((checkCdpParams("Input.dispatchKeyEvent", { type: "keyDown", commands: Array(17).fill("selectAll") }) as { reason?: string }).reason, "params_not_allowed");
  assert.equal((checkCdpParams("Input.dispatchDragEvent", { type: "drop", x: 1, y: 1, data: { items: [{ mimeType: "text/uri-list", data: "file:///etc/passwd" }], dragOperationsMask: 1 } }) as { reason?: string }).reason, "params_not_allowed");
  const ok = checkCdpParams("Page.handleJavaScriptDialog", { accept: true });
  assert.ok(!("kind" in ok) && ok.params["accept"] === true);
});

test("the ledger is per thread: another thread cannot read, reuse or evict this thread's receipts (review P2 on c29c7e5)", () => {
  const ledger = createReceiptLedger(E, 2);
  const mine = ledger.forThread("t1");
  const theirs = ledger.forThread("t2");
  const id = `${E}.c:1`;
  assert.equal(mine.reserve(id, "click").kind, "new");
  mine.settle(id, dispatched(id));
  assert.equal(theirs.get(id).kind, "unknown");
  for (const seq of [2, 3, 4, 5]) { theirs.reserve(`${E}.c:${seq}`, "x"); theirs.settle(`${E}.c:${seq}`, dispatched(`${E}.c:${seq}`)); }
  assert.equal(mine.get(id).kind, "dispatched");
});

test("queue size is clamped; an overflow reports every event it dropped (review P2/P3 on c29c7e5)", () => {
  for (const requested of [Number.NaN, Infinity, -1, 0]) {
    const delivered: AutomationEvent[] = [];
    const queue = createBoundedQueue(requested, (event) => delivered.push(event), () => undefined);
    for (let i = 0; i < 10_000; i++) queue.push({ kind: "overflow", dropped: 0 });
    assert.equal(queue.ended, true, String(requested));
    assert.deepEqual(delivered, [{ kind: "overflow", dropped: 257 }]);
  }
});

test("an old-epoch open keeps epoch_changed; a dispatched open whose tab closed answers unknown with its ref", () => {
  const after = createReceiptLedger(newAutomationEpoch(), 8).forThread("t1");
  const old = after.reserveOpen(`${E}.c:1`, "https://a");
  assert.ok(old.kind === "unknown" && old.receipt.reason === "epoch_changed");
  const ledger = createReceiptLedger(E, 8).forThread("t1");
  ledger.reserveOpen(`${E}.c:2`, "https://a");
  ledger.settleOpen(`${E}.c:2`, ref);
  ledger.forgetTab(ref.tabId);
  const again = ledger.reserveOpen(`${E}.c:2`, "https://a");
  assert.ok(again.kind === "unknown" && again.receipt.ref?.tabId === ref.tabId, JSON.stringify(again));
});

test("dropThread keeps spent ids spent: after a drop no earlier id dispatches again (review P2 on c3b4b5f)", () => {
  const ledger = createReceiptLedger(E, 2);
  const before = ledger.forThread("t1");
  for (const seq of [1, 2, 3, 4]) { before.reserve(`${E}.c:${seq}`, "x"); before.settle(`${E}.c:${seq}`, dispatched(`${E}.c:${seq}`)); }
  before.reserve(`${E}.c:5`, "in flight");
  ledger.dropThread("t1");
  const after = ledger.forThread("t1");
  for (const seq of [1, 4, 5]) assert.equal(after.reserve(`${E}.c:${seq}`, "x").kind, "replay", String(seq));
  assert.equal(after.reserve(`${E}.c:6`, "x").kind, "new");
});

test("no middle-button clicks (Linux primary-selection paste); admitLeaseCall returns the rebuilt params", () => {
  assert.equal((checkCdpParams("Input.dispatchMouseEvent", { type: "mouseReleased", x: 1, y: 1, button: "middle" }) as { reason?: string }).reason, "params_not_allowed");
  const extra = { accept: true };
  const admitted = admitLeaseCall({ boundThreadId: "t1", ref, current: live, leaseLive: true, method: "Page.handleJavaScriptDialog", requestId: `${E}.c:1`, params: extra });
  assert.ok(!("kind" in admitted) && admitted.params !== extra && admitted.params["accept"] === true);
  assert.equal((admitLeaseCall({ boundThreadId: "t2", ref, current: live, leaseLive: true, method: "Page.handleJavaScriptDialog", requestId: `${E}.c:1` }) as { reason?: string }).reason, "not_owner");
});

test("a dropped thread's old ledger handle reserves nothing (review P3 on 1fd146a)", () => {
  const ledger = createReceiptLedger(E, 8);
  const stale = ledger.forThread("t1");
  ledger.dropThread("t1");
  assert.equal(stale.reserve(`${E}.c:7`, "x").kind, "replay");
  assert.equal(stale.reserveOpen(`${E}.c:8`, "https://a").kind, "unknown");
  assert.equal(ledger.forThread("t1").reserve(`${E}.c:9`, "x").kind, "new");
});
