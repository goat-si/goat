// Observe, logs, caller deadlines, initial navigation and JS dialog tests for the automation port implementation
// (AutomationPorts.ts) with a fake tab source; the lifecycle and lease tests are in AutomationPorts.test.ts.
import { strict as assert } from "node:assert";
import { test } from "node:test";
import type { DesktopPreviewTabState } from "../previewContracts.ts";
import { createBrowserJavaScriptDialogs } from "../BrowserJavaScriptDialogs.ts";
import { deadlineClock, type AgentTabRef, type AutomationEvent, type CdpLease } from "./AutomationPort.ts";
import { createAutomationPorts, runtimeTabIdFor } from "./AutomationPorts.ts";
import { THREAD, OTHER, state, harness, flush, E, id, openTab, echoPage } from "./testing/automationPorts.test.harness.ts";

test("I3a observe: Chromium snapshots -> masked, delivered observation; field values and cookies never reach the agent", async () => {
  const h = harness();
  const port = h.ports.portFor(THREAD);
  const { ref } = await openTab(h, port);
  h.setSources(echoPage("Zq8Wn4Tr6"));
  const observation = await port.observe(ref);
  assert.ok(!("kind" in observation), JSON.stringify(observation));
  assert.equal(observation.title, "Login");
  assert.deepEqual(observation.delivery, { recipient: THREAD, seq: 1, historyReset: true });
  assert.ok(observation.elements.some((each) => each.role === "heading" && each.name === "Sign in"));
  assert.ok(observation.elements.some((each) => each.omitted === "sensitive" && each.field?.kind === "password"));
  const json = JSON.stringify(observation);
  assert.ok(!json.includes("Zq8Wn4Tr6") && !json.includes("s3ssionCookieValue42"), json);
  // Limits only lower.
  const capped = await port.observe(ref, { limits: { maxElements: 1, maxTextChars: 10_000_000 } });
  assert.ok(!("kind" in capped) && capped.elements.length === 1 && capped.limits.maxTextChars === 100_000);
  // Another thread's port is refused; DevTools refuses.
  const other = h.ports.portFor(OTHER);
  assert.equal(((await other.observe(ref)) as { reason?: string }).reason, "not_owner");
  h.setDevtools(true);
  assert.equal(((await port.observe(ref)) as { reason?: string }).reason, "devtools_open");
});

test("owner reports omit learned secrets without consuming agent delivery history", async () => {
  const h = harness();
  const port = h.ports.portFor(THREAD);
  const privateEvents: AutomationEvent[] = [];
  const ordinaryEvents: AutomationEvent[] = [];
  port.subscribe((event) => privateEvents.push(event));
  port.subscribe((event) => ordinaryEvents.push(event));
  const { ref, runtime } = await openTab(h, port);
  h.setSources(echoPage("Zq8Wn4Tr6"));
  const observed = await port.observe(ref);
  assert.ok(!("kind" in observed));
  assert.deepEqual(observed.delivery, { recipient: THREAD, seq: 1, historyReset: true });
  const current = h.tabs.get(runtime) as DesktopPreviewTabState;
  h.set(runtime, { ...current, navStatus: { kind: "Loading", url: "https://example.test/", title: "Zq8Wn4Tr6" } });
  await flush();
  assert.ok(!JSON.stringify(privateEvents.at(-1)).includes("Zq8Wn4Tr6"));
  assert.ok(!JSON.stringify(ordinaryEvents.at(-1)).includes("https://example.test/"));
});

