// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vite-plus/test";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const appStateListeners = vi.hoisted(() => new Set<(state: string) => void>());

vi.mock("react-native", () => ({
  AppState: {
    currentState: "active",
    addEventListener: (_event: string, listener: (state: string) => void) => {
      appStateListeners.add(listener);
      return { remove: () => appStateListeners.delete(listener) };
    },
  },
}));
vi.mock("./query", () => ({ useEnvironmentQuery: () => ({ data: null, error: null, isPending: false }) }));
vi.mock("./terminal", () => ({ terminalEnvironment: {} }));
vi.mock("./session", () => ({ useEnvironmentScope: () => false }));

import { useTerminalWakeReconnect } from "./use-terminal-session";

const roots: Array<ReturnType<typeof createRoot>> = [];
afterEach(async () => {
  appStateListeners.clear();
  for (const root of roots.splice(0)) await act(() => root.unmount());
});

interface HarnessProps {
  readonly enabled: boolean;
  readonly isEnvironmentReady: boolean;
  readonly isRunning: boolean;
  readonly status: "starting" | "running" | "exited" | "error" | "closed";
  readonly byteCursor: number;
  readonly generation: number;
  readonly restartVersion: number;
  readonly resumeConfirmedVersion: number;
  readonly hostTerminalId?: string;
  readonly cursorEpoch?: number;
  readonly onWakeProbe: (d: { after: number; gapMs: number; reason: "clock-jump" | "foreground" }) => Promise<boolean>;
  readonly writeLive: (data: string) => Promise<boolean>;
}

function mountHook(initial: HarnessProps) {
  let latest!: ReturnType<typeof useTerminalWakeReconnect>;
  function Probe(props: HarnessProps) {
    latest = useTerminalWakeReconnect(props);
    return null;
  }
  const container = document.createElement("div");
  const root = createRoot(container);
  roots.push(root);
  const render = async (props: HarnessProps) => {
    await act(async () => {
      root.render(<Probe {...props} />);
    });
  };
  return { render, get: () => latest };
}

it("keeps holding queued input after wake nudge until same host+epoch confirms resume", async () => {
  const written: string[] = [];
  const probes: number[] = [];
  const base: HarnessProps = {
    enabled: true,
    isEnvironmentReady: true,
    isRunning: true,
    status: "running",
    byteCursor: 512,
    generation: 1,
    restartVersion: 0,
    resumeConfirmedVersion: 1,
    hostTerminalId: "pty-1",
    cursorEpoch: 7,
    onWakeProbe: async ({ after }) => {
      probes.push(after);
      return false;
    },
    writeLive: async (data) => {
      written.push(data);
      return true;
    },
  };
  const h = mountHook(base);
  await h.render(base);

  // Trigger background -> foreground wake: retry nudge does NOT prematurely flush.
  await act(async () => {
    for (const l of appStateListeners) l("background");
    for (const l of appStateListeners) l("active");
  });
  expect(probes).toEqual([512]);
  expect(h.get().reconnecting).toBe(true);

  // Typing during hold queues without writing to unconfirmed link.
  await act(async () => {
    expect(await h.get().sendInput("ls\r")).toBe(true);
  });
  expect(written).toEqual([]);
  expect(h.get().queuedInputCount).toBe(1);

  // Transient disconnect (status transiently closed while offline) preserves queued input.
  await h.render({ ...base, isEnvironmentReady: false, isRunning: false, status: "closed" });
  expect(h.get().queuedInputCount).toBe(1);
  expect(written).toEqual([]);

  // Transport reconnects and host confirms terminal_resume on SAME hostTerminalId + cursorEpoch 7.
  await h.render({
    ...base,
    isEnvironmentReady: true,
    isRunning: true,
    status: "running",
    resumeConfirmedVersion: 2,
  });
  expect(written).toEqual(["ls\r"]);
  expect(h.get().reconnecting).toBe(false);
  expect(h.get().queuedInputCount).toBe(0);
});

it("discards queued input when cursorEpoch changes on the same hostTerminalId (7 -> 8)", async () => {
  const written: string[] = [];
  const base: HarnessProps = {
    enabled: true,
    isEnvironmentReady: false,
    isRunning: true,
    status: "running",
    byteCursor: 100,
    generation: 1,
    restartVersion: 0,
    resumeConfirmedVersion: 1,
    hostTerminalId: "pty-1",
    cursorEpoch: 7,
    onWakeProbe: async () => false,
    writeLive: async (data) => {
      written.push(data);
      return true;
    },
  };
  const h = mountHook(base);
  await h.render(base);

  await act(async () => {
    await h.get().sendInput("B");
  });
  expect(h.get().queuedInputCount).toBe(1);
  const tokenBefore = h.get().getTargetToken();

  // Same hostTerminalId "pty-1", but cursorEpoch changed 7 -> 8: queued "B" must NEVER reach epoch 8.
  await h.render({
    ...base,
    isEnvironmentReady: true,
    generation: 2,
    cursorEpoch: 8,
    resumeConfirmedVersion: 2,
  });
  expect(written).toEqual([]);
  expect(h.get().queuedInputCount).toBe(0);
  expect(h.get().getTargetToken()).not.toBe(tokenBefore);
});

it("stops the 2s wake timer immediately when backgrounded (0 background timers) and restarts on active", async () => {
  vi.useFakeTimers();
  try {
    const base: HarnessProps = {
      enabled: true,
      isEnvironmentReady: true,
      isRunning: true,
      status: "running",
      byteCursor: 10,
      generation: 1,
      restartVersion: 0,
      resumeConfirmedVersion: 1,
      hostTerminalId: "pty-1",
      cursorEpoch: 1,
      onWakeProbe: async () => false,
      writeLive: async () => true,
    };
    const h = mountHook(base);
    await h.render(base);
    expect(vi.getTimerCount()).toBe(1);

    await act(async () => {
      for (const l of appStateListeners) l("background");
    });
    expect(vi.getTimerCount()).toBe(0);

    await act(async () => {
      for (const l of appStateListeners) l("active");
    });
    expect(vi.getTimerCount()).toBe(1);
  } finally {
    vi.useRealTimers();
  }
});
