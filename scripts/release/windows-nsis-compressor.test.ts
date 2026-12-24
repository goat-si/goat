import assert from "node:assert/strict";
import { it } from "node:test";
import { buildWindowsNsisScript } from "./package-platform-release.ts";

const baseParams = {
  appName: "GOAT 2 (Nightly)",
  exeName: "GOAT 2 (Nightly).exe",
  version: "0.1.0-nightly.20261206.1",
  arch: "x64",
  stageDir: "C:\\stage\\app",
  outputExePath: "C:\\out\\setup.exe",
  uninstallInventory: { files: ["GOAT 2 (Nightly).exe"], dirs: [] },
} as const;

it("uses fast solid zlib compression for nightly Windows NSIS installers and solid lzma for stable", () => {
  const nightlyNsi = buildWindowsNsisScript({ ...baseParams, channel: "nightly" });
  assert.match(nightlyNsi, /^SetCompressor \/SOLID zlib$/m);
  assert.doesNotMatch(nightlyNsi, /^SetCompressor \/SOLID lzma$/m);

  const stableNsi = buildWindowsNsisScript({
    ...baseParams,
    appName: "GOAT 2",
    exeName: "GOAT 2.exe",
    version: "0.1.0",
    channel: "stable",
  });
  assert.match(stableNsi, /^SetCompressor \/SOLID lzma$/m);
  assert.doesNotMatch(stableNsi, /^SetCompressor \/SOLID zlib$/m);
});
