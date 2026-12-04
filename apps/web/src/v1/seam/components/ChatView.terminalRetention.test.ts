// PERF-P1-04 (docs/lanes/goat2_perf_workers.md): terminal drawer retention. GOAT 2 keeps three recently shown
// threads' drawers mounted; a hidden thread whose terminal is running or typed into stays mounted past that, up to
// GOAT 1's own retention of ten (ChatView.logic.ts:103 @ 916b5ccc1b2).
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  MAX_HIDDEN_MOUNTED_ACTIVE_TERMINAL_THREADS,
  MAX_HIDDEN_MOUNTED_TERMINAL_THREADS,
  reconcileMountedTerminalThreadIds,
} from "./ChatView.logic";
import {
  activeTerminalThreads,
  markTerminalActivity,
  resetTerminalActivity,
  subscribeActiveTerminalThreads,
  TERMINAL_ACTIVITY_WINDOW_MS,
} from "../state/terminal";

const ids = (n: number) => Array.from({ length: n }, (_, i) => "t" + i);

describe("reconcileMountedTerminalThreadIds", () => {
  it("evicts the oldest idle hidden drawer past three", () => {
    // t0..t3 were shown in that order; t4 is open now.
    const next = reconcileMountedTerminalThreadIds({
      currentThreadIds: ids(4), openThreadIds: ids(5), activeThreadId: "t4", activeThreadTerminalOpen: true,
    });
    expect(next).toEqual(["t2", "t3", "t4"]);
  });

  it("keeps a hidden drawer whose terminal is running or typed into", () => {
    const next = reconcileMountedTerminalThreadIds({
      currentThreadIds: ids(4), openThreadIds: ids(5), activeThreadId: "t4", activeThreadTerminalOpen: true,
      protectedThreadIds: new Set(["t0"]),
    });
    expect(next).toEqual(["t0", "t2", "t3", "t4"]);
  });

  it("bounds protected drawers by GOAT 1's ten, keeping the most recent ones", () => {
    const current = ids(14);
    const next = reconcileMountedTerminalThreadIds({
      currentThreadIds: current, openThreadIds: [...current, "now"], activeThreadId: "now", activeThreadTerminalOpen: true,
      protectedThreadIds: new Set(current),
    });
    expect(MAX_HIDDEN_MOUNTED_ACTIVE_TERMINAL_THREADS).toBe(10);
    expect(next).toEqual([...current.slice(-9), "now"]);
    expect(next.length - 1).toBeGreaterThan(MAX_HIDDEN_MOUNTED_TERMINAL_THREADS);
  });

  it("drops a protected drawer whose thread no longer has its terminal open", () => {
    const next = reconcileMountedTerminalThreadIds({
      currentThreadIds: ids(4), openThreadIds: ["t1", "t2", "t3", "t4"], activeThreadId: "t4", activeThreadTerminalOpen: true,
      protectedThreadIds: new Set(["t0"]),
    });
    expect(next).toEqual(["t2", "t3", "t4"]);
  });
});

describe("terminal activity", () => {
  afterEach(() => { resetTerminalActivity(); vi.useRealTimers(); });

  it("names a thread active for two minutes after its last output or keystroke, and tells subscribers when it changes", () => {
    vi.useFakeTimers();
    const changes = vi.fn();
    const stop = subscribeActiveTerminalThreads(changes);
    markTerminalActivity("a");
    expect(activeTerminalThreads().has("a")).toBe(true);
    const published = activeTerminalThreads();
    markTerminalActivity("a");
    // More output in the window keeps the same set: no re-render per frame.
    expect(activeTerminalThreads()).toBe(published);
    expect(changes).toHaveBeenCalledTimes(1);
    vi.advanceTimersByTime(TERMINAL_ACTIVITY_WINDOW_MS - 1000);
    markTerminalActivity("a");
    vi.advanceTimersByTime(TERMINAL_ACTIVITY_WINDOW_MS - 1000);
    expect(activeTerminalThreads().has("a")).toBe(true);
    vi.advanceTimersByTime(2000);
    expect(activeTerminalThreads().has("a")).toBe(false);
    expect(changes).toHaveBeenCalledTimes(2);
    stop();
  });
});

