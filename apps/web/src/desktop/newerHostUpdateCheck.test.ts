import { describe, expect, it, vi } from "vitest";
import { createNewerHostUpdateCheck } from "./newerHostUpdateCheck.ts";

describe("newer host update check", () => {
  it("orders different core versions across channels and leaves one core on two trains unordered", () => {
    const check = vi.fn();
    const stable = createNewerHostUpdateCheck("1.0.0", check);
    expect(stable("1.0.0-nightly.20261201.1")).toBe(false);
    expect(stable("1.1.0-nightly.1")).toBe(true);
    const nightly = createNewerHostUpdateCheck("1.0.0-nightly.1", check);
    expect(nightly("1.0.0")).toBe(false);
    expect(nightly("1.1.0")).toBe(true);
    expect(nightly("1.0.0-nightly.2")).toBe(true);
    expect(check).toHaveBeenCalledTimes(3);
  });
});
