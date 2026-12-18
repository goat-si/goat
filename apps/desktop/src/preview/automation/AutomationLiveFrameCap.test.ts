// Fail-first (red->green) tests for G2-LVW-4 Desktop DPR-aware HD frameCap negotiation in AutomationActions.
import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { createAutomationActions, type ActionContext, type ActionTabRecord } from "./AutomationActions.ts";
import { createDeliverySessions } from "./DeliverySession.ts";
import { createSecretFence } from "./AutomationSecretFence.ts";
import type { DesktopPreviewTabState } from "../previewContracts.ts";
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
  const state = {
    tabId: runtimeTabId,
    navStatus: { kind: "Idle" },
    controller: "agent",
    canGoBack: false,
    canGoForward: false,
    audioMuted: false,
    zoomFactor: 1,
  } as unknown as DesktopPreviewTabState;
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

describe("G2-LVW-4 AutomationActions DPR-aware HD frameCap negotiation", () => {
  it("preserves backward-compatible 960px ceiling when frameCap is omitted", async () => {
    const { actions, ref, capturedCalls } = createLiveFrameHarness();
    const ok = await actions.captureLiveFrame!(ref, {});
    assert.ok(!("kind" in ok), `expected ok frame, got ${JSON.stringify(ok)}`);
    assert.deepEqual(capturedCalls.at(-1), { maxWidth: 960, quality: 70, maxBytes: 256 * 1024 });

    const refused = await actions.captureLiveFrame!(ref, { maxWidth: 961 });
    assert.equal("kind" in refused && refused.kind === "refused" ? refused.reason : "ok", "params_not_allowed");
  });

  it("negotiates DPR-aware HD maxWidth up to 1920px when frameCap is supplied", async () => {
    const { actions, ref, capturedCalls } = createLiveFrameHarness();
    const hd = await actions.captureLiveFrame!(
      ref,
      {
        maxWidth: 1920,
        quality: 75,
        frameCap: { dpr: 2, maxWidth: 1920, maxBytes: 256 * 1024, maxFps: 6 },
      } as Parameters<NonNullable<typeof actions.captureLiveFrame>>[1],
    );
    assert.ok(!("kind" in hd), `expected HD frame, got ${JSON.stringify(hd)}`);
    assert.deepEqual(capturedCalls.at(-1), { maxWidth: 1920, quality: 75, maxBytes: 256 * 1024 });
    assert.equal(hd.width, 1920);
  });

  it("strictly bounds HD negotiated width by byte budget and FPS budget", async () => {
    const { actions, ref, capturedCalls } = createLiveFrameHarness();

    // Constrained byte budget (<128 KiB) clamps HD width back to <= 960px.
    const lowBytes = await actions.captureLiveFrame!(
      ref,
      {
        frameCap: { dpr: 2, maxWidth: 1920, maxBytes: 96 * 1024, maxFps: 6 },
      } as Parameters<NonNullable<typeof actions.captureLiveFrame>>[1],
    );
    assert.ok(!("kind" in lowBytes), `expected clamped low-byte frame, got ${JSON.stringify(lowBytes)}`);
    assert.deepEqual(capturedCalls.at(-1), { maxWidth: 960, quality: 70, maxBytes: 96 * 1024 });

    // High FPS budget (10 fps) clamps width to <= 960px; 8 fps clamps to <= 1440px.
    const highFps = await actions.captureLiveFrame!(
      ref,
      {
        frameCap: { dpr: 2, maxWidth: 1920, maxBytes: 256 * 1024, maxFps: 10 },
      } as Parameters<NonNullable<typeof actions.captureLiveFrame>>[1],
    );
    assert.ok(!("kind" in highFps));
    assert.equal(capturedCalls.at(-1)?.maxWidth, 960);

    const midFps = await actions.captureLiveFrame!(
      ref,
      {
        frameCap: { dpr: 2, maxWidth: 1920, maxBytes: 256 * 1024, maxFps: 8 },
      } as Parameters<NonNullable<typeof actions.captureLiveFrame>>[1],
    );
    assert.ok(!("kind" in midFps));
    assert.equal(capturedCalls.at(-1)?.maxWidth, 1440);
  });

  it("refuses out-of-bounds or invalid frameCap fields fail-closed", async () => {
    const { actions, ref } = createLiveFrameHarness();
    for (const badCap of [
      { dpr: 0 },
      { dpr: 4 },
      { dpr: Number.NaN },
      { maxWidth: 15 },
      { maxWidth: 1921 },
      { maxBytes: 512 },
      { maxBytes: 512 * 1024 },
      { maxFps: 0 },
      { maxFps: 11 },
    ]) {
      const res = await actions.captureLiveFrame!(
        ref,
        { frameCap: badCap } as Parameters<NonNullable<typeof actions.captureLiveFrame>>[1],
      );
      assert.equal(
        "kind" in res && res.kind === "refused" ? res.reason : "ok",
        "params_not_allowed",
        `expected refusal for ${JSON.stringify(badCap)}`,
      );
    }
  });
});
