// Desktop bundles carry the Pen 2 node goat2-pen beside the goat2-host the app launches (apps/desktop/src/main.ts
// starts <resources>/bin/goat2-host; goat2-host looks for goat2-pen in its own folder first). The verifier refuses a
// Linux or Windows desktop bundle without it, with one for another arch, or (Linux) with one that is not executable or
// not stamped with the release version. The macOS app checks live in verify-release-artifacts.test.ts.
import assert from "node:assert/strict";
import { chmod, mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, it } from "node:test";
import { GOAT2_CLI_BINARIES, GOAT2_PEN_BINARY, GOAT2_SERVER_HELPERS, type CommandRunner, type CrossArch } from "./release-types.ts";
import {
  buildMinimalElfBuffer, buildMinimalPeBuffer, checkBundledPenVersion, inspectLinuxDesktopTree, inspectWindowsStagedAppDir,
} from "./verify-binary-format.ts";

async function seedHelpers(resourcesDir: string): Promise<void> {
  for (const helper of GOAT2_SERVER_HELPERS) {
    await mkdir(join(resourcesDir, helper, "dist"), { recursive: true });
    await mkdir(join(resourcesDir, helper, "node_modules"), { recursive: true });
    await writeFile(join(resourcesDir, helper, "package.json"), "{}");
    await writeFile(join(resourcesDir, helper, "dist", "main.js"), "// helper\n");
  }
  await mkdir(join(resourcesDir, "bin", "speech-engine"), { recursive: true });
  for (const name of ["contract.json", "libtranscribe.so", "transcribe.dll"]) {
    await writeFile(join(resourcesDir, "bin", "speech-engine", name), "{}");
  }
}

async function seedLinuxApp(appRoot: string, arch: CrossArch): Promise<void> {
  const elf = buildMinimalElfBuffer(arch);
  await mkdir(join(appRoot, "resources", "bin"), { recursive: true });
  await writeFile(join(appRoot, "goat2-desktop"), elf, { mode: 0o755 });
  await writeFile(join(appRoot, "goat2-desktop.sh"), '#!/usr/bin/env sh\nexec "./goat2-desktop" "$@"\n', { mode: 0o755 });
  await writeFile(join(appRoot, "goat2-desktop.desktop"), "[Desktop Entry]\nType=Application\nExec=goat2-desktop.sh %U\n");
  await writeFile(join(appRoot, "resources", "app.asar"), "asar-payload");
  for (const bin of [...GOAT2_CLI_BINARIES, "hc", GOAT2_PEN_BINARY, "libonnxruntime.so"]) {
    await writeFile(join(appRoot, "resources", "bin", bin), elf, { mode: 0o755 });
  }
  await mkdir(join(appRoot, "resources", "herdr-core"), { recursive: true });
  await writeFile(join(appRoot, "resources", "herdr-core", "LICENSE"), "Apache-2.0\n");
  await writeFile(join(appRoot, "resources", "herdr-core", "THIRD-PARTY-NOTICES"), "notices\n");
  await seedHelpers(join(appRoot, "resources"));
}

async function seedWindowsApp(stagedDir: string, arch: CrossArch): Promise<void> {
  const pe = buildMinimalPeBuffer(arch);
  const bin = join(stagedDir, "resources", "bin");
  await mkdir(join(bin, "conpty", "x64"), { recursive: true });
  await writeFile(join(stagedDir, "GOAT 2.exe"), pe);
  await writeFile(join(stagedDir, "resources", "app.asar"), "asar-payload");
  for (const name of [...GOAT2_CLI_BINARIES, GOAT2_PEN_BINARY]) await writeFile(join(bin, `${name}.exe`), pe);
  await writeFile(join(bin, "onnxruntime.dll"), pe);
  await writeFile(join(bin, "hc.exe"), buildMinimalPeBuffer("x64"));
  await writeFile(join(bin, "conpty", "conpty.dll"), buildMinimalPeBuffer("x64"));
  await writeFile(join(bin, "conpty", "x64", "OpenConsole.exe"), buildMinimalPeBuffer("x64"));
  await mkdir(join(stagedDir, "resources", "herdr-core", "THIRD-PARTY-NOTICES"), { recursive: true });
  await writeFile(join(stagedDir, "resources", "herdr-core", "LICENSE"), "Apache-2.0\n");
  await seedHelpers(join(stagedDir, "resources"));
}

