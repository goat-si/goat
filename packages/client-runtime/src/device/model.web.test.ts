// The web adaptation's tests (moved from the deleted apps/web/src/v1/packages/client-runtime copy, devlog
// 2026-12-08-v1-packages-mirror-cleanup-phase3); GOAT 1's own cases stay in the sibling .test.ts file.
import { describe, expect, it } from "vite-plus/test";
import { resolveDeviceModelId } from "./model.ts";

describe("modern iPhone model mapping", () => {
  it("maps GOAT Dev iPhone and modern simulator names while excluding older or non-iOS devices", () => {
    expect(resolveDeviceModelId("ios", "GOAT Dev iPhone")).toBe("iphone-18-pro");
    expect(resolveDeviceModelId("ios", "GOAT Dev iPhone Max")).toBe("iphone-18-pro-max");
    expect(resolveDeviceModelId("ios", "iPhone Air")).toBe("iphone-18-pro");
    expect(resolveDeviceModelId("ios", "iPhone 17")).toBe("iphone-18-pro");
    expect(resolveDeviceModelId("ios", "iPhone 17 Pro")).toBe("iphone-18-pro");
    expect(resolveDeviceModelId("ios", "iPhone 17 Pro Max")).toBe("iphone-18-pro-max");
    expect(resolveDeviceModelId("ios", "iPhone 17e")).toBe("iphone-18-pro");
    expect(resolveDeviceModelId("ios", "iPhone 19 Plus")).toBe("iphone-18-pro-max");
    expect(resolveDeviceModelId("ios", "iPhone SE")).toBeNull();
    expect(resolveDeviceModelId("ios", "iPhone SE (3rd generation)")).toBeNull();
    expect(resolveDeviceModelId("ios", "iPhone 8")).toBeNull();
    expect(resolveDeviceModelId("android", "iPhone 17 Pro")).toBeNull();
  });
});

describe("physical and tablet models", () => {
  it("matches iPads and modern iPhone product identifiers, but excludes legacy home buttons", () => {
    for (const name of ["GOAT Dev iPad", "iPad Pro 11-inch (M4)", "iPad Air", "iPad mini", "iPad (A16)", "iPad (10th generation)", "iPad16,6"]) {
      expect(resolveDeviceModelId("ios", name), name).toBe("ipad-pro-13-m5");
    }
    for (const name of ["iPhone14,3", "iPhone14,8", "iPhone15,3", "iPhone15,5", "iPhone16,2", "iPhone17,2", "iPhone17,4", "iPhone18,2", "iPhone18,4"]) {
      expect(resolveDeviceModelId("ios", name), name).toBe("iphone-18-pro-max");
    }
    expect(resolveDeviceModelId("ios", "iPhone17,1")).toBe("iphone-18-pro");
    for (const name of ["iPhone8,4", "iPhone10,1", "iPhone12,8", "iPhone14,6"]) expect(resolveDeviceModelId("ios", name), name).toBeNull();
    expect(resolveDeviceModelId("android", "iPad16,6")).toBeNull();
  });
});
