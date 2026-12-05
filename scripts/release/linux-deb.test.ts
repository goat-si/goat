import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { basename, join } from "node:path";
import { it } from "node:test";
import * as rt from "./release-types.ts";
import { buildLinuxDeb } from "./linux-deb.ts";
import { packagePlatformRelease } from "./package-platform-release.ts";
import { verifyPlatformArtifacts } from "./verify-release-artifacts.ts";
import { seedCrossPlatformRepo } from "./platform-package-fixture.ts";
import { packDirectoryToAsar } from "../../apps/desktop/scripts/pack-app-asar.ts";

it("builds channel-specific Debian packages with a root-owned sandbox and desktop launcher", { skip: process.platform !== "linux" }, async () => {
  const dir = await mkdtemp(join(tmpdir(), "goat2-deb-test-"));
  try {
    for (const channel of ["nightly", "stable"] as const) {
      const arch = channel === "nightly" ? "arm64" : "x64";
      const version = channel === "nightly" ? "1.2.3-nightly.20261205.2" : "1.2.3";
      const name = channel === "nightly" ? "goat2-desktop-nightly" : "goat2-desktop";
      const stage = join(dir, channel);
      const appDir = join(stage, "app");
      await mkdir(appDir, { recursive: true });
      await writeFile(join(appDir, "chrome-sandbox"), "sandbox", { mode: 0o755 });
      await writeFile(join(appDir, name), "electron", { mode: 0o755 });
      await writeFile(join(appDir, "icon.png"), "icon");
      await mkdir(join(appDir, "resources"), { recursive: true, mode: 0o777 });
      await writeFile(join(appDir, "resources/release-public-key.pem"), "key", { mode: 0o666 });
      const helperPath = join(stage, "helper");
      await writeFile(helperPath, "installer", { mode: 0o755 });
      const debPath = join(dir, rt.linuxDebFileName(channel, version, "0123456789ab", arch));
      await buildLinuxDeb({ appDir, root: join(stage, "pkg"), channel, arch, version, debPath, helperPath }, rt.defaultCommandRunner);
      const field = (key: string) => execFileSync("dpkg-deb", ["-f", debPath, key], { encoding: "utf8" }).trim();
      assert.equal(field("Package"), name);
      assert.equal(field("Architecture"), arch === "arm64" ? "arm64" : "amd64");
      assert.equal(field("Version"), version.replace("-nightly", "~nightly"));
      const listing = execFileSync("dpkg-deb", ["-c", debPath], { encoding: "utf8" });
      assert.match(listing, new RegExp(`^-rwsr-xr-x root/root .*\\./opt/${name}/chrome-sandbox$`, "m"));
      assert.match(listing, /^-rw-r--r-- root\/root .*\/resources\/release-public-key.pem$/mu);
      const extract = join(stage, "extract");
      execFileSync("dpkg-deb", ["-x", debPath, extract]);
      const desktop = await readFile(join(extract, "usr/share/applications", name + ".desktop"), "utf8");
      assert.ok(desktop.includes(`Exec=/opt/${name}/${name} %U`));
      assert.equal(await readFile(join(extract, "opt", name, "install-update"), "utf8"), "installer");
    }
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

it("verifies the Debian package emitted by the platform packager", { skip: process.platform !== "linux" }, async () => {
  const work = await mkdtemp(join(tmpdir(), "goat2-packaged-deb-"));
  try {
    const fixture = await seedCrossPlatformRepo(work, "linux", "x64");
    const outputDir = join(work, "out");
    const release = { arch: "x64", platform: "linux", channel: "nightly", version: "1.2.3-nightly.20261205.2", sha: "a".repeat(40) } as const;
    const runner: rt.CommandRunner = async (program, args, options) => {
      if (program === process.execPath && args[0]?.endsWith("/pack-app-asar.ts")) {
        packDirectoryToAsar(args[1]!, args[2]!);
        return { exitCode: 0, stdout: "", stderr: "" };
      }
      // The fixture's architecture-correct ELF headers have no executable code.
      const versionOutput: Record<string, string> = { node: "v" + rt.GOAT2_SERVER_NODE_VERSION, "goat2-pen": "pen " + release.version, "goat2-host": release.version, goat2: release.version, hc: "0.1.22" };
      const mocked = versionOutput[basename(program)];
      if (program.startsWith("/") && mocked !== undefined) return { exitCode: 0, stdout: mocked, stderr: "" };
      return rt.defaultCommandRunner(program, args, options);
    };
    await packagePlatformRelease({ ...release, ...fixture, publicKeyFile: fixture.pubKeyFile, outputDir }, runner);
    const report = await verifyPlatformArtifacts({ ...release, dir: outputDir, expectPublicKeyFile: fixture.pubKeyFile, reportPath: join(work, "report.json") }, runner);
    assert.ok(report.ok);
    assert.deepEqual(report.inputs.map(input => input.name).sort(), [
      rt.cliArchiveFileName("linux", "x64"),
      rt.desktopPackageFileName("nightly", release.version, release.sha.slice(0, 12), "linux", "x64"),
      rt.linuxDebFileName("nightly", release.version, release.sha.slice(0, 12), "x64"),
    ].sort());
  } finally {
    await rm(work, { recursive: true, force: true });
  }
});
