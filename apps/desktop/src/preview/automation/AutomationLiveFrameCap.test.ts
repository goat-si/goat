import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { createAutomationActions, type ActionContext, type ActionTabRecord } from "./AutomationActions.ts";
import { createDeliverySessions } from "./DeliverySession.ts";
import { createSecretFence } from "./AutomationSecretFence.ts";
import { state as tabState } from "./testing/automationPorts.test.harness.ts";
import type { AgentTabRef } from "./AutomationPort.ts";

const VALID_JPEG = Uint8Array.from([0xff, 0xd8, 0xff, 0xe0, 0xff, 0xd9]);

function createLiveFrameHarness() {
  const capturedCalls: Array<{ readonly maxWidth: number; readonly quality: number; readonly maxBytes: number }> = [];
  const runtimeTabId = "tab-hd-1";
  const threadKey = "goat2-local:thread-hd";
  const tab: ActionTabRecord = {
    threadKey,
    tabId: runtimeTabId,
    generation: 1,
    surfaceGeneration: 1,
    controller: "agent",
    url: "https://example.com",
    closed: false,
    kept: false,
  };
  const state = tabState(runtimeTabId, { controller: "agent" });
  const ref: AgentTabRef = { threadId: threadKey, tabId: runtimeTabId, generation: 1 };
  const ctx: ActionContext = {
    threadKey,
    tabs: {
      state: () => state,
      captureLiveJpeg: async (
        _tabId: string,
        opts: { readonly maxWidth: number; readonly quality: number; readonly maxBytes: number },
      ) => {
        capturedCalls.push({ maxWidth: opts.maxWidth, quality: opts.quality, maxBytes: opts.maxBytes });
        return {
          jpeg: VALID_JPEG,
          width: opts.maxWidth,
          height: Math.round((opts.maxWidth * 9) / 16),
          cssWidth: 1440,
          cssHeight: 810,
        };
      },
    } as unknown as ActionContext["tabs"],
    agentTabs: new Map([[runtimeTabId, tab]]),
    sessions: createDeliverySessions({ redactText: (text) => text, replacement: "[REDACTED]" }),
    fence: createSecretFence(),
    now: () => 1_000,
    isDisposed: () => false,
    refOf: () => ref,
    live: () => ({ tab, state }),
    liveForLiveFrame: () => ({ tab, state }),
    ledger: () => {
      throw new Error("ledger unused");
    },
    emitState: () => undefined,
    effect: async () => {
      throw new Error("effect unused");
    },
  };
  const actions = createAutomationActions(ctx);
  return { actions, ref, capturedCalls };
}

describe("DPR-aware live frame negotiation", () => {
  const hd = { dpr: 2, maxWidth: 1920, maxBytes: 256 * 1024, maxFps: 6 };
  for (const [label, options, maxWidth, quality, maxBytes] of [
    ["legacy", {}, 960, 70, 256 * 1024],
    ["HD", { maxWidth: 1920, quality: 75, frameCap: hd }, 1920, 75, 256 * 1024],
    ["byte budget", { frameCap: { ...hd, maxBytes: 96 * 1024 } }, 960, 70, 96 * 1024],
    ["10 fps", { frameCap: { ...hd, maxFps: 10 } }, 960, 70, 256 * 1024],
    ["8 fps", { frameCap: { ...hd, maxFps: 8 } }, 1440, 70, 256 * 1024],
  ] as const) {
    it(`bounds capture for ${label}`, async () => {
      const { actions, ref, capturedCalls } = createLiveFrameHarness();
      const frame = await actions.captureLiveFrame(ref, options);
      assert.ok(!("kind" in frame), JSON.stringify(frame));
      assert.deepEqual(capturedCalls, [{ maxWidth, quality, maxBytes }]);
      assert.equal(frame.width, maxWidth);
    });
  }

  it("refuses invalid caps and oversized legacy requests before capture", async () => {
    const { actions, ref, capturedCalls } = createLiveFrameHarness();
    const badCaps = [
      { dpr: 0 }, { dpr: 4 }, { dpr: Number.NaN },
      { maxWidth: 15 }, { maxWidth: 1921 },
      { maxBytes: 512 }, { maxBytes: 512 * 1024 },
      { maxFps: 0 }, { maxFps: 11 },
    ];
    for (const options of [{ maxWidth: 961 }, ...badCaps.map((frameCap) => ({ frameCap }))]) {
      const res = await actions.captureLiveFrame(ref, options);
      assert.ok("kind" in res && res.kind === "refused" && res.reason === "params_not_allowed", JSON.stringify(options));
    }
    assert.deepEqual(capturedCalls, []);
  });
});
