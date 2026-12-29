// Lifecycle tests for the automation port implementation (AutomationPorts.ts, slice I1) with a fake tab source.
import { strict as assert } from "node:assert";
import { test, type TestContext } from "node:test";
import type { DesktopPreviewTabState } from "../previewContracts.ts";
import { hasCompleteMetadataSources, readObservationCookies } from "./ObservationMetadata.ts";
import { eventFrame } from "../../screen/ScreenRelay.ts";
import type { AgentTabRef, AutomationEvent, CdpLease } from "./AutomationPort.ts";
import { createAutomationPorts, MAX_AGENT_TABS_PER_THREAD, runtimeTabIdFor, type AutomationTabSource } from "./AutomationPorts.ts";
import { THREAD, OTHER, state, harness, flush, id, openTab, echoPage, readyCdpStub } from "./testing/automationPorts.test.harness.ts";

/** The shared harness, its ports destroyed after the test, also when the test fails. */
function harnessFor(t: TestContext, ...args: Parameters<typeof harness>) {
  const h = harness(...args);
  t.after(() => h.ports.destroy());
  return h;
}

async function subscribedTab(t: TestContext) {
  const h = harnessFor(t);
  const port = h.ports.portFor(THREAD);
  const events: AutomationEvent[] = [];
  port.subscribe((event) => events.push(event));
  return { h, port, events, ...await openTab(h, port) };
}

test("relay owner frames never contain page metadata for any source or controller", async (t) => {
  const h = harnessFor(t);
  const events: AutomationEvent[] = [];
  const port = h.ports.portFor(THREAD);
  port.subscribe((event) => events.push(event));
  const secret = "s3ssionCookieValue42";
  const page = echoPage(secret);
  h.setSources(page);
  const opening = port.openAgentTab({ requestId: id(1), url: "https://example.com/" });
  await flush();
  const runtime = h.attach(7, { navStatus: { kind: "Success", url: `https://example.com/${secret}`, title: secret } });
  await opening;
  await flush();
  assert.ok(events.some((event) => event.kind === "state" && event.controller === "agent"));
  assert.ok(!JSON.stringify(events).includes(secret));

  for (const [title, source] of [
    ["cookie", { ...page, cookies: [], cookiesComplete: false }],
    ["child", { ...page, frameTree: { ...page.frameTree, childFrames: [{ frame: { id: "child", url: "https://other.test/" } }] } }],
    ["incomplete", { ...page, metadataSourcesComplete: false }],
    ["unavailable", "unavailable"],
    ["throws", null],
  ] as const) {
    const start = events.length;
    h.setSources(source);
    h.setSourcesThrow(title === "throws");
    h.set(runtime, { ...h.tabs.get(runtime)!, navStatus: { kind: "Loading", url: `https://example.com/${title}`, title } });
    await flush();
    assert.ok(events.slice(start).some((event) => event.kind === "state" && event.controller === "agent"), title);
  }
  h.set(runtime, { ...h.tabs.get(runtime)!, controller: "human" });
  await flush();
  assert.ok(events.some((event) => event.kind === "state" && event.controller === "human"));
  assert.ok(events.every((event) => !("title" in event) && !("url" in event)));
  const unknown = { kind: "state", ref: { threadId: THREAD, tabId: runtime, generation: 1 }, surfaceGeneration: 1, controller: "unknown", nav: { phase: "idle", canGoBack: false, canGoForward: false } } as unknown as AutomationEvent;
  const frames = [...events, unknown].map((event) => eventFrame(THREAD, event)).filter((frame) => frame?.type === "screen_tab_event" && frame.kind === "state");
  assert.ok(frames.filter((frame) => frame?.controller === "agent").length >= 3, "successful, failed-cookie, and cross-origin states must each emit an owner");
  assert.ok(frames.some((frame) => frame?.controller === "human"));
  assert.ok(frames.some((frame) => frame?.controller === "unknown"));
  assert.ok(frames.every((frame) => !("title" in frame!) && !("url" in frame!)), "owner relay frames must never contain title or URL");
  assert.equal(h.sourcesReads(), 0, "owner reports do not collect page content");
});

