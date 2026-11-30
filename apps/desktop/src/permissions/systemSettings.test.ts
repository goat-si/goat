import assert from "node:assert/strict";
import { it } from "node:test";
import { openSystemSettings, systemSettingsUrl, SYSTEM_SETTINGS_URLS } from "./systemSettings.ts";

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