test("I3b logs: console, exceptions and failed requests, masked and scrubbed, paged by since; collector ends with the tab", async () => {
  const h = harness();
  const port = h.ports.portFor(THREAD);
  const { ref, runtime } = await openTab(h, port);
  await flush();
  h.sent.length = 0;
  h.cdpEvent("Runtime.consoleAPICalled", { type: "log", args: [{ type: "string", value: "hello" }, { type: "number", value: 42 }, { type: "object", description: "Object" }] });
  h.cdpEvent("Runtime.exceptionThrown", { exceptionDetails: { text: "Uncaught", exception: { description: "TypeError: x is undefined" } } });
  h.cdpEvent("Network.requestWillBeSent", { requestId: "r1", request: { url: "https://api.example/v1?token=abc#f", method: "POST" } });
  h.cdpEvent("Network.responseReceived", { requestId: "r1", response: { status: 500 } });
  h.cdpEvent("Network.requestWillBeSent", { requestId: "r2", request: { url: "https://cdn.example/a.js", method: "GET" } });
  h.cdpEvent("Network.loadingFailed", { requestId: "r2", errorText: "net::ERR_BLOCKED" });
  h.cdpEvent("Runtime.consoleAPICalled", { type: "error", args: [{ type: "string", value: "user typed Zq8Wn4Tr6Yp" }] });
  // The thread's delivery session knows the typed secret (observe() remembered it).
  h.setSources(echoPage("Zq8Wn4Tr6Yp"));
  await port.observe(ref);
  const logs = await port.logs(ref, 0);
  assert.ok(!("kind" in logs), JSON.stringify(logs));
  assert.deepEqual(logs.entries.map((entry) => entry.kind), ["console.log", "exception", "network_failed", "network_failed", "console.error"]);
  assert.equal(logs.entries[0]?.text, "hello 42 Object");
  assert.deepEqual(logs.entries[2]?.network, { method: "POST", status: 500, url: "https://api.example/v1?token=" });
  assert.ok(!JSON.stringify(logs).includes("Zq8Wn4Tr6Yp"));
  assert.equal(logs.delivery.recipient, THREAD);
  const later = await port.logs(ref, logs.next);
  assert.ok(!("kind" in later) && later.entries.length === 0);
  h.remove(runtime);
  await flush();
  assert.equal(h.listenerCount(), 0);
});

test("console events stay off until logs() asks, the replay keeps its times, and a reattach adds nothing twice", async () => {
  const h = harness(undefined, undefined, { now: () => 5_000 });
  const port = h.ports.portFor(THREAD);
  const { ref, runtime } = await openTab(h, port);
  await flush();
  const enables = () => h.sent.filter(([, method]) => method === "Runtime.enable").length;
  assert.ok(h.sent.some(([, method]) => method === "Network.enable"), "the network record runs from attach");
  assert.equal(enables(), 0);
  const early = { type: "log", timestamp: 1_000.25, args: [{ type: "string", value: "early" }] };
  // Chromium replays the document's stored messages while it handles Runtime.enable.
  h.setOnSend((method) => { if (method === "Runtime.enable") h.cdpEvent("Runtime.consoleAPICalled", early); });
  const first = await port.logs(ref, 0);
  assert.ok(!("kind" in first));
  assert.deepEqual(first.entries.map((entry) => [entry.text, entry.timestamp]), [["early", 1_001]]);
  await port.logs(ref, 0);
  assert.equal(enables(), 1, "one enable per debugger session");
  h.detach();
  h.set(runtime, { ...(h.tabs.get(runtime) as DesktopPreviewTabState), canGoBack: true });
  await flush();
  assert.equal(enables(), 2, "a console that was read keeps recording after a reattach");
  h.cdpEvent("Runtime.exceptionThrown", { timestamp: 2_000, exceptionDetails: { text: "late" } });
  const again = await port.logs(ref, 0);
  assert.ok(!("kind" in again));
  assert.deepEqual(again.entries.map((entry) => entry.text), ["early", "late"]);
});

test("logs() answers without the console when the page does not answer Runtime.enable", async (t) => {
  const h = harness();
  const port = h.ports.portFor(THREAD);
  const { ref } = await openTab(h, port);
  await flush();
  h.cdpEvent("Network.requestWillBeSent", { requestId: "r1", request: { url: "https://api.example/v1", method: "GET" } });
  h.cdpEvent("Network.loadingFailed", { requestId: "r1", errorText: "net::ERR_FAILED" });
  h.setOnSend((method) => (method === "Runtime.enable" ? new Promise(() => undefined) : undefined));
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const pending = port.logs(ref, 0);
  await flush();
  t.mock.timers.tick(2_000);
  const logs = await pending;
  assert.ok(!("kind" in logs));
  assert.deepEqual(logs.entries.map((entry) => entry.kind), ["network_failed"]);
});

