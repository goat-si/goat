import assert from "node:assert/strict";
import { it, mock } from "node:test";
import { holdBackgroundThrottlingOff } from "../window/backgroundThrottling.ts";
import { createAgentTabIdleThrottle } from "./AgentTabIdleThrottle.ts";
import { AGENT_TAB_IDLE_MS } from "./automation/AutomationAgentTabSleep.ts";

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
  throttle.guestRegistered("tab");
  assert.equal(armed(), AGENT_TAB_IDLE_MS, "a tab that is only opened is throttled too");
  idle();
  throttle.touch("tab");
  assert.deepEqual(flags(), [true, false]);
  assert.equal(armed(), AGENT_TAB_IDLE_MS);
  idle();
  throttle.guestRegistered("tab");
  assert.equal(throttle.resting("tab"), false);
  throttle.activity("tab", true);
  throttle.touch("tab");
  assert.equal(armed(), null, "a running step holds the timer off");
});

it("keeps nothing for a closed tab", () => {
  const { throttle, state, flags, armed, idle } = setup();
  throttle.activity("tab", false);
  throttle.forget("tab");
  assert.equal(armed(), null);
  throttle.activity("tab", false);
  state.guest = null;
  idle();
  assert.equal(armed(), null);
  assert.deepEqual(flags(), []);
});