test("failed cookie reads and incomplete metadata sources are flagged", async () => {
  const cookies = await readObservationCookies(async () => { throw new Error("cookie read failed"); }, "https://example.com/");
  assert.deepEqual(cookies, { cookies: [], cookiesComplete: false });
  assert.deepEqual(await readObservationCookies(async () => ({ cookies: [{ name: "sid", value: "safe" }] }), "https://example.com/"), { cookies: [{ name: "sid", value: "safe" }], cookiesComplete: true });
  const page = echoPage("different-field-secret");
  const metrics = { metrics: [{ name: "Nodes", value: 3 }] };
  assert.equal(hasCompleteMetadataSources(page.snapshot, { nodes: page.ax }, { frameTree: page.frameTree }, metrics), true);
  assert.equal(hasCompleteMetadataSources(page.snapshot, {}, { frameTree: page.frameTree }, metrics), false);
  assert.equal(hasCompleteMetadataSources(page.snapshot, { nodes: page.ax }, { frameTree: page.frameTree }, {}), false);
  assert.equal(hasCompleteMetadataSources({ strings: [], documents: [] }, { nodes: [] }, { frameTree: page.frameTree }, metrics), false);
});

test("takeover and guest replacement never produce owner metadata", async (t) => {
  for (const mode of ["human", "replacement"] as const) {
    const h = harnessFor(t);
    const events: AutomationEvent[] = [];
    const port = h.ports.portFor(THREAD);
    port.subscribe((event) => events.push(event));
    let release!: (value: unknown) => void;
    h.setSources(new Promise((resolve) => { release = resolve; }));
    const opening = port.openAgentTab({ requestId: id(1), url: "https://example.com/" });
    await flush();
    const runtime = h.attach(7, { navStatus: { kind: "Success", url: "https://example.com/", title: "Example" } });
    await opening;
    const current = h.tabs.get(runtime) as DesktopPreviewTabState;
    h.set(runtime, mode === "human" ? { ...current, controller: "human" } : { ...current, webContentsId: 8 });
    release(echoPage("test-secret-value"));
    await flush();
    const metadata = events.filter((event) => event.kind === "state" && "title" in event);
    assert.equal(metadata.length, 0);
    if (mode === "replacement") assert.ok(events.some((event) => event.kind === "state" && event.ref.generation === 2));
  }
});

test("human takeover is emitted and an idle tab can be claimed again", async (t) => {
  const { h, port, events, runtime, ref } = await subscribedTab(t);
  const current = h.tabs.get(runtime) as DesktopPreviewTabState;
  h.set(runtime, { ...current, controller: "human" });
  await flush();
  const takeover = events.at(-1);
  assert.ok(takeover?.kind === "state");
  assert.equal(takeover.controller, "human");
  assert.equal((await port.claimTab(id(2), ref)).receipt.kind, "refused");
  h.set(runtime, { ...current, controller: "none" });
  await flush();
  const idle = events.at(-1);
  assert.ok(idle?.kind === "state");
  assert.equal(idle.controller, "human");
  assert.equal((await port.claimTab(id(3), ref)).claimed, true);
  await flush();
  const reclaimed = events.at(-1);
  assert.ok(reclaimed?.kind === "state");
  assert.equal(reclaimed.controller, "agent");
});

test("claiming an already agent-controlled tab emits its owner again", async (t) => {
  const { port, events, ref } = await subscribedTab(t);
  await flush();
  events.length = 0;
  assert.equal((await port.claimTab(id(2), ref)).claimed, true);
  await flush();
  assert.ok(events.some((event) => event.kind === "state" && event.controller === "agent"));
  events.length = 0;
  assert.equal((await port.claimTab(id(2), ref)).claimed, true);
  await flush();
  assert.ok(events.some((event) => event.kind === "state" && event.controller === "agent"), "a replay refreshes the host too");
});

test("reports human ownership once per input episode, including after idle", async (t) => {
  const { h, port, events, runtime, ref } = await subscribedTab(t);
  await flush();
  events.length = 0;
  const current = h.tabs.get(runtime) as DesktopPreviewTabState;
  h.set(runtime, { ...current, controller: "human" });
  h.set(runtime, { ...current, controller: "human", zoomFactor: 1.1 });
  h.set(runtime, { ...current, controller: "none" });
  h.set(runtime, { ...current, controller: "human" });
  h.set(runtime, { ...current, controller: "human", zoomFactor: 1.2 });
  await flush();
  const reports = events.filter((event) => event.kind === "state" && event.controller === "human" && (event as { ownerReport?: boolean }).ownerReport !== false);
  assert.equal(reports.length, 2, "one human report per episode");
  h.set(runtime, { ...current, controller: "none" });
  assert.equal((await port.claimTab(id(2), ref)).claimed, true);
  h.set(runtime, { ...current, controller: "human" });
  await flush();
  assert.equal(events.filter((event) => event.kind === "state" && event.controller === "human" && (event as { ownerReport?: boolean }).ownerReport !== false).length, 3, "a claim starts a new episode");
});