describe("desktop bundles carry goat2-pen beside goat2-host", () => {
  it("Linux tarball: passes an executable goat2-pen of the target arch and refuses a missing, non-executable or wrong-arch one", async () => {
    const work = await mkdtemp(join(tmpdir(), "goat2-pen-linux-"));
    try {
      const appRoot = join(work, "app");
      await seedLinuxApp(appRoot, "x64");
      const pen = join(appRoot, "resources", "bin", GOAT2_PEN_BINARY);
      const inspect = async () => {
        const problems: string[] = [];
        const checks: string[] = [];
        const res = await inspectLinuxDesktopTree({ extractRoot: work, appRoot, label: "desk", channel: "stable", arch: "x64", problems, checks });
        return { penOk: res.penOk, smokeReady: res.smokeReady, problems: problems.join("\n"), checks };
      };

      const ok = await inspect();
      assert.equal(ok.problems, "");
      assert.equal(ok.penOk, true);
      assert.ok(ok.checks.includes("desk: resources/bin/goat2-pen ELF arch (x64)"));

      await rm(pen);
      const missing = await inspect();
      assert.equal(missing.penOk, false);
      assert.match(missing.problems, /desk: resources\/bin\/goat2-pen: /u);

      await writeFile(pen, buildMinimalElfBuffer("x64"), { mode: 0o644 });
      await chmod(pen, 0o644);
      const notExec = await inspect();
      assert.equal(notExec.penOk, false);
      assert.match(notExec.problems, /desk: resources\/bin\/goat2-pen is not executable/u);

      await writeFile(pen, buildMinimalElfBuffer("arm64"), { mode: 0o755 });
      const wrongArch = await inspect();
      assert.equal(wrongArch.penOk, false);
      assert.match(wrongArch.problems, /desk: resources\/bin\/goat2-pen: ELF arch mismatch \(expected x64, got arm64\)/u);
    } finally {
      await rm(work, { recursive: true, force: true });
    }
  });

  it("Linux tarball: goat2-pen version must print pen <release version>", async () => {
    const run = async (result: { exitCode: number; stdout: string }) => {
      const problems: string[] = [];
      const checks: string[] = [];
      const calls: Array<readonly string[]> = [];
      const runner: CommandRunner = async (program, args) => {
        calls.push([program, ...args]);
        return { ...result, stderr: "" };
      };
      await checkBundledPenVersion({ runner, penPath: "/x/resources/bin/goat2-pen", version: "0.2.0", label: "desk", problems, checks });
      return { problems: problems.join("\n"), checks, calls };
    };
    const ok = await run({ exitCode: 0, stdout: "pen 0.2.0\n" });
    assert.deepEqual(ok.calls, [["/x/resources/bin/goat2-pen", "version"]]);
    assert.deepEqual(ok.checks, ["desk: resources/bin/goat2-pen version (pen 0.2.0)"]);
    assert.equal(ok.problems, "");
    assert.match((await run({ exitCode: 0, stdout: "pen dev\n" })).problems, /goat2-pen version printed "pen dev", expected "pen 0\.2\.0"/u);
    assert.match((await run({ exitCode: 0, stdout: "pen 0.1.9\n" })).problems, /expected "pen 0\.2\.0"/u);
    assert.match((await run({ exitCode: 126, stdout: "" })).problems, /goat2-pen version failed \(exit 126\)/u);
  });

  it("Windows install: passes goat2-pen.exe of the target arch and refuses a missing or wrong-arch one", async () => {
    const work = await mkdtemp(join(tmpdir(), "goat2-pen-win-"));
    try {
      const stagedAppDir = join(work, "app");
      await seedWindowsApp(stagedAppDir, "arm64");
      const penExe = join(stagedAppDir, "resources", "bin", `${GOAT2_PEN_BINARY}.exe`);
      const inspect = async () => {
        const problems: string[] = [];
        const checks: string[] = [];
        await inspectWindowsStagedAppDir({ stagedAppDir, channel: "stable", arch: "arm64", problems, checks });
        return { problems: problems.join("\n"), checks };
      };

      const ok = await inspect();
      assert.equal(ok.problems, "");
      assert.ok(ok.checks.includes("staged-app-dir: resources/bin/goat2-pen.exe PE arch (arm64)"));

      await rm(penExe);
      assert.match((await inspect()).problems, /staged-app-dir: resources\/bin\/goat2-pen\.exe: /u);

      await writeFile(penExe, buildMinimalPeBuffer("x64"));
      assert.match((await inspect()).problems, /resources\/bin\/goat2-pen\.exe: PE arch mismatch \(expected arm64, got x64\)/u);
    } finally {
      await rm(work, { recursive: true, force: true });
    }
  });
});
