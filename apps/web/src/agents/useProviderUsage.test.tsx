// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { FleetUsageFeed } from "@goat2/client";
import type { FleetMachineUsage } from "@goat2/contracts-rs";
import { HostProvider } from "../host/HostProvider.tsx";
import type { HostClient } from "../host/client.ts";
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

  it("isolates remote machine usage from local providers and local feed status", () => {
    const remoteMachine = { nodeId: "node-remote", name: "Mac Studio" };
    let feedState: FleetUsageFeed = {
      supported: true,
      live: true,
      machines: [
        {
          machine: remoteMachine,
          state: "online",
          lastSeenAt: "2026-11-30T10:00:00.000Z",
          providers: [
            {
              instanceId: "codex",
              driver: "codex",
              usage: {
                providerInstanceId: "codex",
                checkedAt: "2026-11-30T10:00:00.000Z",
                windows: [{ id: "5h", kind: "session", label: "5h", usedPercent: 12, resetsAt: "2026-11-30T15:00:00.000Z" }],
              },
            },
          ],
        } as FleetMachineUsage,
      ],
      refusal: null,
    };
    const listeners = new Set<(feed: FleetUsageFeed) => void>();
    const client = {
      watchFleetUsage: (cb: (feed: FleetUsageFeed) => void) => {
        listeners.add(cb);
        cb(feedState);
        return () => { listeners.delete(cb); };
      },
      setDocumentHidden: () => {},
    } as unknown as HostClient;

    let latest!: ReturnType<typeof useProviderUsage>;
    function Probe() {
      // Pass remote machine as second argument; local port has 35% used (65% left) on "codex".
      latest = (useProviderUsage as (sel: { instanceId: string; model: string } | null, machine?: typeof remoteMachine | null) => ReturnType<typeof useProviderUsage>)(
        { instanceId: "codex", model: "gpt-6-luna" },
        remoteMachine,
      );
      return null;
    }

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
    };
    act(() => {
      root.render(
        <HostProvider value={{ client, now: () => new Date("2026-11-30T10:00:00.000Z"), desktop: false, build: null }}>
          <ProvidersProvider port={fakePort("2026-11-30T15:00:00.000Z")}>
            <Probe />
          </ProvidersProvider>
        </HostProvider>,
      );
    });

    // Must show remote's 88% remaining (12% used), NEVER local's 65% remaining (35% used).
    expect(latest.state).toBe("value");
    expect(latest.remainingPercent).toBe(88);
    expect(latest.stale).toBe(false);

    // Offline remote machine with a cached reading must be marked stale even though local provider feed is live.
    act(() => {
      feedState = {
        ...feedState,
        machines: [
          {
            ...feedState.machines[0]!,
            state: "offline",
          },
        ],
      };
      for (const listener of listeners) listener(feedState);
    });
    expect(latest.stale).toBe(true);

    // Unsupported fleet feed must fail closed to unavailable rather than reading local providers.
    act(() => {
      feedState = { supported: false, live: false, machines: [], refusal: null };
      for (const listener of listeners) listener(feedState);
    });
    expect(latest.state).toBe("unavailable");
  });

  it("suppresses exhausted Free · Weekly on remote Pen 2 numbered/named Aside accounts (aside-2, aside-work)", () => {
    const remoteMachine = { nodeId: "node-remote", name: "Mac Studio" };
    const asideWindow = {
      id: "weekly",
      kind: "weekly" as const,
      label: "Free · Weekly",
      usedPercent: 100,
      exhausted: true,
      resetsAt: "2027-01-01T00:00:00.000Z",
    };
    const feedState: FleetUsageFeed = {
      supported: true,
      live: true,
      refusal: null,
      machines: [
        {
          machine: remoteMachine,
          state: "online",
          lastSeenAt: "2026-12-29T10:00:00.000Z",
          providers: [
            {
              instanceId: "aside-2",
              driver: "aside",
              usage: { providerInstanceId: "aside-2", checkedAt: "2026-12-29T10:00:00.000Z", windows: [asideWindow] },
            },
            {
              instanceId: "aside-work",
              driver: "aside",
              usage: { providerInstanceId: "aside-work", checkedAt: "2026-12-29T10:00:00.000Z", windows: [asideWindow] },
            },
          ],
        } as FleetMachineUsage,
      ],
    };
    const client = {
      watchFleetUsage: (cb: (feed: FleetUsageFeed) => void) => {
        cb(feedState);
        return () => {};
      },
      setDocumentHidden: () => {},
    } as unknown as HostClient;

    let latestAside2!: ReturnType<typeof useProviderUsage>;
    let latestAsideWork!: ReturnType<typeof useProviderUsage>;
    function Probe() {
      latestAside2 = useProviderUsage({ instanceId: "aside-2", model: "anthropic/claude-opus-5-6" }, remoteMachine);
      latestAsideWork = useProviderUsage({ instanceId: "aside-work", model: "anthropic/claude-opus-5-6" }, remoteMachine);
      return null;
    }

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
    };
    act(() => {
      root.render(
        <HostProvider value={{ client, now: () => new Date("2026-12-29T10:00:00.000Z"), desktop: false, build: null }}>
          <ProvidersProvider port={fakePort("2026-12-29T15:00:00.000Z")}>
            <Probe />
          </ProvidersProvider>
        </HostProvider>,
      );
    });

    expect(latestAside2.state).toBe("unknown");
    expect(latestAsideWork.state).toBe("unknown");
  });
});