test("a replaced guest still reports its sticky human owner", async (t) => {
  const { h, events, runtime } = await subscribedTab(t);
  const current = h.tabs.get(runtime) as DesktopPreviewTabState;
  h.set(runtime, { ...current, controller: "human" });
  h.set(runtime, { ...current, controller: "human", webContentsId: 8 });
  await flush();
  const replaced = events.findLast((event) => event.kind === "state" && event.reset === "guest_replaced");
  assert.ok(replaced?.kind === "state");
  assert.equal(replaced.controller, "human");
  assert.notEqual(replaced.ownerReport, false);
});

test("a human takeover during claim settlement produces one human report", async (t) => {
  const { h, port, events, runtime, ref } = await subscribedTab(t);
  await flush();
  events.length = 0;
  const claim = port.claimTab(id(2), ref);
  h.set(runtime, { ...(h.tabs.get(runtime) as DesktopPreviewTabState), controller: "human" });
  await claim;
  await flush();
  assert.equal(events.filter((event) => event.kind === "state" && event.controller === "human" && event.ownerReport !== false).length, 1);
});

test("openAgentTab asks the renderer, settles when the guest attaches, replays the same tab, refuses another URL", async (t) => {
  const h = harnessFor(t);
  const port = h.ports.portFor(THREAD);
  const opening = port.openAgentTab({ requestId: id(1), url: "https://example.com/" });
  await flush();
  assert.deepEqual(h.opens, [{ threadKey: THREAD, tabId: "tab1", url: "https://example.com/" }]);
  const runtime = h.attach();
  const ref = (await opening) as AgentTabRef;
  assert.deepEqual(ref, { threadId: THREAD, tabId: runtime, generation: 1 });
  assert.deepEqual(await port.openAgentTab({ requestId: id(1), url: "https://example.com/" }), ref);
  assert.equal(h.opens.length, 1);
  assert.equal(((await port.openAgentTab({ requestId: id(1), url: "https://evil.example/" })) as { reason?: string }).reason, "request_id_reused");
  assert.equal(((await port.openAgentTab({ requestId: id(2), url: "javascript:alert(1)" })) as { reason?: string }).reason, "params_not_allowed");
});

test("state events go only to the thread's subscribers; an old port's dispose never ends a newer port's subscription", async (t) => {
  const h = harnessFor(t);
  const old = h.ports.portFor(THREAD);
  const fresh = h.ports.portFor(THREAD);
  const other = h.ports.portFor(OTHER);
  const seen: Record<string, AutomationEvent[]> = { old: [], fresh: [], other: [] };
  old.subscribe((event) => seen.old?.push(event));
  fresh.subscribe((event) => seen.fresh?.push(event));
  other.subscribe((event) => seen.other?.push(event));
  old.dispose();
  const opening = fresh.openAgentTab({ requestId: id(1), url: "https://example.com/" });
  await flush();
  const runtime = h.attach(7, { navStatus: { kind: "Loading", url: "https://example.com/", title: "" } });
  h.set(runtime, { ...(h.tabs.get(runtime) as DesktopPreviewTabState), navStatus: { kind: "Success", url: "https://example.com/", title: "Example" } });
  await opening;
  await flush();
  assert.equal(seen.old?.length, 0);
  assert.equal(seen.other?.length, 0);
  const first = seen.fresh?.[0];
  assert.ok(first?.kind === "state" && first.reset === "opened" && first.nav.phase === "loading");
  assert.ok(!JSON.stringify(seen.fresh).includes("example.com"), "no URL in state events");
  assert.equal(((await old.navigate(id(9), first.ref, "https://a.example/")) as { reason?: string }).reason, "disconnected");
});

