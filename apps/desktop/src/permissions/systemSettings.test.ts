import assert from "node:assert/strict";
import { it } from "node:test";
import { openPermissionGuide, openSystemSettings, systemSettingsUrl, SYSTEM_SETTINGS_URLS } from "./systemSettings.ts";

it("maps only named system panes", () => {
  for (const [pane, url] of Object.entries(SYSTEM_SETTINGS_URLS)) assert.equal(systemSettingsUrl(pane), url);
  for (const pane of ["__proto__", "toString", "unknown", SYSTEM_SETTINGS_URLS.accessibility, null]) assert.equal(systemSettingsUrl(pane), null);
});

it("only opens an allowed pane for a trusted main frame on macOS", async () => {
  const opened: string[] = [];
  const deps = { trustedInvoke: (event: { trusted: boolean; guest: boolean }) => event.trusted && !event.guest, platform: "darwin", openExternal: async (url: string) => { opened.push(url); } };
  assert.equal(await openSystemSettings({ trusted: false, guest: false }, "accessibility", deps), false);
  assert.equal(await openSystemSettings({ trusted: true, guest: true }, "accessibility", deps), false);
  assert.equal(await openSystemSettings({ trusted: true, guest: false }, "accessibility", { ...deps, platform: "linux" }), false);
  assert.equal(await openSystemSettings({ trusted: true, guest: false }, "unknown", deps), false);
  assert.deepEqual(opened, []);
  assert.equal(await openSystemSettings({ trusted: true, guest: false }, "accessibility", deps), true);
  assert.deepEqual(opened, [SYSTEM_SETTINGS_URLS.accessibility]);
});

// Adapted from GOAT 1 apps/desktop/src/ipc/methods/window.ts:330-346 @ 916b5ccc1b2.
it("shows the guide only after opening either supported pane", async () => {
  const calls: string[] = [];
  const deps = { trustedInvoke: () => true, platform: "darwin", openExternal: async () => {}, showGuide: async (pane: "accessibility" | "screen-recording") => { calls.push(pane); } };
  for (const pane of ["accessibility", "screen-recording", "microphone", "unknown"]) await openSystemSettings({}, pane, deps);
  assert.deepEqual(calls, ["accessibility", "screen-recording"]);
});

it("guide IPC allows only the two panes from a trusted macOS frame", async () => {
  const calls: string[] = [];
  const deps = { trustedInvoke: (event: { trusted: boolean }) => event.trusted, platform: "darwin", openExternal: async (url: string) => { calls.push(url); }, showGuide: async (pane: "accessibility" | "screen-recording") => { calls.push(pane); } };
  assert.equal(await openPermissionGuide({ trusted: false }, "accessibility", deps), false);
  assert.equal(await openPermissionGuide({ trusted: true }, "microphone", deps), false);
  assert.equal(await openPermissionGuide({ trusted: true }, "accessibility", { ...deps, platform: "linux" }), false);
  assert.deepEqual(calls, []);
  assert.equal(await openPermissionGuide({ trusted: true }, "screen-recording", deps), true);
  assert.deepEqual(calls, [SYSTEM_SETTINGS_URLS["screen-recording"], "screen-recording"]);
});
