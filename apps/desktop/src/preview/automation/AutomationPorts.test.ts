// Lifecycle tests for the automation port implementation (AutomationPorts.ts, slice I1) with a fake tab source.
import { strict as assert } from "node:assert";
import { test } from "node:test";
import type { DesktopPreviewTabState } from "../previewContracts.ts";
import type { AgentTabRef, AutomationEvent } from "./AutomationPort.ts";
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

function harness(openWaitMs = 1000) {
  const tabs = new Map<string, DesktopPreviewTabState>();
  const listeners = new Set<(id: string, s: DesktopPreviewTabState) => void>();
  const calls: string[] = [];
  const opens: Array<{ threadKey: string; tabId: string; url: string }> = [];
  let next = 0;
  const ports = createAutomationPorts({
    epoch: "0".repeat(32),
    newTabId: () => `tab${++next}`,
    openWaitMs,
    renderer: {
      open: (request) => opens.push(request),
      close: ({ threadKey, tabId }) => {
        calls.push(`close ${tabId}`);
        remove(runtimeTabIdFor(threadKey, tabId) as string);
      },
    },
    tabs: {
      state: (id) => tabs.get(id) ?? null,
      subscribe: (listener) => (listeners.add(listener), () => listeners.delete(listener)),
      navigate: async (id, url) => void calls.push(`navigate ${id} ${url}`),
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
    set(id, state(id, { webContentsId, navStatus: { kind: "Loading", url: request.url, title: "" }, ...over }));
    return id;
  };
  return { ports, tabs, calls, opens, set, remove, attach };
}
const flush = () => new Promise((resolve) => setImmediate(resolve));
const E = "0".repeat(32);
const id = (seq: number) => `${E}.host-1:${seq}`;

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
  h.attach();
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
  const h = harness(20);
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