test("navigate and history: receipts, no second dispatch on replay, no_history_entry, other thread not_owner", async (t) => {
  const h = harnessFor(t);
  const port = h.ports.portFor(THREAD);
  const { runtime, ref } = await openTab(h, port);
  const receipt = await port.navigate(id(2), ref, "https://example.com/next");
  assert.equal(receipt.kind, "dispatched");
  assert.equal((await port.navigate(id(2), ref, "https://example.com/next")).kind, "dispatched");
  assert.deepEqual(h.calls, [`navigate ${runtime} https://example.com/next`]);
  assert.equal(((await port.history(id(3), ref, "back")) as { reason?: string }).reason, "no_history_entry");
  h.set(runtime, { ...(h.tabs.get(runtime) as DesktopPreviewTabState), canGoBack: true });
  assert.equal((await port.history(id(4), ref, "back")).kind, "dispatched");
  assert.equal(h.calls.at(-1), `back ${runtime}`);
  const other = h.ports.portFor(OTHER);
  assert.equal(((await other.navigate(id(5), ref, "https://x.example/")) as { reason?: string }).reason, "not_owner");
  assert.equal(port.receipt(id(2)).kind, "dispatched");
  assert.equal(other.receipt(id(2)).kind, "unknown");
});

test("close: the renderer closes the surface, the closed event arrives, later calls answer tab_closed", async (t) => {
  const { port, events, ref, h } = await subscribedTab(t);
  assert.equal((await port.closeAgentTab(id(2), ref)).kind, "dispatched");
  await flush();
  assert.ok(events.some((event) => event.kind === "state" && event.reset === "closed"));
  assert.equal(((await port.navigate(id(3), ref, "https://example.com/")) as { reason?: string }).reason, "tab_closed");
  // A replay of the spent open does not open a second tab.
  assert.equal((await port.openAgentTab({ requestId: id(1), url: "https://example.com/" }) as { kind?: string }).kind, "unknown");
  assert.equal(h.opens.length, 1);
});

test("a replaced guest bumps the generation: old refs are stale", async (t) => {
  const h = harnessFor(t);
  const port = h.ports.portFor(THREAD);
  const { runtime, ref } = await openTab(h, port);
  h.set(runtime, { ...(h.tabs.get(runtime) as DesktopPreviewTabState), webContentsId: 8 });
  assert.equal(((await port.navigate(id(2), ref, "https://example.com/")) as { reason?: string }).reason, "stale_generation");
  assert.equal((await port.navigate(id(3), { ...ref, generation: 2 }, "https://example.com/")).kind, "dispatched");
});

test("an open created but not attached in time answers unknown, settles later, and never opens twice", async (t) => {
  // The renderer creates the desktop tab inside its open (onOpen), so it exists before the 200 ms deadline whatever the
  // load; its guest has not attached yet (review P3 on 1058fc1).
  const h = harnessFor(t, 200, 5_000, {
    onOpen: (request) => {
      const created = runtimeTabIdFor(request.threadKey, request.tabId) as string;
      h.set(created, state(created));
    },
  });
  const port = h.ports.portFor(THREAD);
  const opening = port.openAgentTab({ requestId: id(1), url: "https://example.com/" });
  const first = await opening;
  assert.ok("kind" in first && first.kind === "unknown" && first.reason === "lost_channel");
  assert.equal(((await port.openAgentTab({ requestId: id(1), url: "https://example.com/" })) as { kind?: string }).kind, "unknown");
  const runtime = h.attach();
  await flush();
  const replay = await port.openAgentTab({ requestId: id(1), url: "https://example.com/" });
  assert.ok(!("kind" in replay) && replay.tabId === runtime);
  assert.equal(h.opens.length, 1);
});

test("a tab closed before its guest attaches ends the open (no hang)", async (t) => {
  const h = harnessFor(t);
  const port = h.ports.portFor(THREAD);
  const opening = port.openAgentTab({ requestId: id(1), url: "https://example.com/" });
  await flush();
  const request = h.opens[0] as { threadKey: string; tabId: string };
  const runtime = runtimeTabIdFor(request.threadKey, request.tabId) as string;
  h.set(runtime, state(runtime));
  h.remove(runtime);
  const result = await opening;
  assert.ok("kind" in result && result.kind === "unknown");
});

