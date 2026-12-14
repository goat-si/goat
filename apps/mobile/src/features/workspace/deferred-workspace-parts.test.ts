import { describe, expect, it, vi } from "vite-plus/test";
import {
  resetWorkspaceTabPreloadsForTests,
  scheduleWorkspaceTabPreload,
} from "./workspace-tab-preload";

describe("scheduleWorkspaceTabPreload", () => {
  it("schedules once per tab, deduplicates concurrent calls, cancels cleanly, and isolates load errors", () => {
    resetWorkspaceTabPreloadsForTests();
    const callbacks = new Map<number, () => void>();
    let nextId = 0;
    const requestIdle = vi.fn((cb: () => void) => {
      const id = ++nextId;
      callbacks.set(id, cb);
      return id;
    });
    const cancelIdle = vi.fn((id: number) => {
      callbacks.delete(id);
    });
    const preload = vi.fn();

    // Cancel before idle runs -> never preloads, allows a later schedule.
    const cancelFirst = scheduleWorkspaceTabPreload("bots", preload, requestIdle, cancelIdle);
    expect(requestIdle).toHaveBeenCalledTimes(1);
    cancelFirst();
    expect(cancelIdle).toHaveBeenCalledTimes(1);
    expect(preload).not.toHaveBeenCalled();

    // Schedule again; duplicate call while scheduled is ignored.
    scheduleWorkspaceTabPreload("bots", preload, requestIdle, cancelIdle);
    scheduleWorkspaceTabPreload("bots", preload, requestIdle, cancelIdle);
    expect(requestIdle).toHaveBeenCalledTimes(2);
    for (const cb of [...callbacks.values()]) cb();
    expect(preload).toHaveBeenCalledTimes(1);

    // Already preloaded -> never schedules again.
    scheduleWorkspaceTabPreload("bots", preload, requestIdle, cancelIdle);
    expect(requestIdle).toHaveBeenCalledTimes(2);

    // Errors thrown during idle preload are swallowed so idle never crashes the app.
    const throwingPreload = vi.fn(() => {
      throw new Error("boom");
    });
    callbacks.clear();
    scheduleWorkspaceTabPreload("threads", throwingPreload, requestIdle, cancelIdle);
    expect(() => {
      for (const cb of [...callbacks.values()]) cb();
    }).not.toThrow();
    expect(throwingPreload).toHaveBeenCalledTimes(1);
  });
});
