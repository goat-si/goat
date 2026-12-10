// Idle agent tabs may hibernate and wake on the agent's next step (AutomationAgentTabSleep.ts; devlog
// docs/design/devlog/2026-12-10-perf-p0-04-iosurface-agent-tab-hibernation.md).
import { strict as assert } from "node:assert";
import { test } from "node:test";
import type { AgentTab } from "./AutomationAgentTab.ts";
import { AGENT_TAB_IDLE_MS, createAgentTabSleep } from "./AutomationAgentTabSleep.ts";
import { deadlineClock, type AgentTabRef, type AutomationEvent, type AutomationPort } from "./AutomationPort.ts";
import { serveRequest } from "../../screen/ScreenRelay.ts";
import { THREAD, state, harness, flush, id, openTab, echoPage } from "./testing/automationPorts.test.harness.ts";

const PERSISTENT = "persist:goat2-browser";

/** partition "unset": the build cannot tell the guest's partition (no guestPartition). */
function clocked(partition: string | null | (() => string | null) = PERSISTENT) {
  const clock = { now: 1_000_000 };
  const h = harness(1000, 5_000, { now: () => clock.now, ...(partition === "unset" ? {} : { partition }) });
  return { h, clock, port: h.ports.portFor(THREAD) };
}
const refused = (value: unknown): string | null =>
  typeof value === "object" && value !== null && (value as { kind?: unknown }).kind === "refused" ? String((value as { reason?: unknown }).reason) : null;

test("an agent tab stays awake while the agent uses it and may sleep once the idle time passed since its last step", async () => {
  const { h, clock, port } = clocked();
  const { ref, runtime } = await openTab(h, port);
  // Opening counts as a step.
  assert.equal(h.ports.keepAgentTabAwake(runtime), true);
  clock.now += AGENT_TAB_IDLE_MS + 1;
  assert.equal(h.ports.keepAgentTabAwake(runtime), false);
  // Any step that resolves the tab (here an observe) starts the idle time again.
  h.setSources(echoPage("not-a-secret"));
  await port.observe(ref);
  assert.equal(h.ports.keepAgentTabAwake(runtime), true);
  clock.now += AGENT_TAB_IDLE_MS + 1;
  assert.equal(h.ports.keepAgentTabAwake(runtime), false);
  // A live CDP lease (an input or evaluate in progress) holds it awake however long it lasts.
  const lease = await port.cdp(ref);
  assert.equal(refused(lease), null);
  clock.now += 10 * AGENT_TAB_IDLE_MS;
  assert.equal(h.ports.keepAgentTabAwake(runtime), true);
  (lease as { end(): void }).end();
  assert.equal(h.ports.keepAgentTabAwake(runtime), false);
  // Not an agent tab: not the agent's to keep.
  assert.equal(h.ports.keepAgentTabAwake("some-person-tab"), false);
});

test("an agent tab in an ephemeral partition, or one whose partition this build cannot tell, never sleeps", async () => {
  for (const partition of ["goat2-browser-ephemeral-0123456789abcdef0123", null, "unset"]) {
    const { h, clock, port } = clocked(partition);
    const { runtime } = await openTab(h, port);
    clock.now += 10 * AGENT_TAB_IDLE_MS;
    assert.equal(h.ports.keepAgentTabAwake(runtime), true, String(partition));
  }
});

test("each agent hold keeps the tab awake: steps in flight, busy input, person control, emulation, routes, a secret fence", () => {
  const tab = { threadKey: THREAD, tabId: "t", closed: false, controller: "agent", webContentsId: 5, lastTouchAt: 0 } as unknown as AgentTab;
  const holds = { busy: false, fenced: false };
  const sleep = createAgentTabSleep({
    agentTabs: new Map([["rt", tab]]), now: () => 10 * AGENT_TAB_IDLE_MS, state: () => null, guestPartition: () => PERSISTENT,
    busy: () => holds.busy, fenced: () => holds.fenced, dropGuest: () => {}, closeTab: () => {},
  });
  tab.emulation = null; // emulation set once and cleared again
  assert.equal(sleep.keepAwake("rt"), false);
  const cases: Array<[string, () => void, () => void]> = [
    ["step in flight", () => (tab.stepsInFlight = 1), () => (tab.stepsInFlight = 0)],
    ["recent effect", () => (tab.lastEffectAt = 10 * AGENT_TAB_IDLE_MS - 1), () => (tab.lastEffectAt = 0)],
    ["busy input or lease", () => (holds.busy = true), () => (holds.busy = false)],
    ["person in control", () => (tab.controller = "human"), () => (tab.controller = "agent")],
    ["remote takeover", () => (tab.remoteHumanTakeover = true), () => (tab.remoteHumanTakeover = false)],
    ["emulation", () => (tab.emulation = {} as never), () => (tab.emulation = null)],
    ["routes", () => (tab.routes = {} as never), () => (tab.routes = undefined)],
    ["secret fence", () => (holds.fenced = true), () => (holds.fenced = false)],
    ["no guest yet", () => (tab.webContentsId = null), () => (tab.webContentsId = 5)],
  ];
  for (const [name, on, off] of cases) {
    on();
    assert.equal(sleep.keepAwake("rt"), true, name);
    off();
    assert.equal(sleep.keepAwake("rt"), false, name);
  }
});

