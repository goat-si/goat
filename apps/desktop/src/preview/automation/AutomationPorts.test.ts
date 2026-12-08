// Lifecycle tests for the automation port implementation (AutomationPorts.ts, slice I1) with a fake tab source.
import { strict as assert } from "node:assert";
import { test } from "node:test";
import type { DesktopPreviewTabState } from "../previewContracts.ts";
import { createBrowserJavaScriptDialogs } from "../BrowserJavaScriptDialogs.ts";
import { hasCompleteMetadataSources, readObservationCookies } from "../Manager.ts";
import { eventFrame } from "../../screen/ScreenRelay.ts";
import { deadlineClock, DispatchExpiredError, type AgentTabRef, type AutomationEvent, type CdpLease } from "./AutomationPort.ts";
import { createAutomationPorts, MAX_AGENT_TABS_PER_THREAD, runtimeTabIdFor } from "./AutomationPorts.ts";

const THREAD = "env1:thread1";
const OTHER = "env1:thread2";
const state = (tabId: string, over: Partial<DesktopPreviewTabState> = {}): DesktopPreviewTabState =>
  ({
    tabId,
    webContentsId: null,
    navStatus: { kind: "Idle" },
    canGoBack: false,
    canGoForward: false,
    zoomFactor: 1,
    pictureInPicture: false,
    colorScheme: "system",
    audioMuted: false,
    audible: false,
    controller: "none",
    capturing: false,
    updatedAt: "",
    ...over,
  }) as DesktopPreviewTabState;

function harness(openWaitMs = 1000, openCommitWaitMs = 5_000) {
  const tabs = new Map<string, DesktopPreviewTabState>();
  const listeners = new Set<(id: string, s: DesktopPreviewTabState) => void>();
  const calls: string[] = [];
  const opens: Array<{ threadKey: string; tabId: string; url: string }> = [];
  // One fake debugger session per tab: records sends, emits events and detaches on demand.
  const sent: Array<[string, string, Record<string, unknown>]> = [];
  const eventListeners = new Set<(method: string, params: unknown) => void>();
  const detachListeners = new Set<() => void>();
  let devtools = false;
  let sendResult: unknown = {};
  let sendFails = false;
  let sources: unknown = null;
  let sourcesThrow = false;
  let sourcesReads = 0;
  /** The tab source's navigate waits past the caller's deadline (a busy page) and does not act. */
  let navigateExpires = false;
  /** Main drops the renderer request: its deadline passed before it could be sent (Manager.rendererDeadline). */
  let rendererLate = false;
  let next = 0;
  const ports = createAutomationPorts({
    epoch: "0".repeat(32),
    newTabId: () => `tab${++next}`,
    openWaitMs,
    openCommitWaitMs,
    renderer: {
      open: (request) => {
        if (rendererLate) return false;
        opens.push(request);
        return true;
      },
      close: ({ threadKey, tabId }) => {
        if (rendererLate) return false;
        calls.push(`close ${tabId}`);
        remove(runtimeTabIdFor(threadKey, tabId) as string);
      },
    },
    tabs: {
      observeSources: async (id) => { sourcesReads++; if (sourcesThrow) throw new Error("collection failed"); return devtools ? "devtools_open" : tabs.get(id)?.webContentsId ? (sources as never) : null; },
      cdp: async (id) =>
        devtools
          ? "devtools_open"
          : tabs.get(id)?.webContentsId
            ? {
                send: async (method, params) => {
                  sent.push([id, method, params]);
                  if (sendFails) throw new Error("detached");
                  return sendResult;
                },
                onEvent: (listener) => (eventListeners.add(listener), () => eventListeners.delete(listener)),
                onDetach: (listener) => (detachListeners.add(listener), () => detachListeners.delete(listener)),
                devtoolsOpen: () => devtools,
              }
            : null,
      state: (id) => tabs.get(id) ?? null,
      subscribe: (listener) => (listeners.add(listener), () => listeners.delete(listener)),
      navigate: async (id, url) => {
        if (navigateExpires) throw new DispatchExpiredError();
        calls.push(`navigate ${id} ${url}`);
      },
      goBack: async (id) => void calls.push(`back ${id}`),
      goForward: async (id) => void calls.push(`forward ${id}`),
    },
  });
  const set = (id: string, s: DesktopPreviewTabState) => {
    tabs.set(id, s);
    for (const listener of [...listeners]) listener(id, s);
  };
  const remove = (id: string) => {
    const last = tabs.get(id) ?? state(id);
    tabs.delete(id);
    for (const listener of [...listeners]) listener(id, { ...last, webContentsId: null, navStatus: { kind: "Idle" } });
  };
  /** The renderer hosted the last requested tab and its guest attached. */
  const attach = (webContentsId = 7, over: Partial<DesktopPreviewTabState> = {}) => {
    const request = opens.at(-1) as { threadKey: string; tabId: string; url: string };
    const id = runtimeTabIdFor(request.threadKey, request.tabId) as string;
    set(id, state(id, { webContentsId, navStatus: { kind: "Success", url: request.url, title: "" }, ...over }));
    return id;
  };
  const cdpEvent = (method: string, params: unknown) => {
    for (const listener of [...eventListeners]) listener(method, params);
  };
  const detach = () => {
    for (const listener of [...detachListeners]) listener();
  };
  return {
    ports, tabs, calls, opens, set, remove, attach, sent, cdpEvent, detach,
    listenerCount: () => eventListeners.size + detachListeners.size,
    setDevtools: (value: boolean) => (devtools = value),
    setSendResult: (value: unknown) => (sendResult = value),
    setSendFails: (value: boolean) => (sendFails = value),
    setSources: (value: unknown) => (sources = value),
    setSourcesThrow: (value: boolean) => (sourcesThrow = value),
    sourcesReads: () => sourcesReads,
    setNavigateExpires: (value: boolean) => (navigateExpires = value),
    setRendererLate: (value: boolean) => (rendererLate = value),
  };
}
const flush = () => new Promise((resolve) => setImmediate(resolve));
const E = "0".repeat(32);
const id = (seq: number) => `${E}.host-1:${seq}`;

