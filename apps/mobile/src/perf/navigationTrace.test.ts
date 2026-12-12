import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

vi.mock("../lib/rootNavigation", () => ({ rootNavigationRef: {} }));

import { attachNavigationPerfTrace } from "./navigationTrace";
import { exportPerfReport, setPerfTracingEnabled } from "./perfTrace";

type Listener = (event: { readonly data: Record<string, unknown> }) => void;

function fakeNavigation(initialRoute: string) {
  const listeners = new Map<string, Set<Listener>>();
  let routes = [{ name: initialRoute }];
  const emit = (type: string, data: Record<string, unknown>) => {
    for (const listener of listeners.get(type) ?? []) listener({ data });
  };
  return {
    navigation: {
      isReady: () => true,
      getRootState: () => ({ index: routes.length - 1, routes }),
      addListener: (type: string, listener: Listener) => {
        const set = listeners.get(type) ?? new Set<Listener>();
        set.add(listener);
        listeners.set(type, set);
        return () => set.delete(listener);
      },
    },
    listenerCount: () => [...listeners.values()].reduce((total, set) => total + set.size, 0),
    dispatch: (type: string, noop = false) => emit("__unsafe_action__", { action: { type }, noop }),
    commit: (names: ReadonlyArray<string>) => {
      routes = names.map((name) => ({ name }));
      emit("state", { state: { index: routes.length - 1, routes } });
    },
  };
}

let fakeNow = 0;
const frames: Array<() => void> = [];
const nextFrame = (callback: () => void) => {
  frames.push(callback);
};
const paint = (atMs: number) => {
  fakeNow = atMs;
  for (const callback of frames.splice(0)) callback();
};

beforeEach(() => {
  fakeNow = 0;
  frames.length = 0;
  vi.spyOn(performance, "now").mockImplementation(() => fakeNow);
  setPerfTracingEnabled(true);
});

afterEach(() => {
  setPerfTracingEnabled(false);
  vi.restoreAllMocks();
});

function attach(initialRoute = "Home") {
  const fake = fakeNavigation(initialRoute);
  const detach = attachNavigationPerfTrace(fake.navigation as never, nextFrame);
  return { ...fake, detach };
}

describe("navigation perf trace", () => {
  it("measures Home -> Thread (NAV-04), Thread -> GoatBot (NAV-02) and GoatBot -> Thread (NAV-03)", () => {
    const nav = attach();
    fakeNow = 100;
    nav.dispatch("SELECT_WORKSPACE_DETAIL");
    fakeNow = 104;
    nav.commit(["Home", "Thread"]);
    paint(130);
    fakeNow = 200;
    nav.dispatch("NAVIGATE");
    nav.commit(["Home", "Thread", "GoatBot"]);
    paint(212);
    fakeNow = 300;
    nav.dispatch("PUSH");
    nav.commit(["Home", "Thread", "GoatBot", "Thread"]);
    paint(318);
    const { metrics } = exportPerfReport();
    expect(metrics["NAV-04"]).toMatchObject({ count: 1, p50: 30 });
    expect(metrics["NAV-02"]).toMatchObject({ count: 1, p50: 12 });
    expect(metrics["NAV-03"]).toMatchObject({ count: 1, p50: 18 });
    expect(metrics["route:thread"]).toMatchObject({ count: 2 });
    expect(metrics["route:bot"]).toMatchObject({ count: 1 });
  });

  it("ignores back pops, no-op actions, params-only commits and the mount commit", () => {
    const nav = attach("Thread");
    nav.commit(["Thread"]);
    nav.dispatch("NAVIGATE", true);
    nav.commit(["Home"]);
    nav.dispatch("POP");
    nav.commit(["Home"]);
    nav.dispatch("SET_PARAMS");
    nav.commit(["Home"]);
    nav.dispatch("NAVIGATE");
    nav.commit(["Home"]);
    paint(50);
    expect(frames).toHaveLength(0);
    expect(Object.keys(exportPerfReport().metrics).filter((name) => name.startsWith("route:"))).toEqual([]);
  });

  it("keeps the tap's first action and drops a pending action older than a second", () => {
    const nav = attach();
    fakeNow = 10;
    nav.dispatch("NAVIGATE");
    fakeNow = 15;
    nav.dispatch("PUSH");
    nav.commit(["Home", "GoatBot"]);
    paint(40);
    expect(exportPerfReport().metrics["NAV-02"]).toMatchObject({ count: 1, p50: 30 });

    fakeNow = 1_000;
    nav.dispatch("NAVIGATE");
    fakeNow = 2_500;
    nav.commit(["Home", "GoatBot", "Settings"]);
    paint(2_510);
    expect(exportPerfReport().metrics["route:settings"]).toBeUndefined();
  });

  it("records nothing while tracing is off and removes both listeners on detach", () => {
    setPerfTracingEnabled(false);
    const nav = attach();
    nav.dispatch("NAVIGATE");
    nav.commit(["Home", "Thread"]);
    expect(frames).toHaveLength(0);
    expect(nav.listenerCount()).toBe(2);
    nav.detach();
    expect(nav.listenerCount()).toBe(0);
  });
});
