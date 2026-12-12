import { expect, it } from "vitest";
import { sparklinePath } from "./fleetTelemetry";

it("keeps sparkline gaps and scaling", () => {
  expect(sparklinePath([], 100, 20, 10, 4)).toBe("");
  expect(sparklinePath([0, null, 10], 100, 20, 10, 3)).toBe("M0 20M100 0");
});
