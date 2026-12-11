import { describe, expect, it } from "vitest";
import { olderHostWarning } from "./olderHostWarning.ts";

describe("older attached service host", () => {
  it.each([
    ["1.2.0", "1.3.0", "service", true],
    ["1.4.0", "1.3.0", "service", false],
    ["1.3.0", "1.3.0", "service", false],
    ["unknown", "1.3.0", "service", false],
    ["1.2.0", "unknown", "service", false],
    ["1.2.0", "1.3.0", "app", false],
    // A different core version orders across channels; one core on two trains has no order.
    ["1.2.0-nightly.1", "1.3.0", "service", true],
    ["1.2.0", "1.3.0-nightly.1", "service", true],
    ["1.3.0-nightly.20261201.1", "1.3.0", "service", false],
    ["1.3.0", "1.3.0-nightly.20261201.1", "service", false],
  ])("compares %s to %s for %s", (host, app, owner, expected) => {
    expect(olderHostWarning(host, app, owner)).toBe(expected);
  });
});