test("localStorage import and virtual paste run no script on a fenced page or before a pending read-back", async () => {
  const h = harness();
  const port = h.ports.portFor(THREAD);
  const { ref, runtime } = await openTab(h, port);
  const writes = [
    () => port.importLocalStorage?.(ref, { expectedOrigin: "https://example.test", entries: [{ key: "k", value: "v" }] }),
    () => port.pasteVirtualClipboard?.(ref, { text: "hello" }),
  ];
  const evaluations = () => h.sent.filter(([, method]) => method === "Runtime.evaluate").length;
  const expectRefused = async (reason: string) => {
    const before = evaluations();
    for (const write of writes) assert.equal(((await write()) as { reason?: string } | undefined)?.reason, reason);
    assert.equal(evaluations(), before, "nothing reached the page");
  };
  h.setSendResult({ result: { value: { dispatched: true, handledByPage: true, insertedFallback: false, targetTag: "input", inShadowDom: false } } });
  assert.deepEqual(await writes[1]?.(), { dispatched: true, handledByPage: true, insertedFallback: false, targetTag: "input", inShadowDom: false });

  // An effect with an unknown outcome must be read back before any other write.
  h.setNavigateFails(true);
  assert.equal((await port.navigate(id(90), ref, "https://example.test/")).kind, "unknown");
  await expectRefused("unavailable");
  h.setNavigateFails(false);
  h.setSources(echoPage("Zq8Wn4Tr6"));
  assert.ok(!("kind" in (await port.observe(ref))));

  // A person's hold refuses as before.
  h.set(runtime, { ...(h.tabs.get(runtime) as DesktopPreviewTabState), controller: "human" });
  await flush();
  await expectRefused("user_in_control");
});

test("I3b: page strings are cut at insertion; oversized request URLs are not kept (review P1 on a2706b1)", async () => {
  const h = harness();
  const port = h.ports.portFor(THREAD);
  const { ref } = await openTab(h, port);
  await flush();
  h.cdpEvent("Runtime.consoleAPICalled", { type: "log", args: Array.from({ length: 16 }, () => ({ type: "string", value: "y".repeat(1_000_000) })) });
  h.cdpEvent("Network.requestWillBeSent", { requestId: "big", request: { url: "data:text/plain," + "z".repeat(1_000_000), method: "GET" } });
  h.cdpEvent("Network.loadingFailed", { requestId: "big", errorText: "x" });
  const logs = await port.logs(ref, 0);
  assert.ok(!("kind" in logs));
  assert.equal(logs.entries.length, 1);
  assert.ok(JSON.stringify(logs).length < 20_000);
});

test("I3b: a guest replaced during a pending start attaches nothing to the old guest; detach then restart keeps entries; DevTools is devtools_open", async () => {
  const h = harness();
  const port = h.ports.portFor(THREAD);
  const { ref, runtime } = await openTab(h, port);
  await flush();
  h.cdpEvent("Runtime.consoleAPICalled", { type: "log", args: [{ type: "string", value: "before detach" }] });
  // The debugger detaches (DevTools): the collector stops; the next state event restarts it and keeps the entries.
  h.detach();
  assert.equal(h.listenerCount(), 0);
  h.set(runtime, { ...(h.tabs.get(runtime) as DesktopPreviewTabState), canGoBack: true });
  await flush();
  assert.equal(h.listenerCount(), 2);
  h.cdpEvent("Runtime.consoleAPICalled", { type: "log", args: [{ type: "string", value: "after reattach" }] });
  const logs = await port.logs(ref, 0);
  assert.ok(!("kind" in logs));
  assert.deepEqual(logs.entries.map((entry) => entry.text), ["before detach", "after reattach"]);
  // A replaced guest: one collector for the new guest only.
  h.set(runtime, { ...(h.tabs.get(runtime) as DesktopPreviewTabState), webContentsId: 77 });
  await flush();
  assert.equal(h.listenerCount(), 2);
  const fresh = await port.logs({ ...ref, generation: 2 }, 0);
  assert.ok(!("kind" in fresh) && fresh.entries.length === 0);
  h.detach();
  h.setDevtools(true);
  assert.equal(((await port.logs({ ...ref, generation: 2 }, 0)) as { reason?: string }).reason, "devtools_open");
});

