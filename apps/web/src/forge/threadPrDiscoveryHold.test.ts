// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  holdThreadPrDiscovery,
  isThreadPrDiscoveryHeld,
  releaseThreadPrDiscovery,
  resetThreadPrDiscoveryHoldForTests,
} from "./threadPrDiscoveryHold.ts";

afterEach(() => {
  vi.restoreAllMocks();
  resetThreadPrDiscoveryHoldForTests();
});

describe("thread PR discovery hold", () => {
  it("keeps an unlink's hold for this session when storage is full", () => {
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new DOMException("quota", "QuotaExceededError");
    });
    holdThreadPrDiscovery("t-full");
    expect(isThreadPrDiscoveryHeld("t-full")).toBe(true);
    releaseThreadPrDiscovery("t-full");
    expect(isThreadPrDiscoveryHeld("t-full")).toBe(false);
  });

  it("sees a hold another tab wrote", () => {
    window.localStorage.setItem("goat2.threadPr.discoveryHeld.v1", JSON.stringify(["t-other-tab"]));
    expect(isThreadPrDiscoveryHeld("t-other-tab")).toBe(true);
  });
});
