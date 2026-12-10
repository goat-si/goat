// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ProvidersProvider } from "../providers/context.tsx";
import type { HostProviderPort } from "../providers/hostProviderPort.ts";
import { USAGE_FOCUS_COALESCE_MS, useProviderUsage } from "./useProviderUsage.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;
let originalVisibilityDescriptor: PropertyDescriptor | undefined;

function setVisibilityState(state: DocumentVisibilityState) {
  Object.defineProperty(document, "visibilityState", {
    configurable: true,
    get: () => state,
  });
}

function fakePort(resetsAt: string): HostProviderPort {
  const entries = [
    {
      instanceId: "codex",
      provider: "codex" as const,
      label: "Codex",
      enabled: true,
      status: "ready" as const,
      installed: true,
      models: [],
      usage: {
        providerInstanceId: "codex",
        checkedAt: "2026-11-30T10:00:00.000Z",
        windows: [
          {
            id: "5h",
            kind: "session" as const,
            label: "5h",
            usedPercent: 35,
            resetsAt,
          },
        ],
      },
    },
  ];
  return {
    subscribe: (listener: (list: unknown[]) => void) => {
      listener(entries);
      return () => {};
    },
    onRefused: () => () => {},
    watchState: (listener: (state: { status: "live" }) => void) => {
      listener({ status: "live" });
      return () => {};
    },
    call: vi.fn(),
    dispose: vi.fn(),
  } as unknown as HostProviderPort;
}

beforeEach(() => {
  vi.useFakeTimers();
  vi.setSystemTime(new Date("2026-11-30T10:00:00.000Z"));
  originalVisibilityDescriptor = Object.getOwnPropertyDescriptor(document, "visibilityState");
  setVisibilityState("visible");
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  if (originalVisibilityDescriptor) {
    Object.defineProperty(document, "visibilityState", originalVisibilityDescriptor);
  } else {
    delete (document as { visibilityState?: DocumentVisibilityState }).visibilityState;
  }
  vi.useRealTimers();
  document.body.innerHTML = "";
});

describe("useProviderUsage focus/visibility coalescing (Perf #14)", () => {
  it("ignores hidden visibilitychange and coalesces paired visibilitychange + focus bursts into one render", () => {
    let renders = 0;
    let latest!: ReturnType<typeof useProviderUsage>;
    function Probe() {
      renders += 1;
      latest = useProviderUsage({ instanceId: "codex", model: "gpt-6-luna" });
      return null;
    }

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    act(() => {
      root.render(
        createElement(ProvidersProvider, {
          port: fakePort("2026-11-30T10:05:00.000Z"),
          children: createElement(Probe),
        }),
      );
    });
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
    };

    const baselineRenders = renders;
    expect(latest.state).toBe("value");
    expect(latest.stale).toBe(false);

    // 1. Alt-tabbing away (visibilityState === "hidden") must NOT trigger a re-render.
    setVisibilityState("hidden");
    act(() => {
      document.dispatchEvent(new Event("visibilitychange"));
    });
    expect(renders).toBe(baselineRenders);

    // 2. Alt-tabbing back fires visibilitychange(visible) + focus within a few ms -> must coalesce into 1 render.
    setVisibilityState("visible");
    act(() => {
      document.dispatchEvent(new Event("visibilitychange"));
      vi.advanceTimersByTime(10);
      window.dispatchEvent(new Event("focus"));
    });
    expect(renders).toBe(baselineRenders + 1);

    // 3. Another rapid focus inside the coalesce window is still suppressed.
    act(() => {
      vi.advanceTimersByTime(USAGE_FOCUS_COALESCE_MS - 20);
      window.dispatchEvent(new Event("focus"));
    });
    expect(renders).toBe(baselineRenders + 1);

    // 4. Once past USAGE_FOCUS_COALESCE_MS, a new focus triggers one fresh render.
    act(() => {
      vi.advanceTimersByTime(25);
      window.dispatchEvent(new Event("focus"));
    });
    expect(renders).toBe(baselineRenders + 2);

    // 5. The resetsAt deadline timer still fires independently even right after a focus refresh.
    act(() => {
      vi.advanceTimersByTime(5 * 60 * 1000);
    });
    expect(latest.stale).toBe(true);
    expect(renders).toBe(baselineRenders + 3);
  });

  it("judges a new reading whose reset already passed against the time now, without waiting for a focus", () => {
    let latest!: ReturnType<typeof useProviderUsage>;
    function Probe() {
      latest = useProviderUsage({ instanceId: "codex", model: "gpt-6-luna" });
      return null;
    }
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    const show = (resetsAt: string) =>
      act(() => {
        root.render(createElement(ProvidersProvider, { port: fakePort(resetsAt), children: createElement(Probe) }));
      });
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
    };

    show("2026-11-30T10:05:00.000Z");
    expect(latest.stale).toBe(false);
    // The wall clock moves on with no timer firing and no focus; then the host sends a reading that reset at 10:06.
    vi.setSystemTime(new Date("2026-11-30T10:10:00.000Z"));
    show("2026-11-30T10:06:00.000Z");
    expect(latest.resetsAt).toBe("2026-11-30T10:06:00.000Z");
    expect(latest.stale).toBe(true);
  });
});
