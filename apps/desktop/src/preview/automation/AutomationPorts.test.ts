// Security, isolation & lifecycle guards for AutomationPorts: thread isolation, content-free state/CDP events, ledger replay, lease cleanup.
import { strict as assert } from "node:assert";
import { test, type TestContext } from "node:test";
import { eventFrame } from "../../screen/ScreenRelay.ts";
import type { DesktopPreviewTabState } from "../previewContracts.ts";
import type { AgentTabRef, AutomationEvent, CdpLease } from "./AutomationPort.ts";
import { MAX_AGENT_TABS_PER_THREAD, runtimeTabIdFor } from "./AutomationPorts.ts";
import { THREAD, OTHER, state, harness, flush, id, openTab } from "./testing/automationPorts.test.harness.ts";

function harnessFor(t: TestContext, openMs?: number, attachMs?: number, options?: Parameters<typeof harness>[2]) {
  const h = harness(openMs, attachMs, options);
  t.after(() => h.ports.destroy());
  return h;
}

test("relay owner frames and state events never carry page metadata; threads are strictly isolated", async (t) => {
  const h = harnessFor(t);
  const old = h.ports.portFor(THREAD);
  const fresh = h.ports.portFor(THREAD);
  const other = h.ports.portFor(OTHER);
  const seen: Record<string, AutomationEvent[]> = { old: [], fresh: [], other: [] };
  old.subscribe((e) => seen.old?.push(e));
  fresh.subscribe((e) => seen.fresh?.push(e));
  other.subscribe((e) => seen.other?.push(e));
  old.dispose();

  const opening = fresh.openAgentTab({ requestId: id(1), url: "https://example.com/" });
  await flush();
  const runtime = h.attach(7, { navStatus: { kind: "Success", url: "https://example.com/secret", title: "Secret Title" } });
  const ref = (await opening) as AgentTabRef;
  await flush();
  assert.ok(seen.fresh?.some((event) => event.kind === "state" && event.controller === "agent"));
  assert.equal(seen.old?.length, 0);
  assert.equal(seen.other?.length, 0);
  assert.ok(!JSON.stringify(seen.fresh).includes("example.com"));
  assert.ok(!JSON.stringify(seen.fresh).includes("Secret Title"));
  assert.equal(((await old.navigate(id(9), ref, "https://a.example/")) as { reason?: string }).reason, "disconnected");
  assert.equal(((await other.navigate(id(5), ref, "https://x.example/")) as { reason?: string }).reason, "not_owner");
  assert.equal(other.receipt(id(1)).kind, "unknown");
  assert.equal(((await fresh.openAgentTab({ requestId: id(1), url: "https://evil.example/" })) as { reason?: string }).reason, "request_id_reused");
  assert.equal(((await fresh.openAgentTab({ requestId: id(2), url: "javascript:alert(1)" })) as { reason?: string }).reason, "params_not_allowed");
  // Generation bump invalidates old refs.
  h.set(runtime, { ...(h.tabs.get(runtime) as DesktopPreviewTabState), webContentsId: 8 });
  assert.equal(((await fresh.navigate(id(3), ref, "https://example.com/")) as { reason?: string }).reason, "stale_generation");
});

test("open timeout/close/cap and destroy never double-open or leak pending opens", async (t) => {
  const h = harnessFor(t, 50, 5_000, {
    onOpen: (req) => {
      const created = runtimeTabIdFor(req.threadKey, req.tabId) as string;
      h.set(created, state(created));
    },
  });
  const port = h.ports.portFor(THREAD);
  const first = await port.openAgentTab({ requestId: id(1), url: "https://example.com/" });
  assert.ok("kind" in first && first.kind === "unknown" && first.reason === "lost_channel");
  const runtime = h.attach();
  await flush();
  const replay = await port.openAgentTab({ requestId: id(1), url: "https://example.com/" });
  assert.ok(!("kind" in replay) && replay.tabId === runtime);
  assert.equal(h.opens.length, 1);

  const hCap = harnessFor(t, 5_000, 5_000, { onOpen: () => void hCap.attach(100 + hCap.opens.length) });
  const pCap = hCap.ports.portFor(THREAD);
  for (let seq = 1; seq <= MAX_AGENT_TABS_PER_THREAD; seq++) {
    assert.ok(!("kind" in (await pCap.openAgentTab({ requestId: id(seq), url: "https://example.com/" }))));
  }
  assert.equal(((await pCap.openAgentTab({ requestId: id(99), url: "https://example.com/" })) as { reason?: string }).reason, "tab_limit");
  assert.equal(hCap.opens.length, MAX_AGENT_TABS_PER_THREAD);

  const hKill = harnessFor(t);
  const pKill = hKill.ports.portFor(THREAD);
  const waiting = pKill.openAgentTab({ requestId: id(1), url: "https://example.com/" });
  await flush();
  hKill.ports.destroy();
  assert.ok("kind" in (await waiting) && (await waiting as { kind: string }).kind === "unknown");
  assert.equal(((await pKill.openAgentTab({ requestId: id(2), url: "https://example.com/" })) as { reason?: string }).reason, "disconnected");
});