test("an open the renderer never creates is forgotten at the timeout and never opens later (review P2 on ba281b4)", async (t) => {
  const h = harnessFor(t, 10);
  const port = h.ports.portFor(THREAD);
  const result = await port.openAgentTab({ requestId: id(1), url: "https://example.com/" });
  assert.ok("kind" in result && result.kind === "unknown");
  assert.equal((await port.openAgentTab({ requestId: id(1), url: "https://example.com/" }) as { kind?: string }).kind, "unknown");
  assert.equal(h.opens.length, 1);
  assert.equal(port.receipt(id(1)).kind, "dispatched");
});

test("a throwing subscriber ends its own subscription; others keep receiving", async (t) => {
  const h = harnessFor(t);
  const port = h.ports.portFor(THREAD);
  let calls = 0;
  const good: AutomationEvent[] = [];
  port.subscribe(() => {
    calls += 1;
    throw new Error("boom");
  });
  port.subscribe((event) => good.push(event));
  const { runtime } = await openTab(h, port);
  h.set(runtime, { ...(h.tabs.get(runtime) as DesktopPreviewTabState), canGoBack: true });
  await flush();
  assert.equal(calls, 1);
  assert.equal(good.length, 2);
});

test("agent tabs are capped per thread (tab_limit, nothing opened)", async (t) => {
  // The renderer attaches each tab inside its open (onOpen), so no open waits on its deadline.
  const h = harnessFor(t, 5_000, 5_000, { onOpen: () => void h.attach(100 + h.opens.length) });
  const port = h.ports.portFor(THREAD);
  for (let seq = 1; seq <= MAX_AGENT_TABS_PER_THREAD; seq++) {
    assert.ok(!("kind" in (await port.openAgentTab({ requestId: id(seq), url: "https://example.com/" }))));
  }
  const over = await port.openAgentTab({ requestId: id(99), url: "https://example.com/" });
  assert.equal((over as { reason?: string }).reason, "tab_limit");
  assert.equal(h.opens.length, MAX_AGENT_TABS_PER_THREAD);
  // At the cap, a retry of an earlier open still answers its tab (review P1 on c5db94a); the refused id stays refused.
  const retry = await port.openAgentTab({ requestId: id(MAX_AGENT_TABS_PER_THREAD), url: "https://example.com/" });
  assert.ok(!("kind" in retry), JSON.stringify(retry));
  assert.equal((port.receipt(id(99)) as { reason?: string }).reason, "tab_limit");
  assert.equal(((await port.openAgentTab({ requestId: id(99), url: "https://example.com/" })) as { reason?: string }).reason, "tab_limit");
});

test("destroy disconnects every port and ends waiting opens", async (t) => {
  const h = harnessFor(t);
  const port = h.ports.portFor(THREAD);
  const opening = port.openAgentTab({ requestId: id(1), url: "https://example.com/" });
  await flush();
  h.ports.destroy();
  const result = await opening;
  assert.ok("kind" in result && result.kind === "unknown");
  assert.equal(((await port.openAgentTab({ requestId: id(2), url: "https://example.com/" })) as { reason?: string }).reason, "disconnected");
});

test("I2 lease: geometry reads are projected, effecting sends need ids and go through the ledger once", async (t) => {
  const h = harnessFor(t);
  const port = h.ports.portFor(THREAD);
  const { ref, runtime } = await openTab(h, port);
  const lease = (await port.cdp(ref)) as CdpLease;
  h.setSendResult({ model: { width: 10, height: 5, content: [0, 0, 10, 0, 10, 5, 0, 5], shapeOutside: { secret: "hunter2" } }, extra: "hunter2" });
  const box = await lease.send("DOM.getBoxModel", { backendNodeId: 3 });
  assert.ok(!("kind" in box));
  assert.ok(!JSON.stringify(box).includes("hunter2"));
  h.setSendResult({});
  assert.equal(((await lease.send("Input.dispatchMouseEvent", { type: "mousePressed", x: 1, y: 1 })) as { reason?: string }).reason, "request_id_required");
  const first = await lease.send("Input.dispatchMouseEvent", { type: "mousePressed", x: 1, y: 1, button: "left", clickCount: 1 }, id(2));
  assert.ok(!("kind" in first) && first.receipt?.kind === "dispatched");
  const replay = await lease.send("Input.dispatchMouseEvent", { type: "mousePressed", x: 1, y: 1, button: "left", clickCount: 1 }, id(2));
  assert.ok(!("kind" in replay) && replay.receipt?.kind === "dispatched");
  assert.equal(h.sent.filter(([, method]) => method === "Input.dispatchMouseEvent").length, 1);
  assert.equal(((await lease.send("Runtime.evaluate", { expression: "document.cookie" })) as { reason?: string }).reason, "method_not_allowed");
  assert.equal(((await lease.send("Input.dispatchKeyEvent", { type: "keyDown", modifiers: 2, key: "v" }, id(3))) as { reason?: string }).reason, "params_not_allowed");
  assert.ok(h.sent.every(([tab]) => tab === runtime));
  // A failure after the send began answers unknown.
  h.setSendFails(true);
  const lost = await lease.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: 1, y: 1 }, id(4));
  assert.ok(!("kind" in lost) && lost.receipt?.kind === "unknown");
});

