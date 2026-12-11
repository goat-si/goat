import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { spawnSync } from "node:child_process";
import { lstat, mkdtemp, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { writeLegacyBrowserHelperStandIns, writeLegacyEngineHelperStandIns, writeLegacyForgeHelperStandIns } from "./package-platform-release.ts";
import { requiredServerArchiveEntries } from "./release-types.ts";
import path from "node:path";
import { describe, it } from "node:test";
import { fileURLToPath } from "node:url";
import {
  LEGACY_BROWSER_HELPER_ENTRIES,
  LEGACY_ENGINE_HELPER_ENTRIES,
  LEGACY_FORGE_HELPER_ENTRIES,
  legacyUpdateCompatEntries,
  CUA_DRIVER_BUNDLE_PLATFORMS,
  GOAT2_LINUX_CUA_BINARIES,
  GOAT2_LINUX_CUA_ENTRIES,
  GOAT2_WINDOWS_CUA_ENTRIES,
  isCuaDriverBundled,
  parseIncludeLinuxCuaEnv,
  serverCuaDriverBinaries,
  serverCuaDriverEntries,
} from "./server-archive-layout.ts";

describe("WL-202 server-archive-layout Linux CUA bundling toggle", () => {
  it("keeps Linux CUA disabled by default so existing glibc 2.28 floor checks stay intact", () => {
    assert.deepEqual(CUA_DRIVER_BUNDLE_PLATFORMS, ["windows"]);
    assert.equal(isCuaDriverBundled("windows"), true);
    assert.equal(isCuaDriverBundled("linux"), false);
    assert.equal(isCuaDriverBundled("macos"), false);

    assert.deepEqual(serverCuaDriverEntries("windows"), GOAT2_WINDOWS_CUA_ENTRIES);
    assert.deepEqual(serverCuaDriverBinaries("windows"), GOAT2_WINDOWS_CUA_ENTRIES);
    assert.deepEqual(serverCuaDriverEntries("linux"), []);
    assert.deepEqual(serverCuaDriverBinaries("linux"), []);
    assert.deepEqual(serverCuaDriverEntries("macos"), []);
    assert.deepEqual(serverCuaDriverBinaries("macos"), []);
  });

  it("cleanly toggles Linux CUA entries and binaries when includeLinuxCua is explicitly enabled", () => {
    const optIn = { includeLinuxCua: true } as const;
    assert.equal(isCuaDriverBundled("linux", optIn), true);
    assert.deepEqual(serverCuaDriverEntries("linux", optIn), GOAT2_LINUX_CUA_ENTRIES);
    assert.deepEqual(serverCuaDriverBinaries("linux", optIn), GOAT2_LINUX_CUA_BINARIES);
    assert.deepEqual(GOAT2_LINUX_CUA_BINARIES, ["cua-driver", "cua-cursor-theme"]);

    // Windows and macOS behavior remain unchanged under the Linux opt-in flag
    assert.equal(isCuaDriverBundled("windows", optIn), true);
    assert.deepEqual(serverCuaDriverEntries("windows", optIn), GOAT2_WINDOWS_CUA_ENTRIES);
    assert.equal(isCuaDriverBundled("macos", optIn), false);
    assert.deepEqual(serverCuaDriverEntries("macos", optIn), []);
  });

  it("parses GOAT2_BUNDLE_LINUX_CUA strictly (defaults to false)", () => {
    assert.equal(parseIncludeLinuxCuaEnv({}), false);
    assert.equal(parseIncludeLinuxCuaEnv({ GOAT2_BUNDLE_LINUX_CUA: "" }), false);
    assert.equal(parseIncludeLinuxCuaEnv({ GOAT2_BUNDLE_LINUX_CUA: "0" }), false);
    assert.equal(parseIncludeLinuxCuaEnv({ GOAT2_BUNDLE_LINUX_CUA: "false" }), false);
    assert.equal(parseIncludeLinuxCuaEnv({ GOAT2_BUNDLE_LINUX_CUA: "yes" }), false);
    assert.equal(parseIncludeLinuxCuaEnv({ GOAT2_BUNDLE_LINUX_CUA: "1" }), true);
    assert.equal(parseIncludeLinuxCuaEnv({ GOAT2_BUNDLE_LINUX_CUA: "true" }), true);
    assert.equal(parseIncludeLinuxCuaEnv({ GOAT2_BUNDLE_LINUX_CUA: " TRUE " }), true);
  });
});

describe("build-goat2-server-archive.sh release parity", () => {
  it("builds goat2-host with --features goat2-host/semantic-onnx-dynamic for glibc 2.28 safety", () => {
    const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
    const scriptPath = path.join(repoRoot, "scripts", "build-goat2-server-archive.sh");
    const script = readFileSync(scriptPath, "utf8");
    const cargoBuildLine = script
      .split("\n")
      .find((line) => line.includes("cargo build") && line.includes("goat2-host"));
    assert.ok(cargoBuildLine, "expected cargo build invocation for goat2-host");
    assert.match(
      cargoBuildLine,
      /--features\s+goat2-host\/semantic-onnx-dynamic\b/,
      `expected --features goat2-host/semantic-onnx-dynamic in: ${cargoBuildLine}`,
    );
  });
});

describe("NE-3 legacy browser archive compatibility", () => {
  it("keeps the retired browser helper for old updaters on every supported target", async () => {
    for (const [platform, arch] of [["linux", "x64"], ["linux", "arm64"], ["darwin", "arm64"], ["windows", "x64"], ["windows", "arm64"]] as const) {
      for (const entry of LEGACY_BROWSER_HELPER_ENTRIES) {
        assert.ok(legacyUpdateCompatEntries(platform, arch).includes(entry));
        assert.ok(!requiredServerArchiveEntries(platform, arch).includes(entry));
      }
    }
    const dir = await mkdtemp(join(tmpdir(), "retired-browser-"));
    try {
      await writeLegacyBrowserHelperStandIns(dir);
      assert.deepEqual(JSON.parse(await readFile(join(dir, "browser-helper/package.json"), "utf8")), { name: "@goat2/browser-helper-retired", private: true });
      assert.ok((await lstat(join(dir, "browser-helper/node_modules/.retired"))).isFile());
      const child = spawnSync(process.execPath, [join(dir, "browser-helper/dist/main.js")], { encoding: "utf8" });
      assert.equal(child.status, 1);
      assert.equal(child.stderr, "the browser helper is retired\n");
    } finally { await rm(dir, { recursive: true, force: true }); }
  });
});

describe("EH-2 legacy engine archive compatibility", () => {
  it("keeps the retired engine helper for old updaters on every supported target", async () => {
    for (const [platform, arch] of [["linux", "x64"], ["linux", "arm64"], ["darwin", "arm64"], ["windows", "x64"], ["windows", "arm64"]] as const) {
      for (const entry of LEGACY_ENGINE_HELPER_ENTRIES) {
        assert.ok(legacyUpdateCompatEntries(platform, arch).includes(entry));
        assert.ok(!requiredServerArchiveEntries(platform, arch).includes(entry));
      }
    }
    const dir = await mkdtemp(join(tmpdir(), "retired-engine-"));
    try {
      await writeLegacyEngineHelperStandIns(dir);
      assert.deepEqual(JSON.parse(await readFile(join(dir, "engine-helper/package.json"), "utf8")), { name: "@goat2/engine-helper-retired", private: true });
      assert.ok((await lstat(join(dir, "engine-helper/node_modules/.retired"))).isFile());
      const child = spawnSync(process.execPath, [join(dir, "engine-helper/dist/main.js")], { encoding: "utf8" });
      assert.equal(child.status, 1);
      assert.equal(child.stderr, "the engine helper is retired\n");
    } finally { await rm(dir, { recursive: true, force: true }); }
  });
});

describe("Step 6B legacy forge archive compatibility", () => {
  it("ships inert stand-ins for old updaters on every target", async () => {
    for (const [platform, arch] of [["linux", "x64"], ["linux", "arm64"], ["darwin", "arm64"], ["windows", "x64"], ["windows", "arm64"]] as const) {
      for (const entry of LEGACY_FORGE_HELPER_ENTRIES) {
        assert.ok(legacyUpdateCompatEntries(platform, arch).includes(entry));
        assert.ok(!requiredServerArchiveEntries(platform, arch).includes(entry));
      }
    }
    const dir = await mkdtemp(join(tmpdir(), "retired-forge-"));
    try {
      await writeLegacyForgeHelperStandIns(dir);
      assert.deepEqual(JSON.parse(await readFile(join(dir, "forge-helper/package.json"), "utf8")), { name: "@goat2/forge-helper-retired", private: true });
      assert.ok((await lstat(join(dir, "forge-helper/node_modules/.retired"))).isFile());
      const child = spawnSync(process.execPath, [join(dir, "forge-helper/dist/main.js")], { encoding: "utf8" });
      assert.equal(child.status, 1);
      assert.equal(child.stderr, "the forge helper is retired\n");
    } finally { await rm(dir, { recursive: true, force: true }); }
  });
});
