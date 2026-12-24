import assert from "node:assert/strict";
import { mkdtemp, readdir, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, it } from "node:test";
import { packDirectoryToAsar } from "../../apps/desktop/scripts/pack-app-asar.ts";
import { verifyDesktopFuses } from "./desktop-fuses.ts";
import { packagePlatformRelease, parsePackagePlatformArgs } from "./package-platform-release.ts";
import { seedCrossPlatformRepo, TEST_BUILD_VERSION } from "./release-test-fixtures.ts";
import type { CommandRunner } from "./release-types.ts";
import { buildMinimalNsisPeBuffer } from "./verify-binary-format.ts";

// package-platform-release.ts --windows-stage-dir: the seam the opt-in SignPath signing uses to sign the fused desktop
// exe and rebuild the installer around it (docs/operations/windows-signpath.md).
const TEST_SHA = "a1b2c3d4e5f60718293a4b5c6d7e8f9012345678";
const NIGHTLY_VERSION = "0.2.0-nightly.20261203.1";

describe("packagePlatformRelease --windows-stage-dir", () => {
  it("keeps the Windows stage and installer.nsi in --windows-stage-dir so a signing step can rebuild the installer", async () => {
    const work = await mkdtemp(join(tmpdir(), "goat2-pkg-win-stage-"));
    try {
      const { repoRoot, binDir, electronDist, pubKeyFile, serverRuntimeDir } = await seedCrossPlatformRepo(work, "windows", "x64");
      const stageDir = join(work, "ws");
      let nsiSeen = "";
      const runner: CommandRunner = async (program, args, options) => {
        if (program === process.execPath && args[0]?.endsWith("pack-app-asar.ts")) packDirectoryToAsar(args[1] ?? "", args[2] ?? "");
        else if (program === "pwsh") await writeFile(options?.env?.["GOAT2_ZIP_DST"] ?? "", "PK-zip");
        else if (program === "makensis") {
          nsiSeen = args[0] ?? "";
          const outMatch = /OutFile "([^"]+)"/u.exec(await readFile(nsiSeen, "utf8"));
          if (outMatch?.[1]) await writeFile(outMatch[1], buildMinimalNsisPeBuffer("x86"));
        }
        return { exitCode: 0, stdout: "", stderr: "" };
      };
      const options = {
        platform: "windows", arch: "x64", channel: "nightly", version: NIGHTLY_VERSION, sha: TEST_SHA, binDir,
        outputDir: join(work, "out"), publicKeyFile: pubKeyFile, repoRoot, electronDist, serverRuntimeDir,
        buildVersion: TEST_BUILD_VERSION, windowsStageDir: stageDir,
      } as const;
      const res = await packagePlatformRelease(options, runner);

      // Tests stage fake binaries, so no prepare run; the CLI asks for one (prepare-compile-cache.ts).
      assert.equal(res.compileCache, null);
      assert.equal(nsiSeen, join(stageDir, "installer.nsi"));
      const nsi = await readFile(nsiSeen, "utf8");
      assert.ok(nsi.includes(`File /r "${join(stageDir, "app")}\\*.*"`), "the kept script packs the kept app folder");
      assert.ok(nsi.includes(`OutFile "${res.desktopPackagePath ?? ""}"`), "and writes the published setup exe");
      assert.deepEqual(
        (await verifyDesktopFuses("windows", join(stageDir, "app"), join(stageDir, "app", "GOAT 2 (Nightly).exe"))).issues,
        [],
        "the kept desktop exe is the fused one NSIS packed",
      );
      assert.ok((await readdir(join(stageDir, "app", "resources", "bin"))).includes("goat2-host.exe"));
      const uninstallHelper = await readFile(join(stageDir, "app", "resources", "goat2-uninstall-close.ps1"), "utf8");
      assert.ok(uninstallHelper.includes("goat2-host.exe"), "the packed uninstaller helper scopes the host process");
      // No Node runtime in the desktop app (no Node helper ships; the server zip keeps its own).
      assert.ok(!(await readdir(join(stageDir, "app", "resources"))).includes("node"), "the desktop app ships no Node runtime");
      assert.doesNotMatch(nsi, /resources\\node\\/u);
      assert.match(nsi, /StrCpy \$R0 "\$INSTDIR\\resources\\goat2-uninstall-close\.ps1"\n {2}Call un\.goat2_delete/u);

      await assert.rejects(() => packagePlatformRelease(options, runner), /--windows-stage-dir must be empty or missing/u);
      await assert.rejects(
        () => packagePlatformRelease({ ...options, platform: "linux", windowsStageDir: join(work, "linux-stage") }, runner),
        /only for a Windows desktop package/u,
      );
      assert.equal(
        parsePackagePlatformArgs([
          "--platform", "windows", "--arch", "x64", "--channel", "nightly", "--version", NIGHTLY_VERSION, "--sha", TEST_SHA,
          "--bin-dir", binDir, "--output-dir", "out", "--server-runtime-dir", serverRuntimeDir, "--windows-stage-dir", stageDir,
        ]).windowsStageDir,
        stageDir,
      );
      const cliArgs = [
        "--platform", "windows", "--arch", "x64", "--channel", "nightly", "--version", NIGHTLY_VERSION, "--sha", TEST_SHA,
        "--bin-dir", binDir, "--output-dir", "out", "--server-runtime-dir", serverRuntimeDir,
      ];
      assert.equal(parsePackagePlatformArgs(cliArgs).compileCache, "prepare", "the release packager ships a prepared compile cache");
      assert.equal(parsePackagePlatformArgs([...cliArgs, "--compile-cache", "skip"]).compileCache, "skip");
      assert.throws(() => parsePackagePlatformArgs([...cliArgs, "--compile-cache", "maybe"]), /--compile-cache must be prepare or skip/u);
    } finally {
      await rm(work, { recursive: true, force: true });
    }
  });
});
