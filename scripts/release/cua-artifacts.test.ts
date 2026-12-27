import assert from "node:assert/strict";
import { mkdir, mkdtemp, readdir, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, it } from "node:test";
import { verifyCuaDriverFiles } from "./cua-artifacts.ts";
import { packagePlatformRelease } from "./package-platform-release.ts";
import { gzipHelp, releaseTarInputs, seedCrossPlatformRepo, TEST_BUILD_VERSION } from "./release-test-fixtures.ts";
import { CUA_DRIVER_BUNDLE_PLATFORMS } from "./server-archive-layout.ts";
import { GOAT2_LINUX_CUA_ENTRIES, GOAT2_WINDOWS_CUA_ENTRIES, requiredServerArchiveEntries, serverCuaDriverEntries, type CommandRunner } from "./release-types.ts";
import { buildMinimalElfBuffer, buildMinimalPeBuffer } from "./verify-binary-format.ts";

const TEST_SHA = "a1b2c3d4e5f60718293a4b5c6d7e8f9012345678";
const NIGHTLY_VERSION = "0.2.0-nightly.20261203.1";
const refuseCommands: CommandRunner = async (program, args) => {
  throw new Error(`unexpected command ${program} ${args.join(" ")}`);
};

async function seedLinuxCuaTree(binDir: string, elf: Buffer): Promise<void> {
  await mkdir(join(binDir, "wayland-helper", "winrects@cua"), { recursive: true });
  await writeFile(join(binDir, "cua-driver"), elf, { mode: 0o755 });
  await writeFile(join(binDir, "cua-cursor-theme"), elf, { mode: 0o755 });
  await writeFile(join(binDir, "wayland-helper", "install.sh"), "#!/usr/bin/env sh\n", { mode: 0o755 });
  await writeFile(join(binDir, "wayland-helper", "winrects@cua", "metadata.json"), '{"uuid":"winrects@cua"}\n');
  await writeFile(join(binDir, "wayland-helper", "winrects@cua", "extension.js"), "// ext\n");
}

describe("packagePlatformRelease cua-driver pieces", () => {
  it("bundles no CUA driver files on Linux (glibc 2.28 floor) and needs no --cua-driver-dir there", async () => {
    const work = await mkdtemp(join(tmpdir(), "goat2-pkg-cua-linux-"));
    try {
      const { repoRoot, binDir, serverRuntimeDir, pubKeyFile } = await seedCrossPlatformRepo(work, "linux", "x64");
      assert.deepEqual(CUA_DRIVER_BUNDLE_PLATFORMS, ["windows"]);
      assert.deepEqual(serverCuaDriverEntries("linux"), []);
      assert.equal(requiredServerArchiveEntries("linux", "x64").some((rel) => rel.startsWith("cua-") || rel.startsWith("wayland-helper/")), false);
      const options = {
        platform: "linux", arch: "x64", channel: "nightly", version: NIGHTLY_VERSION, sha: TEST_SHA,
        binDir, outputDir: join(work, "out"), repoRoot, serverRuntimeDir, hostOnly: true, publicKeyFile: pubKeyFile,
      } as const;
      // The seeded runtime dir still holds the Linux CUA files: the packager must leave them out.
      let staged: string[] = [];
      const runner: CommandRunner = async (program, args) => {
        if (program === "gzip") return gzipHelp;
        if (program !== "tar" || args[0] !== "-cf") throw new Error(`unexpected command ${program} ${args.join(" ")}`);
        const { parent, stem } = releaseTarInputs(args);
        staged = await readdir(join(parent, stem), { recursive: true });
        await writeFile(args[1] ?? "", "fake-tar");
        return { exitCode: 0, stdout: "", stderr: "" };
      };
      await packagePlatformRelease({ ...options, cuaDriverDir: join(work, "no-such-cua-driver-dir") }, runner);
      assert.ok(staged.includes("goat2-host"), staged.join(", "));
      assert.deepEqual(staged.filter((rel) => /cua-driver|cua-cursor-theme|wayland-helper/u.test(rel)), []);
    } finally {
      await rm(work, { recursive: true, force: true });
    }
  });

  it("stages all Linux CUA entries when GOAT2_BUNDLE_LINUX_CUA=1 is explicitly set", async () => {
    const work = await mkdtemp(join(tmpdir(), "goat2-pkg-cua-linux-optin-"));
    const prevEnv = process.env["GOAT2_BUNDLE_LINUX_CUA"];
    process.env["GOAT2_BUNDLE_LINUX_CUA"] = "1";
    try {
      const { repoRoot, binDir, serverRuntimeDir, pubKeyFile } = await seedCrossPlatformRepo(work, "linux", "x64");
      let staged: string[] = [];
      const runner: CommandRunner = async (program, args) => {
        if (program === "gzip") return gzipHelp;
        if (program !== "tar" || args[0] !== "-cf") throw new Error(`unexpected command ${program} ${args.join(" ")}`);
        const { parent, stem } = releaseTarInputs(args);
        staged = (await readdir(join(parent, stem), { recursive: true })).map((p) => p.replaceAll("\\", "/"));
        await writeFile(args[1] ?? "", "fake-tar");
        return { exitCode: 0, stdout: "", stderr: "" };
      };
      await packagePlatformRelease({
        platform: "linux", arch: "x64", channel: "nightly", version: NIGHTLY_VERSION, sha: TEST_SHA,
        binDir, outputDir: join(work, "out"), repoRoot, serverRuntimeDir, hostOnly: true, publicKeyFile: pubKeyFile,
      }, runner);
      for (const rel of GOAT2_LINUX_CUA_ENTRIES) {
        assert.ok(staged.includes(rel), `expected ${rel} in staged Linux archive: ${staged.join(", ")}`);
      }
    } finally {
      if (prevEnv === undefined) delete process.env["GOAT2_BUNDLE_LINUX_CUA"];
      else process.env["GOAT2_BUNDLE_LINUX_CUA"] = prevEnv;
      await rm(work, { recursive: true, force: true });
    }
  });

  it("refuses a Windows server archive without cua-driver-uia.exe", async () => {
    const work = await mkdtemp(join(tmpdir(), "goat2-pkg-cua-win-"));
    try {
      const { repoRoot, binDir, electronDist, pubKeyFile, serverRuntimeDir } = await seedCrossPlatformRepo(work, "windows", "arm64");
      await rm(join(serverRuntimeDir, "cua-driver-uia.exe"));
      await assert.rejects(
        () => packagePlatformRelease({
          platform: "windows", arch: "arm64", channel: "stable", version: "1.0.0", sha: TEST_SHA,
          binDir, outputDir: join(work, "out"), publicKeyFile: pubKeyFile, repoRoot, electronDist, serverRuntimeDir, buildVersion: TEST_BUILD_VERSION,
        }, refuseCommands),
        /cua-driver-uia\.exe/u,
      );
    } finally {
      await rm(work, { recursive: true, force: true });
    }
  });
});

