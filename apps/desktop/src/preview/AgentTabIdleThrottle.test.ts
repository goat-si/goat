import assert from "node:assert/strict";
import { it, mock } from "node:test";
import { holdBackgroundThrottlingOff } from "../window/backgroundThrottling.ts";
import { createAgentTabIdleThrottle } from "./AgentTabIdleThrottle.ts";
import { flush, makeListenedWebContents, makeTestPort } from "../test-fixtures/previewTestkit.ts";
import { AGENT_TAB_IDLE_MS } from "./automation/AutomationAgentTabSleep.ts";
import { runtimeTabIdFor } from "./automation/AutomationPorts.ts";
import { createPreviewManager } from "./Manager.ts";

function setup() {
  let timer: { run: () => void; ms: number } | null = null;
  const flag = mock.fn((_on: boolean) => {});
  const guest = { isDestroyed: () => false, setBackgroundThrottling: flag };
  const state = { busy: false, capturing: false, guest: guest as typeof guest | null };
  const throttle = createAgentTabIdleThrottle({
    port: { setTimeout: (run, ms) => (timer = { run, ms }), clearTimeout: () => { timer = null; }, fromId: () => state.guest as never },
    store: { get: () => new Map([["tab", { webContentsId: 7, capturing: state.capturing }]]) },
    busy: () => state.busy,
  });
  return {
    throttle, state, guest, flags: () => flag.mock.calls.map(({ arguments: [on] }) => on),
    armed: () => timer?.ms ?? null,
    idle: () => { const due = timer; timer = null; due?.run(); },
  };
}

it("throttles an agent tab's guest once the agent has left it, and lifts that at its next step", () => {
  const { throttle, flags, armed, idle } = setup();
  throttle.activity("tab", true);
  assert.equal(armed(), null);
  throttle.activity("tab", false);
  assert.equal(armed(), AGENT_TAB_IDLE_MS);
  assert.deepEqual(flags(), []);
  idle();
  assert.deepEqual(flags(), [true]);
  assert.equal(throttle.resting("tab"), true);
  throttle.activity("tab", true);
  assert.deepEqual(flags(), [true, false]);
  assert.equal(throttle.resting("tab"), false);
});

it("leaves a tab in use alone and looks again later: a step in time, a busy page, a running capture", () => {
  const { throttle, state, guest, flags, armed, idle } = setup();
  throttle.activity("tab", false);
  throttle.activity("tab", true);
  assert.equal(armed(), null);
  throttle.activity("tab", false);
  state.busy = true;
  idle();
  assert.equal(armed(), AGENT_TAB_IDLE_MS);
  state.busy = false;
  state.capturing = true;
  idle();
  assert.equal(armed(), AGENT_TAB_IDLE_MS);
  state.capturing = false;
  holdBackgroundThrottlingOff(guest, "frame-capture", true);
  idle();
  assert.equal(armed(), AGENT_TAB_IDLE_MS);
  assert.deepEqual(flags(), [false]);
  holdBackgroundThrottlingOff(guest, "frame-capture", false);
  idle();
  assert.equal(throttle.resting("tab"), true);
});

it("counts a read or a new guest as use, without cutting a running step short", () => {
  const { throttle, flags, armed, idle } = setup();
  throttle.guestRegistered("tab", 7);
  assert.equal(armed(), AGENT_TAB_IDLE_MS, "a tab that is only opened is throttled too");
  idle();
  throttle.touch("tab");
  assert.deepEqual(flags(), [true, false]);
  assert.equal(armed(), AGENT_TAB_IDLE_MS);
  idle();
  throttle.guestRegistered("tab", 8);
  assert.equal(throttle.resting("tab"), false);
  throttle.activity("tab", true);
  throttle.touch("tab");
  assert.equal(armed(), null, "a running step holds the timer off");
});

it("throttles a parked agent page that reloads itself more often than the idle time", async () => {
  const kit = makeTestPort();
  const manager = createPreviewManager(kit.port, { egress: { dnsCheck: false }, browserPartitions: { partitionOf: () => "persist:goat2-browser", has: () => true } });
  const guest = makeListenedWebContents();
  const flag = mock.fn((_on: boolean) => {});
  Object.assign(guest.webContents, { setBackgroundThrottling: flag });
  kit.setFromId((id) => (id === guest.webContents.id ? guest.webContents : null));
  let tabId = "";
  manager.subscribeAgentTabRequests((request) => {
    if (request.action !== "open") return;
    tabId = runtimeTabIdFor(request.threadKey, request.tabId)!;
    void manager.createTab(tabId).then(() => manager.registerWebview(tabId, guest.webContents.id));
  });
  const opened = await manager.automation.portFor("env-1:thr-reload").openAgentTab({ requestId: `${manager.automation.epoch}.host0123456789abcdef-1:1`, url: "https://example.com/" });
  assert.equal("kind" in opened, false, JSON.stringify(opened));
  const throttled = () => flag.mock.calls.at(-1)?.arguments[0];
  assert.equal(throttled(), false, "a tab that was just opened runs at full speed");
  // The renderer registers the same guest again on every page load.
  for (let load = 0; load < 10; load++) {
    kit.clock.advance(AGENT_TAB_IDLE_MS / 3);
    await manager.registerWebview(tabId, guest.webContents.id);
    await flush();
  }
  assert.equal(throttled(), true);
});

it("keeps nothing for a closed tab", () => {
  const { throttle, state, flags, armed, idle } = setup();
  throttle.guestRegistered("tab", 7);
  throttle.activity("tab", false);
  throttle.forget("tab");
  assert.equal(armed(), null);
  throttle.guestRegistered("tab", 7);
  assert.equal(armed(), AGENT_TAB_IDLE_MS, "the same guest counts as new after the tab closed");
  throttle.activity("tab", false);
  state.guest = null;
  idle();
  assert.equal(armed(), null);
  assert.deepEqual(flags(), []);
});