test("a caller's deadline: past before or during dispatch, the answer is refused expired and the id stays expired (P3-S)", async () => {
  const h = harness();
  const port = h.ports.portFor(THREAD);
  const opening = port.openAgentTab({ requestId: id(1), url: "https://example.com/" });
  await flush();
  h.attach();
  const ref = (await opening) as AgentTabRef;
  const past = await port.navigate(id(2), ref, "https://example.com/a", { deadlineAt: 0 });
  assert.deepEqual([past.kind, (past as { reason?: string }).reason], ["refused", "expired"]);
  const again = await port.navigate(id(2), ref, "https://example.com/a", { deadlineAt: deadlineClock() + 60_000 });
  assert.equal((again as { reason?: string }).reason, "expired", "a replay of the id with a fresh deadline stays expired");
  h.setNavigateExpires(true);
  const during = await port.navigate(id(3), ref, "https://example.com/b", { deadlineAt: deadlineClock() + 60_000 });
  assert.deepEqual([during.kind, (during as { reason?: string }).reason], ["refused", "expired"]);
  assert.equal(port.receipt(id(3)).kind, "refused");
  assert.deepEqual(h.calls, [], "the page was never told anything");
});

test("every desktop deadline shares deadlineClock; open and close carry it to the renderer (P3-S)", async () => {
  const h = harness();
  const port = h.ports.portFor(THREAD);
  // A deadline on deadlineClock a second ahead: not expired. (A port reading Date.now would see it long past.)
  const soon = deadlineClock() + 1_000;
  const opening = port.openAgentTab({ requestId: id(1), url: "https://example.com/", deadlineAt: soon });
  await flush();
  assert.equal((h.opens.at(-1) as { deadlineAt?: number }).deadlineAt, soon, "the renderer request carries it");
  h.attach();
  const ref = (await opening) as AgentTabRef;
  assert.equal((await port.navigate(id(2), ref, "https://example.com/a", { deadlineAt: soon })).kind, "dispatched");
  assert.equal((await port.closeAgentTab(id(3), ref, { deadlineAt: soon })).kind, "dispatched");
  const late = await port.openAgentTab({ requestId: id(4), url: "https://example.com/", deadlineAt: deadlineClock() - 1 });
  assert.equal((late as { reason?: string }).reason, "expired");
});

test("a renderer request main dropped as past its deadline answers refused expired, not unknown (lane G P3)", async () => {
  const h = harness(1_000);
  const port = h.ports.portFor(THREAD);
  const opening = port.openAgentTab({ requestId: id(1), url: "https://example.com/" });
  await flush();
  h.attach();
  const ref = (await opening) as AgentTabRef;
  h.setRendererLate(true);
  const open = await port.openAgentTab({ requestId: id(2), url: "https://example.com/b", deadlineAt: deadlineClock() + 60_000 });
  assert.deepEqual(open, { kind: "refused", reason: "expired", nothingSent: true, message: "The deadline passed before the browser acted." });
  const again = await port.openAgentTab({ requestId: id(2), url: "https://example.com/b" });
  assert.equal((again as { reason?: string }).reason, "expired", "the settled open answers the same on a repeat");
  const close = await port.closeAgentTab(id(3), ref, { deadlineAt: deadlineClock() + 60_000 });
  assert.deepEqual([close.kind, (close as { reason?: string }).reason], ["refused", "expired"]);
  assert.equal(h.opens.length, 1, "only the first open reached the renderer");
});