test("I2 lease events: only allowed ones, projected, only to the leasing port", async (t) => {
  const h = harnessFor(t);
  const port = h.ports.portFor(THREAD);
  const other = h.ports.portFor(THREAD);
  const { ref } = await openTab(h, port);
  const mine: AutomationEvent[] = [];
  const theirs: AutomationEvent[] = [];
  port.subscribe((event) => mine.push(event));
  other.subscribe((event) => theirs.push(event));
  await port.cdp(ref);
  h.cdpEvent("Runtime.consoleAPICalled", { args: [{ value: "hunter2" }] });
  h.cdpEvent("Page.javascriptDialogOpening", { type: "prompt", message: "hunter2", url: "https://x/?hunter2" });
  await flush();
  const cdp = mine.filter((event) => event.kind === "cdp");
  assert.equal(cdp.length, 1);
  assert.deepEqual(cdp[0]?.kind === "cdp" ? cdp[0].params : null, { type: "prompt" });
  assert.equal(theirs.filter((event) => event.kind === "cdp").length, 0);
  assert.ok(!JSON.stringify(mine).includes("hunter2"));
});

test("I2 lease ends: debugger detach, replaced guest, dispose; DevTools refuses a new lease", async (t) => {
  const h = harnessFor(t);
  const port = h.ports.portFor(THREAD);
  const { ref, runtime } = await openTab(h, port);
  const events: AutomationEvent[] = [];
  port.subscribe((event) => events.push(event));
  const lease = (await port.cdp(ref)) as CdpLease;
  h.detach();
  await flush();
  assert.ok(events.some((event) => event.kind === "lease_lost" && event.reason === "lease_lost"));
  assert.equal(((await lease.send("Page.getLayoutMetrics", {})) as { reason?: string }).reason, "lease_lost");
  const second = (await port.cdp(ref)) as CdpLease;
  h.set(runtime, { ...(h.tabs.get(runtime) as DesktopPreviewTabState), webContentsId: 99 });
  await flush();
  assert.ok(events.some((event) => event.kind === "lease_lost" && event.leaseId === second.leaseId && event.reason === "stale_generation"));
  const third = (await port.cdp({ ...ref, generation: 2 })) as CdpLease;
  port.dispose();
  assert.equal(((await third.send("Page.getLayoutMetrics", {})) as { reason?: string }).reason, "lease_lost");
  h.setDevtools(true);
  const fresh = h.ports.portFor(THREAD);
  assert.equal(((await fresh.cdp({ ...ref, generation: 2 })) as { reason?: string }).reason, "devtools_open");
});

