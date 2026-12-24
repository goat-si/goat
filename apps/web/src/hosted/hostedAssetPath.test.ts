import { expect, it } from "vitest";
import { normalizeHostedAssetPath } from "./hostedBlobCache.ts";

it("lets a hosted window show a theme's background image, and no other appearance route", () => {
  const path = "/api/appearance/themes/custom-paper/background?v=abc";
  expect(normalizeHostedAssetPath(path)).toBe(path);
  expect(normalizeHostedAssetPath("/api/appearance/themes/../../secrets")).toBeNull();
  expect(normalizeHostedAssetPath("/api/appearance/other")).toBeNull();
});
