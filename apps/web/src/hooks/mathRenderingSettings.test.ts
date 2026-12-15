// @vitest-environment jsdom
import { afterEach, expect, it, vi } from "vitest";
import { __resetClientSettingsForTests, getClientSettings, updateClientSettings } from "./useSettings";

const key = "goat2:v1-client-settings";

afterEach(() => {
  vi.restoreAllMocks();
  localStorage.removeItem(key);
  __resetClientSettingsForTests();
});

it.each([null, {}, { mathRenderingEnabled: false }, { mathRenderingEnabled: true },
  { mathRenderingVersion: 1, mathRenderingEnabled: "false" }])(
  "enables math on first read of %j and keeps later choices across reloads", async (legacy) => {
    if (legacy) localStorage.setItem(key, JSON.stringify({ ...legacy, language: "ko" }));
    const previous = localStorage.getItem(key);
    __resetClientSettingsForTests();
    expect(getClientSettings().mathRenderingEnabled).toBe(true);
    expect(localStorage.getItem(key)).toBe(previous);
    expect(await updateClientSettings({ mathRenderingEnabled: false })).toBe(true);
    __resetClientSettingsForTests();
    expect(getClientSettings().mathRenderingEnabled).toBe(false);
    expect(getClientSettings()).not.toHaveProperty("mathRenderingVersion");
    if (legacy) expect(getClientSettings().language).toBe("ko");
    expect(await updateClientSettings({ notificationMode: "off" })).toBe(true);
    __resetClientSettingsForTests();
    expect(getClientSettings().mathRenderingEnabled).toBe(false);
    expect(await updateClientSettings({ mathRenderingEnabled: true })).toBe(true);
    __resetClientSettingsForTests();
    expect(getClientSettings().mathRenderingEnabled).toBe(true);
  },
);

it("does not overwrite another tab's opt-out with a cached default", async () => {
  expect(getClientSettings().mathRenderingEnabled).toBe(true);
  localStorage.setItem(key, JSON.stringify({ mathRenderingVersion: 1, mathRenderingEnabled: false }));
  expect(await updateClientSettings({ notificationMode: "off" })).toBe(true);
  __resetClientSettingsForTests();
  expect(getClientSettings().mathRenderingEnabled).toBe(false);
});

it("keeps the previous choice when the settings write fails", async () => {
  expect(await updateClientSettings({ mathRenderingEnabled: false })).toBe(true);
  const saved = localStorage.getItem(key);
  vi.spyOn(Storage.prototype, "setItem").mockImplementationOnce(() => { throw new Error("quota"); });
  expect(await updateClientSettings({ mathRenderingEnabled: true })).toBe(false);
  expect(getClientSettings().mathRenderingEnabled).toBe(false);
  expect(localStorage.getItem(key)).toBe(saved);
});
