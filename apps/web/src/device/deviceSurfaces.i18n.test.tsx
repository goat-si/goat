// @vitest-environment jsdom
// Fixed device error translation and source-drift guard.
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { afterEach, beforeAll, beforeEach, expect, it } from "vitest";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";
import { DEVICE_ERROR_KEYS } from "./deviceErrorReader";
import { deviceErrorText } from "./deviceErrorText";

beforeAll(() => loadWebLocale("ko"));
beforeEach(() => {
  setWebLocaleForTest("ko");
});
afterEach(() => {
  setWebLocaleForTest(null);
});

it("translates each fixed device error, keeps other text, and matches the text its source still throws", () => {
  const web = resolve(import.meta.dirname, "..");
  const sources = ["state/device.ts", "state/deviceRequestError.ts", "../../../packages/goat2-client/runtime/device/duoControl.ts"]
    .map((file) => readFileSync(resolve(web, file), "utf8")).join("\n");
  for (const message of Object.keys(DEVICE_ERROR_KEYS)) {
    expect(sources, message).toContain(JSON.stringify(message));
    expect(deviceErrorText(message)).toMatch(/[가-힣]/);
  }
  expect(deviceErrorText("xcrun failed")).toBe("xcrun failed");
  setWebLocaleForTest("en");
  for (const message of Object.keys(DEVICE_ERROR_KEYS)) expect(deviceErrorText(message)).toBe(message);
});