test("a sleeping agent tab keeps its record and list entry, and its next step wakes it on the same ref with a fresh surface", async () => {
  const { h, clock, port } = clocked();
  const events: AutomationEvent[] = [];
  port.subscribe((event) => events.push(event));
  const { ref, runtime } = await openTab(h, port);
  const before = events.filter((event) => event.kind === "state").at(-1) as Extract<AutomationEvent, { kind: "state" }>;
  clock.now += AGENT_TAB_IDLE_MS + 1;
  h.idleClose(runtime);
  await flush();
  assert.ok(!events.some((event) => event.kind === "state" && event.reset === "closed"), "a sleeping tab is not closed for the agent");
  assert.equal(h.ports.isAgentTab(runtime), true);
  const listed = await port.listTabs();
  assert.deepEqual("tabs" in listed ? listed.tabs.map((tab) => [tab.tabId, tab.url]) : listed, [[runtime, "https://example.com/"]]);
  // A step that has not woken the tab is refused as retryable, never as closed.
  assert.equal(refused(await port.observe(ref)), "unavailable");
  const waking = port.wakeAgentTab?.(ref, deadlineClock() + 10_000);
  await flush();
  assert.deepEqual(h.wakes, [{ threadKey: THREAD, tabId: "tab1" }]);
  // The renderer hosts the tab again: a new guest loads the kept URL. Until the page has settled, steps are still refused
  // as retryable (nothing acts on a blank or half-loaded document), even from a step that did not wait for the wake.
  h.set(runtime, state(runtime, { webContentsId: 77 }));
  await flush();
  h.set(runtime, state(runtime, { webContentsId: 77, navStatus: { kind: "Loading", url: "https://example.com/", title: "" } }));
  await flush();
  assert.equal(refused(await port.observe(ref)), "unavailable");
  h.set(runtime, state(runtime, { webContentsId: 77, navStatus: { kind: "Success", url: "https://example.com/", title: "" } }));
  await waking;
  const woke = events.filter((event) => event.kind === "state").at(-1) as Extract<AutomationEvent, { kind: "state" }>;
  assert.equal(woke.ref.generation, ref.generation, "the agent's ref stays valid");
  assert.ok(woke.surfaceGeneration > before.surfaceGeneration, "earlier element references are not reused on the reloaded page");
  assert.ok(events.some((event) => event.kind === "state" && event.reset === "opened"));
  const receipt = await port.navigate(id(2), ref, "https://example.com/next");
  assert.equal(receipt.kind, "dispatched");
  assert.ok(h.calls.includes(`navigate ${runtime} https://example.com/next`));
  assert.equal(h.ports.keepAgentTabAwake(runtime), true);
});

test("a wake the renderer does not answer ends within the cell's deadline and the step is refused as retryable", async () => {
  const { h, clock, port } = clocked();
  const { ref, runtime } = await openTab(h, port);
  clock.now += AGENT_TAB_IDLE_MS + 1;
  h.idleClose(runtime);
  const started = deadlineClock();
  await port.wakeAgentTab?.(ref, started + 800);
  const waited = deadlineClock() - started;
  assert.ok(waited >= 250 && waited < 800, `waited ${waited} ms`);
  assert.equal(refused(await port.observe(ref)), "unavailable");
  // A wake on a tab that is awake asks the renderer for nothing.
  const awake = await openTab(h, port, 2);
  await port.wakeAgentTab?.(awake.ref, deadlineClock() + 1_000);
  assert.equal(h.wakes.length, 1);
});

