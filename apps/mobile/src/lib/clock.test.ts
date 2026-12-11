import { canSnooze } from "@goat2/client-runtime/state/thread-settled";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";

const appStateMock = vi.hoisted(() => ({
  currentState: "active" as string,
  listeners: new Set<(next: string) => void>(),
}));

vi.mock("react-native", () => ({
  AppState: {
    get currentState() {
      return appStateMock.currentState;
    },
    addEventListener: (_event: string, listener: (next: string) => void) => {
      appStateMock.listeners.add(listener);
      return { remove: () => appStateMock.listeners.delete(listener) };
    },
  },
  AccessibilityInfo: {
    addEventListener: () => ({ remove: () => {} }),
    isReduceMotionEnabled: () => Promise.resolve(false),
  },
}));

import { minuteTickToEpochMs, useNowAfter, useNowMinuteMs } from "./clock";

function SnoozeClock(props: { deadlineMs: number; latestUserMessageAt: string }) {
  const nowMs = useNowAfter(props.deadlineMs);
  const snoozable = canSnooze(
    {
      latestUserMessageAt: props.latestUserMessageAt,
      hasPendingApprovals: false,
      hasPendingUserInput: false,
    },
    { now: new Date(nowMs).toISOString() },
  );
  return createElement(
    "div",
    null,
    createElement("output", null, nowMs),
    createElement("button", { disabled: !snoozable }, "Snooze"),
  );
}

it("advances the compiled clock and enables snooze after the queued-start grace expires", async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  vi.useFakeTimers();
  const latestUserMessageAt = "2026-06-01T03:00:00.000Z";
  const mountedAtMs = Date.parse(latestUserMessageAt);
  const deadlineMs = Date.parse("2026-06-01T03:02:00.001Z");
  vi.setSystemTime(mountedAtMs);
  const container = document.createElement("div");
  const root = createRoot(container);
  try {
    await act(async () =>
      root.render(createElement(SnoozeClock, { deadlineMs, latestUserMessageAt })),
    );
    expect(container.querySelector("output")?.textContent).toBe(String(mountedAtMs));
    expect(container.querySelector("button")?.disabled).toBe(true);

    act(() => vi.advanceTimersByTime(120_000));
    expect(container.querySelector("button")?.disabled).toBe(true);

    act(() => vi.advanceTimersByTime(1));
    expect(container.querySelector("output")?.textContent).toBe(String(deadlineMs));
    expect(container.querySelector("button")?.disabled).toBe(false);
  } finally {
    await act(async () => root.unmount());
    vi.useRealTimers();
  }
});

describe("minuteTickToEpochMs", () => {
  it("reads the minute tick as UTC regardless of the device timezone", () => {
    expect(minuteTickToEpochMs("2026-10-26T02:14")).toBe(Date.UTC(2026, 9, 26, 2, 14));
  });
});

describe("useNowMinuteMs gating", () => {
  it("pauses 60s re-renders when disabled and snaps to fresh wall-clock time when re-enabled", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    vi.useFakeTimers();
    vi.setSystemTime(Date.UTC(2026, 9, 26, 2, 14, 0));
    let renders = 0;
    function ClockProbe(props: { readonly enabled: boolean }) {
      renders += 1;
      const nowMs = useNowMinuteMs(props.enabled);
      return createElement("output", null, nowMs);
    }
    const container = document.createElement("div");
    const root = createRoot(container);
    try {
      await act(async () => root.render(createElement(ClockProbe, { enabled: false })));
      expect(renders).toBe(1);
      const initialOut = container.querySelector("output")?.textContent;
      expect(initialOut).toBe(String(Date.UTC(2026, 9, 26, 2, 14)));

      // Advancing 3 minutes while disabled must trigger ZERO re-renders.
      act(() => vi.advanceTimersByTime(180_000));
      expect(renders).toBe(1);

      // Re-enabling snaps immediately to the current minute.
      await act(async () => root.render(createElement(ClockProbe, { enabled: true })));
      expect(container.querySelector("output")?.textContent).toBe(
        String(Date.UTC(2026, 9, 26, 2, 17)),
      );

      // Backgrounding pauses minute ticks; returning to foreground snaps to current minute.
      const rendersBeforeBackground = renders;
      await act(async () => {
        appStateMock.currentState = "background";
        for (const listener of appStateMock.listeners) listener("background");
      });
      const rendersWhileBackgrounded = renders;
      act(() => vi.advanceTimersByTime(180_000));
      expect(renders).toBe(rendersWhileBackgrounded);
      expect(rendersWhileBackgrounded).toBeGreaterThanOrEqual(rendersBeforeBackground);

      await act(async () => {
        appStateMock.currentState = "active";
        for (const listener of appStateMock.listeners) listener("active");
      });
      expect(container.querySelector("output")?.textContent).toBe(
        String(Date.UTC(2026, 9, 26, 2, 20)),
      );
    } finally {
      appStateMock.currentState = "active";
      appStateMock.listeners.clear();
      await act(async () => root.unmount());
      vi.useRealTimers();
    }
  });
});