test("I2 fix-forward: one lease per tab and port, listeners always removed, every end path (review P2/P3 on 6f21f94)", async (t) => {
  const h = harnessFor(t);
  const port = h.ports.portFor(THREAD);
  const { ref, runtime } = await openTab(h, port);
  const events: AutomationEvent[] = [];
  port.subscribe((event) => events.push(event));
  await flush();
  // The tab's log collector holds its own two listeners (I3b); leases are counted on top.
  const base = h.listenerCount();
  const first = (await port.cdp(ref)) as CdpLease;
  for (let i = 0; i < 20; i++) await port.cdp(ref);
  assert.equal(h.listenerCount(), base + 2);
  assert.equal(((await first.send("Page.getLayoutMetrics", {})) as { reason?: string }).reason, "lease_lost");
  // end()
  const byEnd = (await port.cdp(ref)) as CdpLease;
  byEnd.end();
  assert.equal(h.listenerCount(), base);
  // a failed read ends the lease
  const failing = (await port.cdp(ref)) as CdpLease;
  h.setSendFails(true);
  assert.equal(((await failing.send("Page.getLayoutMetrics", {})) as { reason?: string }).reason, "lease_lost");
  h.setSendFails(false);
  assert.equal(h.listenerCount(), base);
  // DevTools opening refuses sends on a live lease
  const devtoolsLease = (await port.cdp(ref)) as CdpLease;
  h.setDevtools(true);
  assert.equal(((await devtoolsLease.send("Page.getLayoutMetrics", {})) as { reason?: string }).reason, "devtools_open");
  h.setDevtools(false);
  devtoolsLease.end();
  // a closed tab
  await port.cdp(ref);
  h.remove(runtime);
  await flush();
  assert.equal(h.listenerCount(), 0);
  assert.ok(events.some((event) => event.kind === "lease_lost" && event.reason === "tab_closed"));
});

test("I2 fix-forward: destroy ends every live lease", async (t) => {
  const h = harnessFor(t);
  const port = h.ports.portFor(THREAD);
  const { ref } = await openTab(h, port);
  await flush();
  await port.cdp(ref);
  assert.equal(h.listenerCount(), 4);
  h.ports.destroy();
  assert.equal(h.listenerCount(), 0);
});

test("B029/B031: immediate_query_selector_after_open_tab_succeeds_without_observe", async (t) => {
  const { createAutomationDomHelpers } = await import("./AutomationDomHelpers.ts");
  let getDocCalls = 0;
  let queryCalls = 0;
  const h = harnessFor(t, 30_000);
  h.setOnSend(async (method) => {
    if (method !== "DOM.getDocument") return {};
    if (++getDocCalls === 1) throw new Error("Document is not available");
    return { root: { nodeId: 1 } };
  });
  const { ref } = await openTab(h, h.ports.portFor(THREAD));
  assert.ok(!("kind" in ref), "openAgentTab must recover after transient DOM.getDocument error");
  assert.ok(getDocCalls >= 2);

  // 2. AutomationDomHelpers.querySelector retries once on transient document-not-ready error, never on syntax error
  let transientAttempts = 0;
  const helpers = createAutomationDomHelpers(async () => ({
    isDestroyed: () => false,
    isDevToolsOpened: () => false,
    send: async (method, params) => {
      if (method === "DOM.getDocument") {
        transientAttempts += 1;
        if (transientAttempts === 1) throw new Error("Cannot find context with specified id");
        return { root: { nodeId: 5 } };
      }
      if (method === "DOM.querySelector") {
        queryCalls += 1;
        if (params?.["selector"] === "[[invalid") throw new Error("DOM.querySelector: '[[invalid' is not a valid selector.");
        return { nodeId: 12 };
      }
      if (method === "DOM.describeNode") return { node: { backendNodeId: 77 } };
      return {};
    },
  }));

  const found = await helpers.querySelector("tab-1", "#submit");
  assert.deepEqual(found, { backendNodeId: 77 });
  assert.equal(transientAttempts, 2);

  queryCalls = 0;
  const badSyntax = await helpers.querySelector("tab-1", "[[invalid");
  assert.equal(badSyntax, "unavailable");
  assert.equal(queryCalls, 1, "invalid CSS selector must not retry");

  // 3. Non-transient non-selector CDP error must NOT retry
  let internalAttempts = 0;
  const strictHelpers = createAutomationDomHelpers(async () => ({
    isDestroyed: () => false,
    isDevToolsOpened: () => false,
    send: async (method) => {
      if (method === "DOM.getDocument") {
        internalAttempts += 1;
        throw new Error("Internal protocol error: invalid state");
      }
      return {};
    },
  }));
  const internalRes = await strictHelpers.querySelector("tab-1", "#submit");
  assert.equal(internalRes, "unavailable");
  assert.equal(internalAttempts, 1, "non-transient non-selector error must not retry");
});