test("a woken guest in another partition than the one the tab slept in closes the tab instead of serving the agent", async () => {
  const partition = { value: PERSISTENT };
  const { h, clock, port } = clocked(() => partition.value);
  const events: AutomationEvent[] = [];
  port.subscribe((event) => events.push(event));
  const { ref, runtime } = await openTab(h, port);
  clock.now += AGENT_TAB_IDLE_MS + 1;
  h.idleClose(runtime);
  // The default profile changed while the tab slept, and the renderer put the woken guest in the new one.
  partition.value = "persist:goat2-browser-profile-0123456789abcdef0123";
  const waking = port.wakeAgentTab?.(ref, deadlineClock() + 10_000);
  await flush();
  h.set(runtime, state(runtime, { webContentsId: 78, navStatus: { kind: "Success", url: "https://example.com/", title: "" } }));
  await waking;
  assert.ok(h.calls.includes("close tab1"), "the renderer closes the wrong-profile guest");
  assert.ok(events.some((event) => event.kind === "state" && event.reset === "closed"));
  assert.equal(refused(await port.observe(ref)), "tab_closed");
});

test("a wake that timed out asks the renderer again on the next step, and quitting ends a waiting step", async () => {
  const { h, clock, port } = clocked();
  const { ref, runtime } = await openTab(h, port);
  clock.now += AGENT_TAB_IDLE_MS + 1;
  h.idleClose(runtime);
  await port.wakeAgentTab?.(ref, deadlineClock() + 600);
  await port.wakeAgentTab?.(ref, deadlineClock() + 600);
  assert.equal(h.wakes.length, 2);
  // A short step that gives up does not release a longer one: it still gets the page once it settles.
  const long = port.wakeAgentTab?.(ref, deadlineClock() + 10_000);
  await port.wakeAgentTab?.(ref, deadlineClock() + 600);
  let longDone = false;
  void long?.then(() => (longDone = true));
  await flush();
  assert.equal(longDone, false);
  h.set(runtime, state(runtime, { webContentsId: 79, navStatus: { kind: "Success", url: "https://example.com/", title: "" } }));
  await long;
  assert.equal((await port.navigate(id(9), ref, "https://example.com/after")).kind, "dispatched");
  clock.now += AGENT_TAB_IDLE_MS + 1;
  h.idleClose(runtime);
  const started = deadlineClock();
  const waiting = port.wakeAgentTab?.(ref, started + 10_000);
  await flush();
  h.ports.destroy();
  await waiting;
  assert.ok(deadlineClock() - started < 1_000);
});

test("a sleeping agent tab closes without waking, whether the agent or the person closes it", async () => {
  for (const by of ["agent", "person"] as const) {
    const { h, clock, port } = clocked();
    const events: AutomationEvent[] = [];
    port.subscribe((event) => events.push(event));
    const { ref, runtime } = await openTab(h, port);
    clock.now += AGENT_TAB_IDLE_MS + 1;
    h.idleClose(runtime);
    if (by === "agent") assert.equal((await port.closeAgentTab(id(5), ref)).kind, "dispatched");
    else h.ports.tabClosed(runtime);
    await flush();
    assert.deepEqual(h.wakes, [], by);
    assert.ok(events.some((event) => event.kind === "state" && event.reset === "closed"), by);
    assert.equal(h.ports.isAgentTab(runtime), false, by);
    const listed = await port.listTabs();
    assert.deepEqual("tabs" in listed ? listed.tabs : listed, [], by);
  }
});

test("the relay wakes a sleeping tab before every step but close", async () => {
  const woken: string[] = [];
  const ref: AgentTabRef = { threadId: THREAD, tabId: "tab-1", generation: 1 };
  const port = {
    wakeAgentTab: async (tabRef: AgentTabRef) => void woken.push(tabRef.tabId),
    observe: async () => ({ kind: "refused", reason: "unavailable", message: "" }),
    closeAgentTab: async () => ({ kind: "refused", reason: "tab_closed", message: "" }),
  } as unknown as AutomationPort;
  const deadline = deadlineClock() + 5_000;
  await serveRequest(port, "r1", { op: "observe", tabRef: ref }, deadline, deadlineClock);
  assert.deepEqual(woken, ["tab-1"]);
  await serveRequest(port, "r2", { op: "close", tabRef: ref }, deadline, deadlineClock);
  assert.deepEqual(woken, ["tab-1"]);
});
