import { describe, expect, it } from "vitest";

import { imageMimeType } from "./image.ts";

describe("imageMimeType", () => {
  it("never promotes an SVG attachment to a provider image", () => {
    for (const mimeType of [
      "image/svg+xml",
      "IMAGE/SVG+XML; charset=utf-8",
      "",
      "application/octet-stream",
    ]) {
      expect(imageMimeType({ name: "diagram.SVG", mimeType })).toBeNull();
    }
  });
});
