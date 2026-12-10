import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { MACOS_MAX_MINOS_VERSION } from "./verify-abi-floor.ts";

test("desktop requires macOS 13.5 and its ABI floor admits the shipped Node", () => {
  const build = readFileSync(new URL("../build-dev-app.sh", import.meta.url), "utf8");
  assert.match(build, /plist_set LSMinimumSystemVersion "13\.5" "\$INFO"/u);
  assert.deepEqual(MACOS_MAX_MINOS_VERSION, [13, 5]);
});

test("Windows release smoke tests launch each installed helper with bundled Node", () => {
  const workflow = readFileSync(new URL("../../.github/workflows/goat2-release.yml", import.meta.url), "utf8");
  const start = workflow.indexOf('cd "$install_dir/resources/engine-helper"');
  const end = workflow.indexOf('if [ "$ARCH" = x64 ]', start);
  assert.ok(start >= 0 && end > start);
  const smoke = workflow.slice(start, end);
  assert.match(smoke, /cd "\$install_dir\/resources\/engine-helper"/u);
  assert.match(smoke, /"\$install_dir\/resources\/node\/node\.exe" "\$install_dir\/resources\/forge-helper\/dist\/main\.js"/u);
  assert.equal((smoke.match(/\$install_dir\/resources\/node\/node\.exe/gu) ?? []).length, 2);
  assert.doesNotMatch(smoke, /ELECTRON_RUN_AS_NODE/u);
});