test("I2 CDP lease: closed methods/projections, ledger replay, single lease per tab, and listener cleanup on detach/devtools/destroy", async (t) => {
  const h = harnessFor(t);
  const port = h.ports.portFor(THREAD);
  const other = h.ports.portFor(THREAD);
  const { ref, runtime } = await openTab(h, port);
  const mine: AutomationEvent[] = [];
  const theirs: AutomationEvent[] = [];
  port.subscribe((e) => mine.push(e));
  other.subscribe((e) => theirs.push(e));
  await flush();
  const base = h.listenerCount();
  const lease = (await port.cdp(ref)) as CdpLease;

  h.setSendResult({ model: { width: 10, height: 5, content: [0, 0, 10, 0, 10, 5, 0, 5], shapeOutside: { secret: "hunter2" } }, extra: "hunter2" });
  const box = await lease.send("DOM.getBoxModel", { backendNodeId: 3 });
  assert.ok(!("kind" in box) && !JSON.stringify(box).includes("hunter2"));
  h.setSendResult({});
  assert.equal(((await lease.send("Runtime.evaluate", { expression: "document.cookie" })) as { reason?: string }).reason, "method_not_allowed");
  assert.equal(((await lease.send("Input.dispatchKeyEvent", { type: "keyDown", modifiers: 2, key: "v" }, id(3))) as { reason?: string }).reason, "params_not_allowed");
  assert.equal(((await lease.send("Input.dispatchMouseEvent", { type: "mousePressed", x: 1, y: 1, button: "left", clickCount: 1 }, id(2))) as { receipt?: { kind: string } }).receipt?.kind, "dispatched");
  assert.equal(((await lease.send("Input.dispatchMouseEvent", { type: "mousePressed", x: 1, y: 1, button: "left", clickCount: 1 }, id(2))) as { receipt?: { kind: string } }).receipt?.kind, "dispatched");
  assert.equal(h.sent.filter(([, m]) => m === "Input.dispatchMouseEvent").length, 1);

  h.cdpEvent("Runtime.consoleAPICalled", { args: [{ value: "hunter2" }] });
  h.cdpEvent("Page.javascriptDialogOpening", { type: "prompt", message: "hunter2", url: "https://x/?hunter2" });
  await flush();
  assert.ok(!JSON.stringify(mine).includes("hunter2"));
  assert.equal(theirs.filter((e) => e.kind === "cdp").length, 0);

  for (let i = 0; i < 5; i++) await port.cdp(ref);
  assert.equal(h.listenerCount(), base + 2);
  h.setDevtools(true);
  assert.equal(((await port.cdp(ref)) as { reason?: string }).reason, "devtools_open");
  h.setDevtools(false);
  await port.cdp(ref);
  h.remove(runtime);
  await flush();
  assert.equal(h.listenerCount(), 0);
});

async function subscribedTab(t: TestContext) {
  const h = harnessFor(t);
  const port = h.ports.portFor(THREAD);
  const events: AutomationEvent[] = [];
  port.subscribe((event) => events.push(event));
  return { h, port, events, ...await openTab(h, port) };
}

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

test("a tab that is handed back is the agent's again after a fresh look, and never while the person acts", async (t) => {
  const { h, port, events, runtime, ref } = await subscribedTab(t);
  const current = h.tabs.get(runtime) as DesktopPreviewTabState;
  h.ports.handedBack(runtime);
  h.set(runtime, { ...current, controller: "human" });
  h.ports.handedBack(runtime);
  await flush();
  assert.ok(!events.some((event) => event.kind === "state" && event.reset === "returned"));
  h.set(runtime, { ...current, controller: "none" });
  h.ports.handedBack(runtime);
  h.ports.handedBack(runtime);
  await flush();
  const returned = events.filter((event) => event.kind === "state" && event.reset === "returned");
  assert.equal(returned.length, 1);
  assert.ok(returned[0]?.kind === "state" && returned[0].controller === "agent");
  assert.deepEqual(eventFrame(THREAD, returned[0])?.["controller"], "agent");
  const blind = (await port.navigate(id(4), ref, "https://example.com/next")) as { reason?: string };
  assert.equal(blind.reason, "stale_generation", "the agent looks at the page before it acts");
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
