import assert from "node:assert/strict";
import { it } from "node:test";
import { systemSettingsUrl, SYSTEM_SETTINGS_URLS } from "./systemSettings.ts";

it("maps only named system panes", () => {
  for (const [pane, url] of Object.entries(SYSTEM_SETTINGS_URLS)) assert.equal(systemSettingsUrl(pane), url);
  for (const pane of ["__proto__", "toString", "unknown", SYSTEM_SETTINGS_URLS.accessibility, null]) assert.equal(systemSettingsUrl(pane), null);
});
