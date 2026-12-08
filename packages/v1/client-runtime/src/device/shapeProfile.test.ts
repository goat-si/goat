import { describe, expect, it } from "vite-plus/test";
import { resolveDeviceShape } from "./shapeProfile.ts";

describe("physical device shape", () => {
  it("recognizes product identifiers even when the aspect suggests the other shape", () => {
    expect(resolveDeviceShape({ platform: "ios", name: "iPad16,6", portraitAspect: 0.45 }).id).toBe("ios-tablet");
    expect(resolveDeviceShape({ platform: "ios", name: "iPhone17,2", portraitAspect: 0.75 }).id).toBe("ios-phone");
  });
});
