import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { allowsSpeculativeLoad, createHoverIntent, HOVER_PREFETCH_DELAY_MS, type ConnectionHints } from "./hoverPrefetch";

describe("allowsSpeculativeLoad", () => {
  it("refuses Save-Data, cellular links and effective 3G or slower", () => {
    expect(allowsSpeculativeLoad({ saveData: true, effectiveType: "4g", type: "wifi" })).toBe(false);
    expect(allowsSpeculativeLoad({ type: "cellular", effectiveType: "4g" })).toBe(false);
    for (const effectiveType of ["slow-2g", "2g", "3g"]) expect(allowsSpeculativeLoad({ effectiveType })).toBe(false);
  });

  it("loads on fast connections and where the browser has no Network Information API", () => {
    expect(allowsSpeculativeLoad(undefined)).toBe(true);
    expect(allowsSpeculativeLoad(null)).toBe(true);
    expect(allowsSpeculativeLoad({})).toBe(true);
    expect(allowsSpeculativeLoad({ saveData: false, effectiveType: "4g", type: "wifi" })).toBe(true);
    expect(allowsSpeculativeLoad({ type: "ethernet" })).toBe(true);
  });
});

describe("createHoverIntent", () => {
  let connection: ConnectionHints | undefined;
  beforeEach(() => {
    vi.useFakeTimers();
    connection = undefined;
  });
  afterEach(() => {
    vi.useRealTimers();
  });
  const intent = (load: () => void) => createHoverIntent(load, { connection: () => connection });

  it("loads once the pointer rested for 120 ms, not before", () => {
    expect(HOVER_PREFETCH_DELAY_MS).toBe(120);
    const load = vi.fn();
    const hover = intent(load);
    hover.start();
    vi.advanceTimersByTime(119);
    expect(load).not.toHaveBeenCalled();
    vi.advanceTimersByTime(1);
    expect(load).toHaveBeenCalledTimes(1);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("drops the load when the pointer leaves before 120 ms", () => {
    const load = vi.fn();
    const hover = intent(load);
    hover.start();
    vi.advanceTimersByTime(100);
    hover.cancel();
    vi.advanceTimersByTime(1_000);
    expect(load).not.toHaveBeenCalled();
    expect(vi.getTimerCount()).toBe(0);
  });

  it("keeps one timer while the pointer moves inside (repeated starts do not restart or double it)", () => {
    const load = vi.fn();
    const hover = intent(load);
    hover.start();
    vi.advanceTimersByTime(80);
    hover.start();
    expect(vi.getTimerCount()).toBe(1);
    vi.advanceTimersByTime(40);
    expect(load).toHaveBeenCalledTimes(1);
  });

  it("arms nothing on Save-Data or cellular, and drops a load whose connection turned slow meanwhile", () => {
    const load = vi.fn();
    const hover = intent(load);
    connection = { saveData: true };
    hover.start();
    expect(vi.getTimerCount()).toBe(0);
    connection = { type: "cellular" };
    hover.start();
    expect(vi.getTimerCount()).toBe(0);
    connection = { effectiveType: "4g" };
    hover.start();
    connection = { effectiveType: "3g" };
    vi.advanceTimersByTime(HOVER_PREFETCH_DELAY_MS);
    expect(load).not.toHaveBeenCalled();
  });

  it("clears its pending timer when the control leaves the page (ref cleanup)", () => {
    const load = vi.fn();
    const hover = intent(load);
    const cleanup = hover.ref(null);
    hover.start();
    expect(vi.getTimerCount()).toBe(1);
    cleanup();
    expect(vi.getTimerCount()).toBe(0);
    vi.advanceTimersByTime(1_000);
    expect(load).not.toHaveBeenCalled();
  });
});