test("relay owner frames never contain page metadata for any source or controller", async () => {
  const h = harness();
  const events: AutomationEvent[] = [];
  const port = h.ports.portFor(THREAD);
  port.subscribe((event) => events.push(event));
  h.setSources(echoPage("field-secret"));
  const opening = port.openAgentTab({ requestId: id(1), url: "https://example.com/" });
  await flush();
  const runtime = h.attach(7, { navStatus: { kind: "Success", url: "https://example.com/private", title: "Private" } });
  await opening;
  await flush();
  h.setSources({ ...echoPage("field-secret"), cookies: [], cookiesComplete: false });
  h.set(runtime, { ...(h.tabs.get(runtime) as DesktopPreviewTabState), navStatus: { kind: "Loading", url: "https://example.com/fail", title: "Failure" } });
  await flush();
  const page = echoPage("field-secret");
  h.setSources({ ...page, frameTree: { ...page.frameTree, childFrames: [{ frame: { id: "child", url: "https://other.test/" } }] } });
  h.set(runtime, { ...(h.tabs.get(runtime) as DesktopPreviewTabState), navStatus: { kind: "Loading", url: "https://example.com/child", title: "Child" } });
  await flush();
  h.set(runtime, { ...(h.tabs.get(runtime) as DesktopPreviewTabState), controller: "human" });
  await flush();
  const unknown = { kind: "state", ref: { threadId: THREAD, tabId: runtime, generation: 1 }, surfaceGeneration: 1, controller: "unknown", nav: { phase: "idle", canGoBack: false, canGoForward: false } } as unknown as AutomationEvent;
  const frames = [...events, unknown].map((event) => eventFrame(THREAD, event)).filter((frame) => frame?.type === "screen_tab_event" && frame.kind === "state");
  assert.ok(frames.filter((frame) => frame?.controller === "agent").length >= 3, "successful, failed-cookie, and cross-origin states must each emit an owner");
  assert.ok(frames.some((frame) => frame?.controller === "human"));
  assert.ok(frames.some((frame) => frame?.controller === "unknown"));
  assert.ok(frames.every((frame) => !("title" in frame!) && !("url" in frame!)), "owner relay frames must never contain title or URL");
  assert.equal(h.sourcesReads(), 0, "owner reports do not collect page content");
});

