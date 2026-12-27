import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { it } from "node:test";
import { tarOwnerProblems } from "./linux-tar-owner.ts";
import { packagePlatformRelease } from "./package-platform-release.ts";
import { seedCrossPlatformRepo } from "./release-test-fixtures.ts";
import { defaultCommandRunner } from "./release-types.ts";

it("a Linux archive belongs to root, whoever built it, and the verifier refuses one that does not", { skip: process.platform !== "linux" }, async () => {
  const work = await mkdtemp(join(tmpdir(), "goat2-tar-owner-"));
  try {
    const { repoRoot, binDir, serverRuntimeDir, pubKeyFile } = await seedCrossPlatformRepo(work, "linux", "x64");
    const packed = await packagePlatformRelease({
      platform: "linux", arch: "x64", channel: "nightly", version: "0.2.0-nightly.20261224.1", sha: "a1b2c3d4e5f60718293a4b5c6d7e8f9012345678",
      binDir, outputDir: join(work, "out"), repoRoot, serverRuntimeDir, hostOnly: true, publicKeyFile: pubKeyFile,
    });
    assert.deepEqual(await tarOwnerProblems(packed.hostArchivePath, "host", defaultCommandRunner), []);

    await mkdir(join(work, "app"));
    await writeFile(join(work, "app", "file"), "x");
    const foreign = join(work, "foreign.tar.gz");
    execFileSync("tar", ["-czf", foreign, "--owner=997", "--group=973", "-C", work, "app"]);
    assert.match((await tarOwnerProblems(foreign, "foreign", defaultCommandRunner)).join("\n"), /2 entries do not belong to root \(0\/0\), first: .*997\/973/u);
  } finally {
    await rm(work, { recursive: true, force: true });
  }
});

it("gzip without rsyncable keeps a readable full archive and a tar failure is not retried", { skip: process.platform !== "linux" }, async () => {
  const work = await mkdtemp(join(tmpdir(), "goat2-tar-fallback-"));
  try {
    const { repoRoot, binDir, serverRuntimeDir, pubKeyFile } = await seedCrossPlatformRepo(work, "linux", "x64");
    const options = {
      platform: "linux", arch: "x64", channel: "nightly", version: "0.2.0-nightly.20261224.1", sha: "a1b2c3d4e5f60718293a4b5c6d7e8f9012345678",
      binDir, outputDir: join(work, "out"), repoRoot, serverRuntimeDir, hostOnly: true, publicKeyFile: pubKeyFile,
    } as const;
    let probed = false;
    const packed = await packagePlatformRelease(options, async (program, args, opts) => {
      if (program !== "gzip") return defaultCommandRunner(program, args, opts);
      probed = true;
      return { exitCode: 0, stdout: "usage: gzip [-n]", stderr: "" };
    });
    assert.ok(probed);
    assert.deepEqual(await tarOwnerProblems(packed.hostArchivePath, "host", defaultCommandRunner), []);
    let attempts = 0;
    await assert.rejects(packagePlatformRelease(options, async (program) => {
      if (program === "gzip") return { exitCode: 0, stdout: "--rsyncable", stderr: "" };
      attempts++;
      return { exitCode: 1, stdout: "", stderr: "compression failed" };
    }), /compression failed/);
    assert.equal(attempts, 1);
  } finally {
    await rm(work, { recursive: true, force: true });
  }
});