test("DF-804: openAgentTab waits for initial navigation commit before settling and bounds persistent loads", async () => {
  const h = harness(1_000, 5_000);
  const port = h.ports.portFor(THREAD);
  let settled = false;
  const opening = port.openAgentTab({ requestId: id(1), url: "https://example.com/app" }).then((res) => {
    settled = true;
    return res;
  });
  await flush();
  const runtime = h.attach(71, { navStatus: { kind: "Loading", url: "https://example.com/app", title: "" } });
  await flush();
  assert.equal(settled, false, "openAgentTab must wait for initial navigation commit while still Loading");

  h.set(runtime, state(runtime, { webContentsId: 71, navStatus: { kind: "Success", url: "https://example.com/app", title: "App" } }));
  const ref = (await opening) as AgentTabRef;
  assert.equal(settled, true);
  assert.deepEqual(ref, { threadId: THREAD, tabId: runtime, generation: 1 });

  // Bounded wait when a page stays Loading past openCommitWaitMs: must still settle with ref, not unknown.
  const slow = harness(5_000, 25);
  const slowPort = slow.ports.portFor(THREAD);
  const slowOpening = slowPort.openAgentTab({ requestId: id(2), url: "https://example.com/slow" });
  await flush();
  const slowRuntime = slow.attach(72, { navStatus: { kind: "Loading", url: "https://example.com/slow", title: "" } });
  const slowRef = (await slowOpening) as AgentTabRef;
  assert.deepEqual(slowRef, { threadId: THREAD, tabId: slowRuntime, generation: 1 });
});

/** Turns a hang into a test failure; the code under test settles long before it would fire. */
function settlesWithin<T>(promise: Promise<T>, ms = 5_000): Promise<T> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const watchdog = new Promise<never>((_, reject) => {
    // discipline-allow: test-fixed-sleep watchdog only turns a hang into a failure; no result is read after it
    timer = setTimeout(() => reject(new Error(`still pending after ${ms} ms`)), ms);
  });
  return Promise.race([promise, watchdog]).finally(() => clearTimeout(timer));
}

/**
 * One agent tab whose guest runs the real JS dialog handler. Like Chromium, the fake debuggee does not answer an
 * Emulation command while a confirm()/prompt() holds the renderer, and Page.handleJavaScriptDialog fails with
 * "No dialog is showing" when nothing is open.
 */
function dialogHarness() {
  const guestId = 41;
  const dialogs = createBrowserJavaScriptDialogs();
  const guestListeners = new Map<string, Array<(...args: unknown[]) => void>>();
  const guest = {
    id: guestId,
    isDestroyed: () => false,
    getURL: () => "https://dialogs.example/",
    on(event: string, listener: (...args: unknown[]) => void) {
      guestListeners.set(event, [...(guestListeners.get(event) ?? []), listener]);
    },
    once(event: string, listener: (...args: unknown[]) => void) {
      guest.on(event, listener);
    },
    off(event: string, listener: (...args: unknown[]) => void) {
      guestListeners.set(event, (guestListeners.get(event) ?? []).filter((fn) => fn !== listener));
    },
    removeAllListeners(event: string) {
      guestListeners.delete(event);
    },
  };
  dialogs.install(guest as unknown as Electron.WebContents);
  const tabs = new Map<string, DesktopPreviewTabState>();
  const listeners = new Set<(id: string, s: DesktopPreviewTabState) => void>();
  const sent: string[] = [];
  const ports = createAutomationPorts({
    epoch: E,
    newTabId: () => "dialogs",
    renderer: {
      open: ({ threadKey, tabId, url }) => {
        const runtime = runtimeTabIdFor(threadKey, tabId) as string;
        const next = state(runtime, { webContentsId: guestId, navStatus: { kind: "Success", url, title: "Dialogs" } });
        tabs.set(runtime, next);
        for (const listener of [...listeners]) listener(runtime, next);
        return true;
      },
      close: () => true,
    },
    tabs: {
      state: (tabId) => tabs.get(tabId) ?? null,
      subscribe: (listener) => (listeners.add(listener), () => listeners.delete(listener)),
      navigate: async () => undefined,
      goBack: async () => undefined,
      goForward: async () => undefined,
      observeSources: async () => echoPage("field-secret") as never,
      cdp: async () => ({
        send: (method: string) => {
          sent.push(method);
          if (method === "Emulation.setFocusEmulationEnabled" && dialogs.hasOpen(guestId)) return new Promise<unknown>(() => undefined);
          if (method === "DOM.getDocument") return Promise.resolve({ root: { nodeId: 1 } });
          if (method === "Page.handleJavaScriptDialog") return Promise.reject(new Error("No dialog is showing"));
          return Promise.resolve({});
        },
        onEvent: () => () => undefined,
        onDetach: () => () => undefined,
        devtoolsOpen: () => false,
      }),
      answerJavaScriptDialog: (_tabId, answer) => dialogs.answer(guestId, answer),
      hasOpenDialog: () => dialogs.hasOpen(guestId),
      waitForDialogOpen: () => dialogs.waitForOpen(guestId),
      observedDialog: () => dialogs.observedDialog(guestId),
    },
  });
  /** The page calls alert()/confirm(); returns the replies the renderer receives. */
  const pageDialog = (dialogType: "alert" | "confirm", messageText: string): Array<[boolean, string]> => {
    const replies: Array<[boolean, string]> = [];
    for (const fn of [...(guestListeners.get("-run-dialog") ?? [])]) {
      fn({ dialogType, messageText, defaultPromptText: "" }, (ok: boolean, text: string) => replies.push([ok, text]));
    }
    return replies;
  };
  return { ports, dialogs, guestId, sent, pageDialog };
}

