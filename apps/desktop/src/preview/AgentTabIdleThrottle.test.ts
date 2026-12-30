import assert from "node:assert/strict";
import { it, mock } from "node:test";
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
