import { expect, it } from "vitest";
import { fitDeviceFrame } from "./deviceFrameLayout";

it("keeps legacy sizing and applies padding on both axes", () => {
  expect(fitDeviceFrame(0.5, 400, 600, 56)).toEqual({ width: 300, height: 600 });
  expect(fitDeviceFrame(0.5, 400, 600, 56, 16)).toEqual({ width: 284, height: 568 });
  expect(fitDeviceFrame(0.5, 40, 600, 56, 16)).toEqual({ width: 0, height: 0 });
});