test("B029/B031 review regressions: hung CDP or missing DOM root is bounded and returns unknown lost_channel", async (t) => {
  const { GOAT2_BROWSER_PARTITION } = await import("../previewContracts.ts");
  function readinessPorts(cdp: AutomationTabSource["cdp"], profile?: "failed" | "cancelled") {
    const tabs = new Map<string, DesktopPreviewTabState>();
    const listeners = new Set<(id: string, state: DesktopPreviewTabState) => void>();
    const calls = { open: 0, close: 0, navigate: 0 };
    let attach!: () => void;
    const ports = createAutomationPorts({
      epoch: "0".repeat(32),
      newTabId: () => `tab-${calls.open}`,
      openWaitMs: profile ? 500 : 30_000,
      openCommitWaitMs: profile === "cancelled" ? 500 : profile ? 50 : 60,
      renderer: {
        open({ threadKey, tabId, url }) {
          calls.open++;
          const runtime = runtimeTabIdFor(threadKey, tabId)!;
          attach = () => {
            const next = state(runtime, {
              webContentsId: 950 + calls.open,
              navStatus: { kind: profile === "cancelled" ? "Loading" : "Success", url, title: "" },
            });
            tabs.set(runtime, next);
            for (const listener of listeners) listener(runtime, next);
          };
          if (profile !== "cancelled") queueMicrotask(attach);
          return true;
        },
        close: () => { calls.close++; return true; },
      },
      tabs: {
        state: (key) => tabs.get(key) ?? null,
        subscribe: (listener) => (listeners.add(listener), () => listeners.delete(listener)),
        navigate: async () => { calls.navigate++; },
        goBack: async () => undefined,
        goForward: async () => undefined,
        observeSources: async () => "unavailable",
        ...(profile ? { guestPartition: () => GOAT2_BROWSER_PARTITION, hasPartition: () => true } : {}),
        cdp,
      },
    });
    t.after(() => ports.destroy());
    return { port: ports.portFor(THREAD), calls, attach: () => attach() };
  }

  const missingRoot = async () => ({ ...readyCdpStub(), send: async () => ({ root: undefined }) });
  const cases: Record<string, AutomationTabSource["cdp"]> = {
    hungCdp: () => new Promise<never>(() => undefined),
    hungSend: async () => ({ ...readyCdpStub(), send: () => new Promise<never>(() => undefined) }),
    missingRoot,
    empty: async () => ({ ...readyCdpStub(), send: async () => ({}) }),
    absent: async () => null,
    unavailable: async () => "unavailable",
    devtools: async () => "devtools_open",
  };
  let now = 0;
  const clock = t.mock.method(performance, "now", () => now);
  t.mock.timers.enable({ apis: ["setTimeout"] });
  for (const [name, cdp] of Object.entries(cases)) {
    const { port } = readinessPorts(cdp);
    const opening = port.openAgentTab({ requestId: id(91), url: "https://example.com/" });
    await flush();
    now += 60;
    t.mock.timers.tick(60);
    await flush();
    const res = await Promise.race([opening, Promise.resolve("still pending" as const)]);
    assert.notEqual(res, "still pending", name);
    assert.ok(typeof res === "object" && "kind" in res && res.kind === "unknown" && res.reason === "lost_channel", name);
  }
  t.mock.timers.reset();
  clock.mock.restore();

  const failed = readinessPorts(missingRoot, "failed");
  const request = { requestId: id(95), url: "https://example.com/profile-page", profile: { profileId: "default" } };
  const firstOpen = await failed.port.openAgentTab(request);
  assert.ok("kind" in firstOpen && firstOpen.kind === "unknown" && firstOpen.reason === "lost_channel");
  assert.equal(failed.calls.navigate, 1);
  assert.equal(failed.calls.close, 1);
  const replayOpen = await failed.port.openAgentTab(request);
  assert.ok("kind" in replayOpen && replayOpen.kind === "unknown");
  assert.equal(failed.calls.open, 1);

  const cancelled = readinessPorts(async () => readyCdpStub(), "cancelled");
  const opening = cancelled.port.openAgentTab({ ...request, requestId: id(96), url: "https://example.com/must-not-navigate" });
  await flush();
  cancelled.port.dispose();
  cancelled.attach();
  const cancelledRes = await opening;
  assert.ok("kind" in cancelledRes && cancelledRes.kind === "unknown" && cancelledRes.reason === "lost_channel");
  assert.equal(cancelled.calls.navigate, 0);
  assert.equal(cancelled.calls.close, 1);
});
