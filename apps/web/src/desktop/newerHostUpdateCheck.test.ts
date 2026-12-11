import { describe, expect, it, vi } from "vitest";
import { createNewerHostUpdateCheck } from "./newerHostUpdateCheck.ts";

describe("newer host update check", () => {
  it("only compares versions on the same release train", () => {
    const check = vi.fn();
    const stable = createNewerHostUpdateCheck("1.0.0", check);
    expect(stable("1.1.0-nightly.1")).toBe(false);
    const nightly = createNewerHostUpdateCheck("1.0.0-nightly.1", check);
    expect(nightly("1.1.0")).toBe(false);
    expect(nightly("1.0.0-nightly.2")).toBe(true);
    expect(check).toHaveBeenCalledTimes(1);
  });
});
