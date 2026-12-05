import { describe, expect, it } from "vitest";
import { deviceKeyboard, deviceModel, DEVICE_MODEL_SOURCES_URL } from "./deviceModels";

describe("device model assets", () => {
  it.each([
    ["iPhone 18 Pro", "iphone-18-pro"],
    ["iPhone 18 Pro Max", "iphone-18-pro-max"],
    ["iPhone17,2", "iphone-18-pro-max"],
    ["iPhone Duo", "iphone-duo"],
    ["GOAT Dev iPad", "ipad-pro-13-m5"],
    ["iPad Pro 13-inch (M5)", "ipad-pro-13-m5"],
    ["iPad Air 13-inch (M3)", "ipad-pro-13-m5"],
    ["iPad mini (A17 Pro)", "ipad-pro-13-m5"],
    ["iPad16,6", "ipad-pro-13-m5"],
  ])("resolves %s to %s", (name, id) => {
    expect(deviceModel("ios", name)).toMatchObject({ id, url: expect.stringContaining(`${id}.glb`) });
  });
  it.each(["iPhone SE", "iPhone14,6"])("does not model %s", (name) => {
    expect(deviceModel("ios", name)).toBeNull();
  });
  it("maps tablet keyboards and excludes phones and Android", () => {
    for (const name of ["GOAT Dev iPad", "iPad Pro 13-inch (M5)", "iPad16,6"]) {
      expect(deviceKeyboard("ios", name)).toMatchObject({ id: "ipad-pro-13-m5-magic-keyboard", url: expect.stringContaining(".glb") });
    }
    expect(deviceKeyboard("ios", "iPhone 18 Pro")).toBeNull();
    expect(deviceModel("android", "Pixel Fold")).toBeNull();
    expect(deviceKeyboard("android", "Pixel Fold")).toBeNull();
    expect(DEVICE_MODEL_SOURCES_URL.length).toBeGreaterThan(0);
  });
});