test("cookie source failure withholds metadata while retaining the agent owner", async () => {
  const h = harness();
  const port = h.ports.portFor(THREAD);
  const events: AutomationEvent[] = [];
  port.subscribe((event) => events.push(event));
  const cookies = await readObservationCookies(async () => { throw new Error("cookie read failed"); }, "https://example.com/");
  h.setSources({ ...echoPage("different-field-secret"), ...cookies });
  const opening = port.openAgentTab({ requestId: id(1), url: "https://example.com/" });
  await flush();
  const secret = "cookie-secret-79";
  h.attach(7, { navStatus: { kind: "Success", url: `https://example.com/${secret}`, title: secret } });
  await opening;
  await flush();
  const reports = events.filter((event) => event.kind === "state" && event.controller === "agent");
  assert.ok(reports.length > 0, "owner record must still flow");
  assert.ok(reports.every((event) => !("title" in event) && !("url" in event)), "incomplete cookies must withhold metadata");
  assert.deepEqual(cookies, { cookies: [], cookiesComplete: false });
  assert.deepEqual(await readObservationCookies(async () => ({ cookies: [{ name: "sid", value: "safe" }] }), "https://example.com/"), { cookies: [{ name: "sid", value: "safe" }], cookiesComplete: true });
  const page = echoPage("different-field-secret");
  const metrics = { metrics: [{ name: "Nodes", value: 3 }] };
  assert.equal(hasCompleteMetadataSources(page.snapshot, { nodes: page.ax }, { frameTree: page.frameTree }, metrics), true);
  assert.equal(hasCompleteMetadataSources(page.snapshot, {}, { frameTree: page.frameTree }, metrics), false);
  assert.equal(hasCompleteMetadataSources(page.snapshot, { nodes: page.ax }, { frameTree: page.frameTree }, {}), false);
  assert.equal(hasCompleteMetadataSources({ strings: [], documents: [] }, { nodes: [] }, { frameTree: page.frameTree }, metrics), false);
  events.length = 0;
  h.setSources({ ...echoPage("different-field-secret"), metadataSourcesComplete: false });
  const runtime = [...h.tabs.keys()][0] as string;
  h.set(runtime, { ...(h.tabs.get(runtime) as DesktopPreviewTabState), navStatus: { kind: "Loading", url: "https://example.com/changed", title: "changed" } });
  await flush();
  assert.ok(events.some((event) => event.kind === "state" && event.controller === "agent"));
  assert.ok(events.every((event) => !("title" in event) && !("url" in event)), "incomplete page sources must withhold metadata");
});

test("owner reports omit page secrets even when collection is unavailable", async () => {
  const h = harness();
  const port = h.ports.portFor(THREAD);
  const events: AutomationEvent[] = [];
  port.subscribe((event) => events.push(event));
  const secret = "s3ssionCookieValue42";
  h.setSources(echoPage(secret));
  const opening = port.openAgentTab({ requestId: id(1), url: "https://example.com/" });
  await flush();
  const runtime = h.attach(7, { navStatus: { kind: "Success", url: `https://example.com/${secret}`, title: secret } });
  await opening;
  await flush();
  assert.ok(events.some((event) => event.kind === "state" && event.controller === "agent"));
  assert.ok(!JSON.stringify(events).includes(secret), "first owner report must not leak the cookie");
  for (const failure of ["unavailable", "throws"] as const) {
    events.length = 0;
    h.setSources(failure === "unavailable" ? "unavailable" : null);
    h.setSourcesThrow(failure === "throws");
    h.set(runtime, { ...(h.tabs.get(runtime) as DesktopPreviewTabState), navStatus: { kind: "Loading", url: `https://example.com/${failure}`, title: failure } });
    await flush();
    const reports = events.filter((event) => event.kind === "state" && event.controller === "agent");
    assert.ok(reports.length > 0, "owner record must still flow");
    assert.ok(reports.every((event) => !("title" in event) && !("url" in event)), `metadata must be withheld when collection ${failure}`);
  }
});