describe("verifyCuaDriverFiles", () => {
  it("expects no CUA files on Linux: a tree with or without them passes with no driver and no problems", async () => {
    const work = await mkdtemp(join(tmpdir(), "goat2-verify-cua-linux-"));
    try {
      const run = async () => {
        const problems: string[] = [];
        const checks: string[] = [];
        const ok = await verifyCuaDriverFiles({ binDir: work, label: "cli", prefix: "", platform: "linux", arch: "x64", problems, checks });
        return { ok, problems, checks };
      };
      assert.deepEqual(await run(), { ok: false, problems: [], checks: [] });
      await seedLinuxCuaTree(work, buildMinimalElfBuffer("arm64"));
      assert.deepEqual(await run(), { ok: false, problems: [], checks: [] });
    } finally {
      await rm(work, { recursive: true, force: true });
    }
  });

  it("verifies Linux CUA entries and ELF arch when GOAT2_BUNDLE_LINUX_CUA=1 is set", async () => {
    const work = await mkdtemp(join(tmpdir(), "goat2-verify-cua-linux-optin-"));
    const prevEnv = process.env["GOAT2_BUNDLE_LINUX_CUA"];
    process.env["GOAT2_BUNDLE_LINUX_CUA"] = "1";
    try {
      await seedLinuxCuaTree(work, buildMinimalElfBuffer("x64"));
      const problems: string[] = [];
      const checks: string[] = [];
      assert.equal(await verifyCuaDriverFiles({ binDir: work, label: "cli", prefix: "", platform: "linux", arch: "x64", problems, checks }), true);
      assert.deepEqual(problems, []);
      assert.ok(checks.some((c) => c.includes("cua-driver ELF arch (x64)")));
      assert.ok(checks.some((c) => c.includes("wayland-helper/install.sh")));

      // Wrong ELF arch is caught when Linux CUA verification is enabled
      await writeFile(join(work, "cua-cursor-theme"), buildMinimalElfBuffer("arm64"), { mode: 0o755 });
      const mismatchProblems: string[] = [];
      assert.equal(await verifyCuaDriverFiles({ binDir: work, label: "cli", prefix: "", platform: "linux", arch: "x64", problems: mismatchProblems, checks: [] }), true);
      assert.deepEqual(mismatchProblems, ["cli: cua-cursor-theme: ELF arch mismatch (expected x64, got arm64)"]);
    } finally {
      if (prevEnv === undefined) delete process.env["GOAT2_BUNDLE_LINUX_CUA"];
      else process.env["GOAT2_BUNDLE_LINUX_CUA"] = prevEnv;
      await rm(work, { recursive: true, force: true });
    }
  });

  it("checks every Windows CUA binary's PE machine", async () => {
    const work = await mkdtemp(join(tmpdir(), "goat2-verify-cua-win-"));
    try {
      for (const rel of GOAT2_WINDOWS_CUA_ENTRIES) await writeFile(join(work, rel), buildMinimalPeBuffer("arm64"));
      const problems: string[] = [];
      const checks: string[] = [];
      const args = { binDir: work, label: "staged-app-dir", prefix: "resources/bin", platform: "windows", arch: "arm64", problems, checks } as const;
      assert.equal(await verifyCuaDriverFiles(args), true);
      assert.deepEqual(problems, []);
      await writeFile(join(work, "cua-driver-uia.exe"), buildMinimalPeBuffer("x64"));
      assert.equal(await verifyCuaDriverFiles(args), true);
      assert.deepEqual(problems, ["staged-app-dir: resources/bin/cua-driver-uia.exe: PE arch mismatch (expected arm64, got x64)"]);
    } finally {
      await rm(work, { recursive: true, force: true });
    }
  });
});
