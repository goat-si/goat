import { describe, expect, it } from "vitest";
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
