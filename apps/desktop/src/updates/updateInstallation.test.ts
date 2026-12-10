// Adapted from apps/desktop/src/updates/updateInstallation.test.ts:1-37 @ 916b5ccc1b2.
import { test } from "node:test";
import { strict as assert } from "node:assert";
import { classifyDesktopUpdateInstallation, getDesktopUpdateInstallationMessage } from "./updateInstallation.ts";
const writable = { platform: "darwin", appBundlePath: "/Applications/GOAT.app", bundleWritable: true, parentWritable: true, readOnlyVolume: false };
test("classifies installation constraints and describes recovery", () => {
  assert.equal(classifyDesktopUpdateInstallation(writable), null);
  assert.equal(classifyDesktopUpdateInstallation({ ...writable, appBundlePath: "/private/var/AppTranslocation/a/GOAT.app", readOnlyVolume: true }), "translocated");
  assert.equal(classifyDesktopUpdateInstallation({ ...writable, readOnlyVolume: true }), "read-only-volume");
  assert.equal(classifyDesktopUpdateInstallation({ ...writable, parentWritable: false }), "needs-admin");
  assert.equal(classifyDesktopUpdateInstallation({ ...writable, platform: "linux", parentWritable: false }), "needs-admin");
  assert.equal(classifyDesktopUpdateInstallation({ ...writable, platform: "linux", parentWritable: true, bundleWritable: true }), null);
  for (const reason of ["translocated", "read-only-volume", "needs-admin"] as const) assert.match(getDesktopUpdateInstallationMessage(reason), /servers? this app connects to/i);
});
