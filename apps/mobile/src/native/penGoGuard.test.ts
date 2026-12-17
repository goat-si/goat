import { afterEach, describe, expect, it, vi } from "vite-plus/test";

import {
  guardPenNativeLoad,
  isPenGoBlocked,
  PenGoBlockedError,
  penGoBlockedCalls,
  penGoBlockedReport,
  penNativeRequested,
  reportPenGoBlocked,
  resetPenGoGuardForTests,
} from "./penGoGuard";

afterEach(() => {
  delete process.env.EXPO_PUBLIC_GOAT_PEN_GO_BLOCKED;
  resetPenGoGuardForTests();
  vi.restoreAllMocks();
});

describe("Go-blocked diagnostic (mobile Pen L1-E)", () => {
  it("loads the real module and only marks the request when the build is not blocked", async () => {
    const real = { allowedRelays: vi.fn() };
    expect(penNativeRequested()).toBe(false);
    await expect(guardPenNativeLoad(async () => real)).resolves.toBe(real);
    expect(penNativeRequested()).toBe(true);
    expect(isPenGoBlocked()).toBe(false);
  });

  it("never loads the module in a blocked build and refuses, records and warns once per method", async () => {
    process.env.EXPO_PUBLIC_GOAT_PEN_GO_BLOCKED = "1";
    const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
    const load = vi.fn(async () => ({ allowedRelays: () => ["real"] }));
    const Pen = await guardPenNativeLoad(load);
    // Not a thenable: awaiting the loader resolves to the stand-in itself.
    expect(load).not.toHaveBeenCalled();
    expect("then" in Pen).toBe(false);
    expect(typeof Pen.allowedRelays).toBe("function");
    expect(() => Pen.allowedRelays()).toThrow(PenGoBlockedError);
    expect(() => Pen.allowedRelays()).toThrow("Go Pen call allowedRelays refused");
    expect(() => (Pen as unknown as { lanCandidates(): unknown }).lanCandidates()).toThrow(PenGoBlockedError);
    expect(penGoBlockedCalls().map((call) => call.method)).toEqual(["allowedRelays", "allowedRelays", "lanCandidates"]);
    expect(warn.mock.calls.map(([line]) => line)).toEqual([
      "[pen-go-blocked] allowedRelays (1 total)",
      "[pen-go-blocked] lanCandidates (3 total)",
    ]);
    expect(penNativeRequested()).toBe(true);
  });

  it("reports unreadable native evidence as unknown, never as none", () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
    expect(penGoBlockedReport(null)).toEqual({ js: [], native: null });
    reportPenGoBlocked(null);
    reportPenGoBlocked(["relayList", "dial x2"]);
    expect(warn.mock.calls.map(([line]) => line)).toEqual([
      "[pen-go-blocked] report js=0 [] native=unknown",
      "[pen-go-blocked] report js=0 [] native=2 [relayList,dial x2]",
    ]);
  });
});