test("a lease taken while confirm() is paused settles without focus emulation and still answers the dialog", async () => {
  const d = dialogHarness();
  const port = d.ports.portFor(THREAD);
  const ref = (await port.openAgentTab({ requestId: id(1), url: "https://dialogs.example/" })) as AgentTabRef;
  const replies = d.pageDialog("confirm", "Delete the order?");
  assert.equal(d.dialogs.hasOpen(d.guestId), true);

  const lease = (await settlesWithin(port.cdp(ref))) as CdpLease;
  assert.ok(!("kind" in lease), "the lease is granted while the dialog is open");
  assert.ok(!d.sent.includes("Emulation.setFocusEmulationEnabled"), "no Emulation command is sent into a renderer paused on a dialog");
  const answered = await settlesWithin(lease.send("Page.handleJavaScriptDialog", { accept: true }, id(2)));
  assert.ok(!("kind" in answered));
  assert.equal(answered.receipt?.kind, "dispatched");
  assert.deepEqual(replies, [[true, ""]], "the paused confirm() receives the answer");
  assert.equal(d.dialogs.hasOpen(d.guestId), false);
  lease.end();
});

test("an auto-accepted alert is not reported as pending; dialog() then says that none is open and a later confirm still answers", async () => {
  const d = dialogHarness();
  const port = d.ports.portFor(THREAD);
  const ref = (await port.openAgentTab({ requestId: id(1), url: "https://dialogs.example/" })) as AgentTabRef;
  assert.deepEqual(d.pageDialog("alert", "Saved"), [[true, ""]], "agent tabs accept alert() at once");

  assert.equal(await port.pendingDialog?.(ref), null);
  const afterAlert = await port.observe(ref);
  assert.ok(!("kind" in afterAlert));
  assert.equal(afterAlert.dialog, undefined, "an alert that was already accepted is not an open dialog");
  const lease = (await settlesWithin(port.cdp(ref))) as CdpLease;
  const nothingOpen = await lease.send("Page.handleJavaScriptDialog", { accept: true }, id(2));
  assert.equal("kind" in nothingOpen ? nothingOpen.reason : nothingOpen.receipt?.kind, "no_open_dialog");
  lease.end();

  const replies = d.pageDialog("confirm", "Leave the page?");
  const whileOpen = await port.observe(ref);
  assert.ok(!("kind" in whileOpen));
  assert.equal(whileOpen.dialog?.type, "confirm");
  const confirmLease = (await settlesWithin(port.cdp(ref))) as CdpLease;
  const dismissed = await settlesWithin(confirmLease.send("Page.handleJavaScriptDialog", { accept: false }, id(3)));
  assert.equal("kind" in dismissed ? dismissed.reason : dismissed.receipt?.kind, "dispatched");
  assert.deepEqual(replies, [[false, ""]]);
  confirmLease.end();
  const afterConfirm = await port.observe(ref);
  assert.ok(!("kind" in afterConfirm));
  assert.equal(afterConfirm.dialog, undefined, "the answered confirm and the earlier alert are both gone");
});
