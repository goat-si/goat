import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { MACOS_MAX_MINOS_VERSION } from "./verify-abi-floor.ts";

test("desktop requires macOS 13.5 and its ABI floor admits the shipped Node", () => {
  const build = readFileSync(new URL("../build-dev-app.sh", import.meta.url), "utf8");
  assert.match(build, /plist_set LSMinimumSystemVersion "13\.5" "\$INFO"/u);
  assert.deepEqual(MACOS_MAX_MINOS_VERSION, [13, 5]);
});

test("Windows release smoke tests start no retired Node helper", () => {
  // Forge Step 6B and Node Exit EH-2 retired the forge and engine helpers; their stand-ins in server archives only
  // satisfy older updaters and are never started.
  for (const file of ["goat2-release.yml", "goat2-windows-release.yml"]) {
    const workflow = readFileSync(new URL(`../../.github/workflows/${file}`, import.meta.url), "utf8");
    assert.doesNotMatch(workflow, /resources\/(?:forge|engine)-helper/u, file);
    assert.doesNotMatch(workflow, /stage-(?:forge|engine)-helper\.sh/u, file);
  }
});