test("takeover and guest replacement never produce owner metadata", async () => {
  for (const mode of ["human", "replacement"] as const) {
    const h = harness();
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

test("agent and human ownership reports omit navigation metadata", async () => {
  const h = harness();
  h.setSources(echoPage("test-secret-value"));
  const events: AutomationEvent[] = [];
  const port = h.ports.portFor(THREAD);
  port.subscribe((event) => events.push(event));
  const opening = port.openAgentTab({ requestId: id(1), url: "https://example.com/" });
  await flush();
  const runtime = h.attach(7, { navStatus: { kind: "Success", url: "https://example.com/", title: "Example" } });
  await opening;
  await flush();
  const agent = events.find((event) => event.kind === "state" && event.controller === "agent") as AutomationEvent & { title?: string; url?: string };
  assert.equal(agent.title, undefined);
  assert.equal(agent.url, undefined);
  const current = h.tabs.get(runtime) as DesktopPreviewTabState;
  h.set(runtime, { ...current, controller: "human" });
  await flush();
  const person = events.at(-1) as AutomationEvent & { title?: string; url?: string };
  assert.equal(person.title, undefined);
  assert.equal(person.url, undefined);
});

test("human takeover is emitted and an idle tab can be claimed again", async () => {
  const h = harness();
  const port = h.ports.portFor(THREAD);
  const events: AutomationEvent[] = [];
  port.subscribe((event) => events.push(event));
  const opening = port.openAgentTab({ requestId: id(1), url: "https://example.com/" });
  await flush();
  const runtime = h.attach();
  const ref = (await opening) as AgentTabRef;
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

test("claiming an already agent-controlled tab emits its owner again", async () => {
  const h = harness();
  const port = h.ports.portFor(THREAD);
  const events: AutomationEvent[] = [];
  port.subscribe((event) => events.push(event));
  const opening = port.openAgentTab({ requestId: id(1), url: "https://example.com/" });
  await flush();
  h.attach();
  const ref = (await opening) as AgentTabRef;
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

test("reports human ownership once per input episode, including after idle", async () => {
  const h = harness();
  const port = h.ports.portFor(THREAD);
  const events: AutomationEvent[] = [];
  port.subscribe((event) => events.push(event));
  const opening = port.openAgentTab({ requestId: id(1), url: "https://example.com/" });
  await flush();
  const runtime = h.attach();
  const ref = (await opening) as AgentTabRef;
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

test("a replaced guest still reports its sticky human owner", async () => {
  const h = harness();
  const port = h.ports.portFor(THREAD);
  const events: AutomationEvent[] = [];
  port.subscribe((event) => events.push(event));
  const opening = port.openAgentTab({ requestId: id(1), url: "https://example.com/" });
  await flush();
  const runtime = h.attach();
  await opening;
  const current = h.tabs.get(runtime) as DesktopPreviewTabState;
  h.set(runtime, { ...current, controller: "human" });
  h.set(runtime, { ...current, controller: "human", webContentsId: 8 });
  await flush();
  const replaced = events.findLast((event) => event.kind === "state" && event.reset === "guest_replaced");
  assert.ok(replaced?.kind === "state");
  assert.equal(replaced.controller, "human");
  assert.notEqual(replaced.ownerReport, false);
});

test("a human takeover during claim settlement produces one human report", async () => {
  const h = harness();
  const port = h.ports.portFor(THREAD);
  const events: AutomationEvent[] = [];
  port.subscribe((event) => events.push(event));
  const opening = port.openAgentTab({ requestId: id(1), url: "https://example.com/" });
  await flush();
  const runtime = h.attach();
  const ref = (await opening) as AgentTabRef;
  await flush();
  events.length = 0;
  const claim = port.claimTab(id(2), ref);
  h.set(runtime, { ...(h.tabs.get(runtime) as DesktopPreviewTabState), controller: "human" });
  await claim;
  await flush();
  assert.equal(events.filter((event) => event.kind === "state" && event.controller === "human" && event.ownerReport !== false).length, 1);
});

test("openAgentTab asks the renderer, settles when the guest attaches, replays the same tab, refuses another URL", async () => {
  const h = harness();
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

test("state events go only to the thread's subscribers; an old port's dispose never ends a newer port's subscription", async () => {
  const h = harness();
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

test("navigate and history: receipts, no second dispatch on replay, no_history_entry, other thread not_owner", async () => {
  const h = harness();
  const port = h.ports.portFor(THREAD);
  const opening = port.openAgentTab({ requestId: id(1), url: "https://example.com/" });
  await flush();
  const runtime = h.attach();
  const ref = (await opening) as AgentTabRef;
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

test("close: the renderer closes the surface, the closed event arrives, later calls answer tab_closed", async () => {
  const h = harness();
  const port = h.ports.portFor(THREAD);
  const events: AutomationEvent[] = [];
  port.subscribe((event) => events.push(event));
  const opening = port.openAgentTab({ requestId: id(1), url: "https://example.com/" });
  await flush();
  h.attach();
  const ref = (await opening) as AgentTabRef;
  assert.equal((await port.closeAgentTab(id(2), ref)).kind, "dispatched");
  await flush();
  assert.ok(events.some((event) => event.kind === "state" && event.reset === "closed"));
  assert.equal(((await port.navigate(id(3), ref, "https://example.com/")) as { reason?: string }).reason, "tab_closed");
  // A replay of the spent open does not open a second tab.
  assert.equal((await port.openAgentTab({ requestId: id(1), url: "https://example.com/" }) as { kind?: string }).kind, "unknown");
  assert.equal(h.opens.length, 1);
});

test("a replaced guest bumps the generation: old refs are stale", async () => {
  const h = harness();
  const port = h.ports.portFor(THREAD);
  const opening = port.openAgentTab({ requestId: id(1), url: "https://example.com/" });
  await flush();
  const runtime = h.attach(7);
  const ref = (await opening) as AgentTabRef;
  h.set(runtime, { ...(h.tabs.get(runtime) as DesktopPreviewTabState), webContentsId: 8 });
  assert.equal(((await port.navigate(id(2), ref, "https://example.com/")) as { reason?: string }).reason, "stale_generation");
  assert.equal((await port.navigate(id(3), { ...ref, generation: 2 }, "https://example.com/")).kind, "dispatched");
});

test("an open created but not attached in time answers unknown, settles later, and never opens twice", async () => {
  // 200 ms: the renderer's tab must be created before the deadline even under load (review P3 on 1058fc1).
  const h = harness(200);
  const port = h.ports.portFor(THREAD);
  const opening = port.openAgentTab({ requestId: id(1), url: "https://example.com/" });
  await flush();
  // The renderer created the desktop tab; its guest has not attached yet.
  const request = h.opens[0] as { threadKey: string; tabId: string };
  const created = runtimeTabIdFor(request.threadKey, request.tabId) as string;
  h.set(created, state(created));
  const first = await opening;
  assert.ok("kind" in first && first.kind === "unknown" && first.reason === "lost_channel");
  assert.equal(((await port.openAgentTab({ requestId: id(1), url: "https://example.com/" })) as { kind?: string }).kind, "unknown");
  const runtime = h.attach();
  await flush();
  const replay = await port.openAgentTab({ requestId: id(1), url: "https://example.com/" });
  assert.ok(!("kind" in replay) && replay.tabId === runtime);
  assert.equal(h.opens.length, 1);
});

test("a tab closed before its guest attaches ends the open (no hang)", async () => {
  const h = harness();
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

test("an open the renderer never creates is forgotten at the timeout and never opens later (review P2 on ba281b4)", async () => {
  const h = harness(10);
  const port = h.ports.portFor(THREAD);
  const result = await port.openAgentTab({ requestId: id(1), url: "https://example.com/" });
  assert.ok("kind" in result && result.kind === "unknown");
  assert.equal((await port.openAgentTab({ requestId: id(1), url: "https://example.com/" }) as { kind?: string }).kind, "unknown");
  assert.equal(h.opens.length, 1);
  assert.equal(port.receipt(id(1)).kind, "dispatched");
});

test("a throwing subscriber ends its own subscription; others keep receiving", async () => {
  const h = harness();
  const port = h.ports.portFor(THREAD);
  let calls = 0;
  const good: AutomationEvent[] = [];
  port.subscribe(() => {
    calls += 1;
    throw new Error("boom");
  });
  port.subscribe((event) => good.push(event));
  const opening = port.openAgentTab({ requestId: id(1), url: "https://example.com/" });
  await flush();
  const runtime = h.attach();
  await opening;
  h.set(runtime, { ...(h.tabs.get(runtime) as DesktopPreviewTabState), canGoBack: true });
  await flush();
  assert.equal(calls, 1);
  assert.equal(good.length, 2);
});

test("agent tabs are capped per thread (tab_limit, nothing opened)", async () => {
  const h = harness(5);
  const port = h.ports.portFor(THREAD);
  for (let seq = 1; seq <= MAX_AGENT_TABS_PER_THREAD; seq++) {
    const opening = port.openAgentTab({ requestId: id(seq), url: "https://example.com/" });
    await flush();
    h.attach(100 + seq);
    await opening;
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

test("destroy disconnects every port and ends waiting opens", async () => {
  const h = harness();
  const port = h.ports.portFor(THREAD);
  const opening = port.openAgentTab({ requestId: id(1), url: "https://example.com/" });
  await flush();
  h.ports.destroy();
  const result = await opening;
  assert.ok("kind" in result && result.kind === "unknown");
  assert.equal(((await port.openAgentTab({ requestId: id(2), url: "https://example.com/" })) as { reason?: string }).reason, "disconnected");
});

async function openTab(h: ReturnType<typeof harness>, port: ReturnType<ReturnType<typeof harness>["ports"]["portFor"]>, seq = 1) {
  const opening = port.openAgentTab({ requestId: id(seq), url: "https://example.com/" });
  await flush();
  const runtime = h.attach(40 + seq);
  return { ref: (await opening) as AgentTabRef, runtime };
}

test("I2 lease: geometry reads are projected, effecting sends need ids and go through the ledger once", async () => {
  const h = harness();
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
  const lost = await lease.send("Page.reload", {}, id(4));
  assert.ok(!("kind" in lost) && lost.receipt?.kind === "unknown");
});

test("I2 lease events: only allowed ones, projected, only to the leasing port", async () => {
  const h = harness();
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

test("I2 lease ends: debugger detach, replaced guest, dispose; DevTools refuses a new lease", async () => {
  const h = harness();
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

test("I2 fix-forward: one lease per tab and port, listeners always removed, every end path (review P2/P3 on 6f21f94)", async () => {
  const h = harness();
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

test("I2 fix-forward: destroy ends every live lease", async () => {
  const h = harness();
  const port = h.ports.portFor(THREAD);
  const { ref } = await openTab(h, port);
  await flush();
  await port.cdp(ref);
  assert.equal(h.listenerCount(), 4);
  h.ports.destroy();
  assert.equal(h.listenerCount(), 0);
});

/** A one-document page: a password field holding a value and a text run that echoes it, plus a heading. */
const echoPage = (secret: string) => ({
  title: "Login",
  cookiesComplete: true,
  metadataSourcesComplete: true,
  cookies: [{ name: "sid", value: "s3ssionCookieValue42" }],
  ax: [{ backendDOMNodeId: 3, role: { value: "heading" }, name: { value: "Sign in" } }],
  frameTree: { frame: { id: "F0", url: "https://login.example/" } },
  snapshot: {
    strings: ["https://login.example/", "F0", "#document", "H1", "INPUT", "type", "password", "#text", "Sign in", `You typed ${secret}`, secret, "visible", "none", "Cookie s3ssionCookieValue42"],
    documents: [
      {
        documentURL: 0,
        frameId: 1,
        nodes: {
          parentIndex: [-1, 0, 1, 0, 0, 0],
          nodeType: [9, 1, 3, 1, 3, 3],
          nodeName: [2, 3, 7, 4, 7, 7],
          backendNodeId: [1, 3, 4, 5, 6, 7],
          attributes: [[], [], [], [5, 6], [], []],
          inputValue: { index: [3], value: [10] },
        },
        layout: {
          nodeIndex: [1, 2, 3, 4, 5],
          styles: [[11, 12], [11, 12], [11, 12], [11, 12], [11, 12]],
          bounds: [[0, 0, 10, 10], [0, 0, 10, 10], [0, 10, 10, 10], [0, 20, 10, 10], [0, 30, 10, 10]],
          text: [-1, 8, -1, 9, 13],
        },
      },
    ],
  },
});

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

test("an auto-accepted alert is not reported as pending; dialog() then refuses unavailable and a later confirm still answers", async () => {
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
  assert.equal("kind" in nothingOpen ? nothingOpen.reason : nothingOpen.receipt?.kind, "unavailable");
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
