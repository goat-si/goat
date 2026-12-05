import assert from "node:assert/strict";
import { createHash, generateKeyPairSync } from "node:crypto";
import { lstat, mkdir, mkdtemp, readdir, readFile, rm, symlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, it } from "node:test";
import {
  ALL_TARGET_KEYS,
  GOAT2_APPLE_TEAM_ID,
  GOAT2_CLI_BINARIES,
  GOAT2_PEN_BINARY,
  GOAT2_SERVER_HELPERS,
  cliArchiveFileName,
  cliArchiveStem,
  deriveEd25519PublicKeyPem,
  desktopPackageFileName,
  expectedCuHelperBundleId,
  expectedDesktopBundleId,
  feedChannelForReleaseChannel,
  formatReleaseName,
  formatSha256Sums,
  hasDeveloperIdAuthority,
  hashFile,
  hostFeedFileName,
  macDmgFileName,
  macZipFileName,
  parseReleaseTag,
  parseSha256Sums,
  releaseManifestFileName,
  requiredServerArchiveEntries,
  shortShaOf,
  signEd25519Base64,
  verifyEd25519Base64,
  type CommandOptions,
  type CommandResult,
  type CommandRunner,
} from "./release-types.ts";
import {
  buildCliArchive,
  notarizeArtifact,
  packageMacRelease,
  parsePackageArgs,
} from "./package-mac-release.ts";
import {
  packagePlatformRelease,
  parsePackagePlatformArgs,
} from "./package-platform-release.ts";
import {
  buildMinimalElfBuffer,
  buildMinimalNsisPeBuffer,
  buildMinimalPeBuffer,
  validateLinuxDesktopEntryExec,
} from "./verify-binary-format.ts";
import { verifyDesktopFuses, withElectronFuseWire } from "./desktop-fuses.ts";
import { packDirectoryToAsar } from "../../apps/desktop/scripts/pack-app-asar.ts";

const TEST_SHA = "a1b2c3d4e5f60718293a4b5c6d7e8f9012345678";
const TEST_SHORT_SHA = "a1b2c3d4e5f6";
const TEST_IDENTITY = `Developer ID Application: GOAT Inc. (${GOAT2_APPLE_TEAM_ID})`;
const NIGHTLY_VERSION = "0.2.0-nightly.20261203.1";

async function createFakeAppAndRepo(baseDir: string): Promise<{ appPath: string; repoRoot: string; serverRuntimeDir: string }> {
  const appPath = join(baseDir, "GOAT 2 (Nightly).app");
  const resDir = join(appPath, "Contents", "Resources");
  const binDir = join(resDir, "bin");
  await mkdir(binDir, { recursive: true });
  await writeFile(join(appPath, "Contents", "Info.plist"), "<plist version=\"1.0\"><dict/></plist>");
  for (const bin of [...GOAT2_CLI_BINARIES, GOAT2_PEN_BINARY, "hc"]) {
    await writeFile(join(binDir, bin), `#!/bin/sh\necho ${bin}\n`, { mode: 0o755 });
  }
  // The Pen 2 node the app's goat2-host finds beside itself (build-dev-app.sh copies and signs it).
  await writeFile(join(binDir, GOAT2_PEN_BINARY), "#!/bin/sh\necho pen\n", { mode: 0o755 });
  await mkdir(join(resDir, "herdr-core"), { recursive: true });
  await writeFile(join(resDir, "herdr-core", "LICENSE"), "Apache-2.0\n");
  await writeFile(join(resDir, "herdr-core", "THIRD-PARTY-NOTICES"), "notices\n");
  const { publicKey } = generateKeyPairSync("ed25519");
  await writeFile(join(resDir, "release-public-key.pem"), publicKey.export({ type: "spki", format: "pem" }).toString());
  for (const helper of GOAT2_SERVER_HELPERS) {
    await mkdir(join(resDir, helper, "dist"), { recursive: true });
    await mkdir(join(resDir, helper, "node_modules"), { recursive: true });
    await writeFile(join(resDir, helper, "package.json"), "{}");
    await writeFile(join(resDir, helper, "dist", "main.js"), "// helper\n");
  }
  const repoRoot = join(baseDir, "repo");
  await mkdir(join(repoRoot, "apps", "desktop", "resources"), { recursive: true });
  await writeFile(join(repoRoot, "LICENSE"), "MIT License\n");
  await writeFile(join(repoRoot, "NOTICE"), "GOAT 2 Notice\n");
  await writeFile(join(repoRoot, "apps", "desktop", "resources", "entitlements.mac.renderer.plist"), "<plist><dict/></plist>\n");
  const serverRuntimeDir = join(baseDir, "mac-server-runtime");
  await mkdir(join(serverRuntimeDir, "node", "bin"), { recursive: true });
  await writeFile(join(serverRuntimeDir, "node", "bin", "node"), "#!/bin/sh\necho v26.12.1\n", { mode: 0o755 });
  await writeFile(join(serverRuntimeDir, "node", "LICENSE"), "Node license\n");
  return { appPath, repoRoot, serverRuntimeDir };
}

describe("release-types", () => {
  it("parses valid stable, nightly, and dryrun tags", () => {
    assert.deepEqual(parseReleaseTag("goat2-v0.1.0"), {
      dryRun: false,
      channel: "stable",
      version: "0.1.0",
      tag: "goat2-v0.1.0",
      releaseTag: "goat2-v0.1.0",
    });
    assert.deepEqual(parseReleaseTag("goat2-v0.2.0-nightly.20261203.1"), {
      dryRun: false,
      channel: "nightly",
      version: "0.2.0-nightly.20261203.1",
      tag: "goat2-v0.2.0-nightly.20261203.1",
      releaseTag: "goat2-v0.2.0-nightly.20261203.1",
    });
    assert.deepEqual(parseReleaseTag("goat2-v0.2.0-nightly.7"), {
      dryRun: false,
      channel: "nightly",
      version: "0.2.0-nightly.7",
      tag: "goat2-v0.2.0-nightly.7",
      releaseTag: "goat2-v0.2.0-nightly.7",
    });
    assert.deepEqual(parseReleaseTag("goat2-dryrun-v0.2.0-nightly.20261203.1"), {
      dryRun: true,
      channel: "nightly",
      version: "0.2.0-nightly.20261203.1",
      tag: "goat2-dryrun-v0.2.0-nightly.20261203.1",
      releaseTag: "goat2-v0.2.0-nightly.20261203.1",
    });
    assert.deepEqual(parseReleaseTag("goat2-dryrun-v1.0.0"), {
      dryRun: true,
      channel: "stable",
      version: "1.0.0",
      tag: "goat2-dryrun-v1.0.0",
      releaseTag: "goat2-v1.0.0",
    });
  });

  it("rejects malformed or injected tags", () => {
    const badTags = [
      "",
      "v0.1.0",
      "goat2-v01.0.0",
      "goat2-v0.1.0-alpha.1",
      "goat2-v0.1.0-nightly.20260230.1",
      "goat2-v0.1.0;rm -rf /",
      "goat2-v0.1.0/../evil",
      "goat2-v0.1.0\nfoo",
    ];
    for (const tag of badTags) {
      assert.throws(() => parseReleaseTag(tag), `should reject ${JSON.stringify(tag)}`);
    }
  });

  it("formats release names and sha-stamped artifact filenames", () => {
    assert.equal(shortShaOf(TEST_SHA), TEST_SHORT_SHA);
    assert.equal(feedChannelForReleaseChannel("nightly"), "nightly");
    assert.equal(feedChannelForReleaseChannel("stable"), "latest");
    assert.equal(hostFeedFileName("nightly"), "host-nightly.json");
    assert.equal(hostFeedFileName("stable"), "host-latest.json");
    assert.equal(expectedDesktopBundleId("nightly"), "si.goat.goat2.nightly");
    assert.equal(expectedDesktopBundleId("stable"), "si.goat.goat2");
    assert.equal(expectedCuHelperBundleId("nightly"), "si.goat.goat2.nightly.computer-use");
    assert.equal(expectedCuHelperBundleId("stable"), "si.goat.goat2.computer-use");
    assert.deepEqual(ALL_TARGET_KEYS, ["mac-arm64", "linux-x64", "linux-arm64", "win-x64", "win-arm64"]);
    assert.equal(
      formatReleaseName("nightly", NIGHTLY_VERSION, TEST_SHA),
      `GOAT 2 Nightly ${NIGHTLY_VERSION} (${TEST_SHORT_SHA})`,
    );
    assert.equal(formatReleaseName("stable", "1.2.3", TEST_SHA), `GOAT 2 1.2.3 (${TEST_SHORT_SHA})`);

    assert.equal(
      macDmgFileName("nightly", NIGHTLY_VERSION, TEST_SHORT_SHA),
      `GOAT-2-nightly-${NIGHTLY_VERSION}-${TEST_SHORT_SHA}-darwin-arm64.dmg`,
    );
    assert.equal(
      macZipFileName("nightly", NIGHTLY_VERSION, TEST_SHORT_SHA),
      `GOAT-2-nightly-${NIGHTLY_VERSION}-${TEST_SHORT_SHA}-darwin-arm64.zip`,
    );
    assert.equal(
      desktopPackageFileName("nightly", NIGHTLY_VERSION, TEST_SHORT_SHA, "linux", "x64"),
      `GOAT-2-nightly-${NIGHTLY_VERSION}-${TEST_SHORT_SHA}-linux-x64.tar.gz`,
    );
    assert.equal(
      desktopPackageFileName("stable", "1.2.3", TEST_SHORT_SHA, "windows", "arm64"),
      `GOAT-2-stable-1.2.3-${TEST_SHORT_SHA}-win-arm64-setup.exe`,
    );
    assert.equal(cliArchiveStem("darwin", "arm64"), "goat2-host-darwin-arm64");
    assert.equal(cliArchiveFileName("darwin", "arm64"), "goat2-host-darwin-arm64.tar.gz");
    assert.equal(cliArchiveFileName("linux", "x64"), "goat2-host-linux-x64.tar.gz");
    assert.equal(cliArchiveFileName("windows", "x64"), "goat2-host-windows-x64.zip");
    assert.equal(
      releaseManifestFileName("nightly", NIGHTLY_VERSION, TEST_SHORT_SHA),
      `goat2-release-manifest-nightly-${NIGHTLY_VERSION}-${TEST_SHORT_SHA}.json`,
    );

    assert.equal(
      macDmgFileName("stable", "1.2.3", TEST_SHORT_SHA),
      `GOAT-2-stable-1.2.3-${TEST_SHORT_SHA}-darwin-arm64.dmg`,
    );
    assert.equal(
      macZipFileName("stable", "1.2.3", TEST_SHORT_SHA),
      `GOAT-2-stable-1.2.3-${TEST_SHORT_SHA}-darwin-arm64.zip`,
    );
    assert.equal(
      releaseManifestFileName("stable", "1.2.3", TEST_SHORT_SHA),
      `goat2-release-manifest-stable-1.2.3-${TEST_SHORT_SHA}.json`,
    );

    assert.throws(() => macDmgFileName("nightly", NIGHTLY_VERSION, "short"));
    assert.throws(() => macDmgFileName("nightly", NIGHTLY_VERSION, "A1B2C3D4E5F6"));
    assert.throws(() => macDmgFileName("stable", NIGHTLY_VERSION, TEST_SHORT_SHA));
    assert.throws(() => macDmgFileName("nightly", "1.2.3", TEST_SHORT_SHA));
    assert.throws(() => cliArchiveFileName("../bad", "arm64"));
  });

  it("signs/verifies Ed25519 payloads, derives public keys, and checks Developer ID authority", () => {
    const pair1 = generateKeyPairSync("ed25519");
    const pair2 = generateKeyPairSync("ed25519");
    const priv1 = pair1.privateKey.export({ type: "pkcs8", format: "pem" }).toString();
    const pub1 = pair1.publicKey.export({ type: "spki", format: "pem" }).toString().trim();
    const pub2 = pair2.publicKey.export({ type: "spki", format: "pem" }).toString().trim();
    const payload = Buffer.from("goat2-dmg-payload");

    assert.equal(deriveEd25519PublicKeyPem(priv1), pub1);
    const sig = signEd25519Base64(payload, priv1);
    assert.equal(verifyEd25519Base64(payload, sig, pub1), true);
    assert.equal(verifyEd25519Base64(Buffer.from("tampered"), sig, pub1), false);
    assert.equal(verifyEd25519Base64(payload, sig, pub2), false);
    assert.equal(hasDeveloperIdAuthority("Authority=Developer ID Application: GOAT Inc. (U9ATA49N28)\n"), true);
    assert.equal(hasDeveloperIdAuthority("Authority=Apple Development: Someone\n"), false);
  });

  it("hashes files and round-trips SHA256SUMS while rejecting unsafe entries", async () => {
    const dir = await mkdtemp(join(tmpdir(), "goat2-types-test-"));
    try {
      const samplePath = join(dir, "sample.bin");
      const bytes = Buffer.from("goat2 release payload\n", "utf8");
      await writeFile(samplePath, bytes);
      const hashed = await hashFile(samplePath);
      assert.equal(hashed.size, bytes.length);
      assert.equal(hashed.sha256, createHash("sha256").update(bytes).digest("hex"));
      assert.equal(hashed.sha512, createHash("sha512").update(bytes).digest("hex"));
      assert.equal(hashed.sha512Base64, createHash("sha512").update(bytes).digest("base64"));

      const formatted = formatSha256Sums([
        { name: "z.dmg", sha256: hashed.sha256 },
        { name: "a.zip", sha256: hashed.sha256 },
      ]);
      assert.equal(formatted, `${hashed.sha256}  a.zip\n${hashed.sha256}  z.dmg\n`);
      assert.deepEqual(parseSha256Sums(formatted), [
        { name: "a.zip", sha256: hashed.sha256 },
        { name: "z.dmg", sha256: hashed.sha256 },
      ]);

      assert.throws(() => formatSha256Sums([{ name: "../evil", sha256: hashed.sha256 }]));
      assert.throws(() =>
        formatSha256Sums([
          { name: "dup.dmg", sha256: hashed.sha256 },
          { name: "dup.dmg", sha256: hashed.sha256 },
        ]),
      );
      assert.throws(() => parseSha256Sums(`${hashed.sha256}  ../escape.dmg\n`));
      assert.throws(() => parseSha256Sums(`notahash  file.dmg\n`));
    } finally {
      await rm(dir, { recursive: true, force: true });
    }
  });
});

describe("packageMacRelease", () => {
  it("notarizes, staples, builds signed DMG/ZIP/CLI archive, and cleans up temp dirs", async () => {
    const work = await mkdtemp(join(tmpdir(), "goat2-pkg-test-"));
    try {
      const { appPath, repoRoot, serverRuntimeDir } = await createFakeAppAndRepo(work);
      const outputDir = join(work, "out");
      const calls: Array<{ program: string; args: readonly string[]; env?: CommandOptions["env"] }> = [];
      let sawApplicationsSymlink = false;
      let capturedRuntimeManifest: Record<string, unknown> | null = null;
      let capturedStageParent = "";
      let capturedMacServerFiles: string[] = [];

      const runner: CommandRunner = async (program, args, options): Promise<CommandResult> => {
        calls.push({ program, args, env: options?.env });
        if (program === "codesign" && args[0] === "-dvv") {
          return {
            exitCode: 0,
            stdout: "",
            stderr: `CodeDirectory v=20500 size=100 flags=0x10000(runtime)\nTeamIdentifier=${GOAT2_APPLE_TEAM_ID}\n`,
          };
        }
        if (program === "xcrun" && args[0] === "notarytool" && args[1] === "submit") {
          return { exitCode: 0, stdout: JSON.stringify({ status: "Accepted", id: "sub-001" }), stderr: "" };
        }
        if (program === "ditto" && args[0] === "-c") {
          const destZip = args[args.length - 1] ?? "";
          await writeFile(destZip, "fake-zip-bytes");
          return { exitCode: 0, stdout: "", stderr: "" };
        }
        if (program === "hdiutil" && args[0] === "create") {
          const srcIdx = args.indexOf("-srcfolder");
          const stageDir = args[srcIdx + 1] ?? "";
          const linkStat = await lstat(join(stageDir, "Applications"));
          sawApplicationsSymlink = linkStat.isSymbolicLink();
          const dmgDest = args[args.length - 1] ?? "";
          await writeFile(dmgDest, "fake-dmg-bytes");
          return { exitCode: 0, stdout: "", stderr: "" };
        }
        if (program === "tar" && args[0] === "-czf") {
          const outTar = args[1] ?? "";
          const parentDir = args[3] ?? "";
          const stem = args[4] ?? "";
          capturedStageParent = parentDir;
          capturedMacServerFiles = await listTree(join(parentDir, stem));
          const manifestRaw = await readFile(join(parentDir, stem, "runtime-manifest.json"), "utf8");
          capturedRuntimeManifest = JSON.parse(manifestRaw) as Record<string, unknown>;
          await writeFile(outTar, "fake-targz-bytes");
          return { exitCode: 0, stdout: "", stderr: "" };
        }
        return { exitCode: 0, stdout: "accepted", stderr: "" };
      };

      const result = await packageMacRelease(
        {
          appPath,
          channel: "nightly",
          version: NIGHTLY_VERSION,
          sha: TEST_SHA,
          outputDir,
          identity: TEST_IDENTITY,
          notaryProfile: "goat-notary",
          keychain: "/Users/test/Library/Keychains/login.keychain-db",
          repoRoot,
          serverRuntimeDir,
          requireNotarization: true,
        },
        runner,
      );

      assert.equal(result.shortSha, TEST_SHORT_SHA);
      assert.equal(result.notarized, true);
      assert.equal(result.dmgPath, join(outputDir, macDmgFileName("nightly", NIGHTLY_VERSION, TEST_SHORT_SHA)));
      assert.equal(result.zipPath, join(outputDir, macZipFileName("nightly", NIGHTLY_VERSION, TEST_SHORT_SHA)));
      assert.equal(
        result.cliArchivePath,
        join(outputDir, cliArchiveFileName("darwin", "arm64")),
      );
      assert.equal(sawApplicationsSymlink, true);
      for (const rel of requiredServerArchiveEntries("darwin", "arm64")) {
        assert.ok(capturedMacServerFiles.includes(rel), `macOS server archive lacks ${rel}`);
      }
      assert.deepEqual(capturedMacServerFiles.filter((e) => e.endsWith("@")), [], "macOS server archive holds no symlinks");
      assert.ok(
        calls.some((c) => c.program === "codesign" && c.args.includes("--entitlements") && c.args.some((a) => a.endsWith("node/bin/node"))),
        "macOS server archive must Developer ID sign bundled node/bin/node with JIT entitlement",
      );

      assert.deepEqual(capturedRuntimeManifest, {
        schemaVersion: 1,
        version: NIGHTLY_VERSION,
        channel: "nightly",
        commit: TEST_SHA,
        platform: "darwin",
        arch: "arm64",
        binaries: [...GOAT2_CLI_BINARIES, GOAT2_PEN_BINARY],
      });

      // Verify notarytool was called 3 times (app zip, dmg, cli zip) and stapler stapled app + dmg.
      const notaryCalls = calls.filter((c) => c.program === "xcrun" && c.args[0] === "notarytool");
      assert.equal(notaryCalls.length, 3);
      const stapleCalls = calls.filter(
        (c) => c.program === "xcrun" && c.args[0] === "stapler" && c.args[1] === "staple",
      );
      assert.equal(stapleCalls.length, 2);

      // Every zip (both notary uploads and the shipped zip) leaves extended attributes and resource forks out: ditto
      // stores them as AppleDouble ._ entries, which the verifier rejects (dry run 47271483870).
      const zipCalls = calls.filter((c) => c.program === "ditto" && c.args[0] === "-c");
      assert.equal(zipCalls.length, 3);
      for (const call of zipCalls) {
        for (const flag of ["--norsrc", "--noextattr", "--noacl", "--keepParent"]) {
          assert.ok(call.args.includes(flag), `ditto ${call.args.join(" ")} lacks ${flag}`);
        }
      }

      // Verify COPYFILE_DISABLE=1 was passed to tar.
      const tarCall = calls.find((c) => c.program === "tar");
      assert.equal(tarCall?.env?.["COPYFILE_DISABLE"], "1");
      assert.equal(
        tarCall?.args[4],
        cliArchiveStem("darwin", "arm64"),
      );

      // Verify temp CLI staging directory was removed in finally.
      await assert.rejects(() => lstat(capturedStageParent));
    } finally {
      await rm(work, { recursive: true, force: true });
    }
  });

  it("rejects ad-hoc signing identity, rejected notarization, and missing hardened runtime", async () => {
    const work = await mkdtemp(join(tmpdir(), "goat2-pkg-fail-"));
    try {
      const { appPath, repoRoot, serverRuntimeDir } = await createFakeAppAndRepo(work);
      const outputDir = join(work, "out");
      const okRunner: CommandRunner = async () => ({ exitCode: 0, stdout: "", stderr: "" });

      await assert.rejects(
        () =>
          packageMacRelease(
            {
              appPath,
              channel: "nightly",
              version: NIGHTLY_VERSION,
              sha: TEST_SHA,
              outputDir,
              identity: "-",
              notaryProfile: "goat-notary",
              repoRoot,
              requireNotarization: true,
            },
            okRunner,
          ),
        /Developer ID signing identity/u,
      );

      const rejectedNotaryRunner: CommandRunner = async () => ({
        exitCode: 0,
        stdout: JSON.stringify({ status: "Invalid", id: "sub-bad" }),
        stderr: "",
      });
      await assert.rejects(
        () => notarizeArtifact("/tmp/test.dmg", { profile: "goat-notary" }, rejectedNotaryRunner),
        /notarization rejected with status Invalid \(id=sub-bad\)/u,
      );

      const noRuntimeRunner: CommandRunner = async (program, args) => {
        if (program === "codesign" && args[0] === "-dvv") {
          return {
            exitCode: 0,
            stdout: "",
            stderr: `CodeDirectory v=20400 size=100 flags=0x0(none)\nTeamIdentifier=${GOAT2_APPLE_TEAM_ID}\n`,
          };
        }
        return { exitCode: 0, stdout: "", stderr: "" };
      };
      await assert.rejects(
        () =>
          buildCliArchive(
            {
              appPath,
              outputDir,
              repoRoot,
              version: NIGHTLY_VERSION,
              channel: "nightly",
              sha: TEST_SHA,
              serverRuntimeDir,
              requireNotarization: false,
            },
            noRuntimeRunner,
          ),
        /missing hardened runtime/u,
      );
    } finally {
      await rm(work, { recursive: true, force: true });
    }
  });

  it("refuses an app without a signed, hardened goat2-pen beside goat2-host before notarizing anything", async () => {
    const work = await mkdtemp(join(tmpdir(), "goat2-pkg-pen-"));
    try {
      const { appPath, repoRoot, serverRuntimeDir } = await createFakeAppAndRepo(work);
      const penPath = join(appPath, "Contents", "Resources", "bin", GOAT2_PEN_BINARY);
      const options = {
        appPath, channel: "nightly", version: NIGHTLY_VERSION, sha: TEST_SHA, outputDir: join(work, "out"),
        identity: TEST_IDENTITY, notaryProfile: "goat-notary", repoRoot, serverRuntimeDir, requireNotarization: true,
      } as const;
      const calls: Array<{ program: string; args: readonly string[] }> = [];
      const runnerWith = (penRuntime: boolean): CommandRunner => async (program, args) => {
        calls.push({ program, args });
        if (program === "codesign" && args[0] === "-dvv") {
          const flags = !penRuntime && args[1] === penPath ? "0x0(none)" : "0x10000(runtime)";
          return { exitCode: 0, stdout: "", stderr: `CodeDirectory v=20500 size=100 flags=${flags}\nTeamIdentifier=${GOAT2_APPLE_TEAM_ID}\n` };
        }
        return { exitCode: 0, stdout: "", stderr: "" };
      };

      await rm(penPath);
      await assert.rejects(() => packageMacRelease(options, runnerWith(true)), /Contents\/Resources\/bin\/goat2-pen/u);
      assert.equal(calls.some((c) => c.program === "xcrun"), false, "no notarization of an app without goat2-pen");

      await symlink("/bin/sh", penPath);
      await assert.rejects(() => packageMacRelease(options, runnerWith(true)), /regular file \(not symlink\)/u);
      await rm(penPath);

      await writeFile(penPath, "#!/bin/sh\necho pen\n", { mode: 0o755 });
      calls.length = 0;
      await assert.rejects(() => packageMacRelease(options, runnerWith(false)), /goat2-pen: binary is missing hardened runtime/u);
      assert.ok(
        calls.some((c) => c.program === "codesign" && c.args[0] === "--verify" && c.args.at(-1) === penPath),
        "goat2-pen's own signature is verified",
      );
      assert.equal(calls.some((c) => c.program === "xcrun"), false, "no notarization of an app with an unhardened goat2-pen");
    } finally {
      await rm(work, { recursive: true, force: true });
    }
  });

  it("supports --skip-notarization and parses CLI arguments strictly", async () => {
    const parsed = parsePackageArgs([
      "--app",
      "/tmp/GOAT 2.app",
      "--channel",
      "stable",
      "--version",
      "1.0.0",
      "--sha",
      TEST_SHA,
      "--output-dir",
      "/tmp/out",
      "--identity",
      TEST_IDENTITY,
      "--skip-notarization",
    ]);
    assert.equal(parsed.requireNotarization, false);
    assert.equal(parsed.notaryProfile, "goat-notary");
    assert.throws(() => parsePackageArgs(["--unknown"]));
    assert.throws(() => parsePackageArgs(["--channel", "beta"]));
  });
});

async function seedCrossPlatformRepo(
  baseDir: string,
  platform: "linux" | "windows",
  arch: "x64" | "arm64",
): Promise<{
  readonly repoRoot: string;
  readonly binDir: string;
  readonly electronDist: string;
  readonly pubKeyFile: string;
  readonly serverRuntimeDir: string;
}> {
  const repoRoot = join(baseDir, "repo");
  const binDir = join(baseDir, "target-release");
  const electronDist = join(baseDir, "electron-dist");
  await mkdir(join(repoRoot, "apps", "desktop", "dist"), { recursive: true });
  await mkdir(join(repoRoot, "apps", "desktop", "scripts"), { recursive: true });
  await mkdir(join(repoRoot, "apps", "web", "dist"), { recursive: true });
  await mkdir(join(repoRoot, "assets", "goat2"), { recursive: true });
  for (const helper of GOAT2_SERVER_HELPERS) {
    await mkdir(join(repoRoot, "build", `${helper}-deploy`, "dist"), { recursive: true });
    await mkdir(join(repoRoot, "build", `${helper}-deploy`, "node_modules"), { recursive: true });
    await writeFile(join(repoRoot, "build", `${helper}-deploy`, "package.json"), "{}");
    await writeFile(join(repoRoot, "build", `${helper}-deploy`, "dist", "main.js"), "// helper\n");
  }
  await mkdir(binDir, { recursive: true });
  await mkdir(join(electronDist, "resources"), { recursive: true });

  await writeFile(join(repoRoot, "LICENSE"), "MIT\n");
  await writeFile(join(repoRoot, "NOTICE"), "Notice\n");
  await writeFile(join(repoRoot, "apps", "desktop", "dist", "main.js"), "console.log('ok');\n");
  await writeFile(join(repoRoot, "apps", "desktop", "scripts", "pack-app-asar.ts"), "// stub\n");
  await writeFile(join(repoRoot, "apps", "web", "dist", "index.html"), "<html></html>\n");
  await writeFile(join(repoRoot, "assets", "goat2", "goat2-512.png"), "png");
  await writeFile(join(electronDist, "resources", "default_app.asar"), "default");
  const binBytes = platform === "windows" ? buildMinimalPeBuffer(arch) : buildMinimalElfBuffer(arch);
  await writeFile(join(electronDist, platform === "windows" ? "electron.exe" : "electron"), withElectronFuseWire(binBytes, platform));
  for (const bin of [...GOAT2_CLI_BINARIES, GOAT2_PEN_BINARY]) {
    const name = platform === "windows" ? `${bin}.exe` : bin;
    await writeFile(join(binDir, name), binBytes, { mode: 0o755 });
  }
  await writeFile(join(binDir, platform === "windows" ? `${GOAT2_PEN_BINARY}.exe` : GOAT2_PEN_BINARY), binBytes, { mode: 0o755 });
  // What scripts/release/fetch-server-runtime.ts lays out: the pinned Node, and hc where the target ships it.
  const serverRuntimeDir = join(baseDir, "server-runtime");
  const nodeRel = platform === "windows" ? join("node", "node.exe") : join("node", "bin", "node");
  await mkdir(join(serverRuntimeDir, nodeRel, ".."), { recursive: true });
  await writeFile(join(serverRuntimeDir, nodeRel), binBytes, { mode: 0o755 });
  await writeFile(join(serverRuntimeDir, "node", "LICENSE"), "Node license\n");
  if (platform === "linux") {
    await writeFile(join(serverRuntimeDir, "hc"), binBytes, { mode: 0o755 });
    await writeFile(join(serverRuntimeDir, "libonnxruntime.so"), binBytes, { mode: 0o755 });
    await mkdir(join(serverRuntimeDir, "herdr-core"), { recursive: true });
    await writeFile(join(serverRuntimeDir, "herdr-core", "LICENSE"), "Apache-2.0\n");
    await writeFile(join(serverRuntimeDir, "herdr-core", "THIRD-PARTY-NOTICES"), "notices\n");
    await writeFile(join(serverRuntimeDir, "cua-driver"), binBytes, { mode: 0o755 });
    await writeFile(join(serverRuntimeDir, "cua-cursor-theme"), binBytes, { mode: 0o755 });
    await mkdir(join(serverRuntimeDir, "wayland-helper", "winrects@cua"), { recursive: true });
    await writeFile(join(serverRuntimeDir, "wayland-helper", "install.sh"), "#!/usr/bin/env sh\n", { mode: 0o755 });
    await writeFile(join(serverRuntimeDir, "wayland-helper", "winrects@cua", "metadata.json"), '{"uuid":"winrects@cua"}\n');
    await writeFile(join(serverRuntimeDir, "wayland-helper", "winrects@cua", "extension.js"), "// ext\n");
  } else {
    await writeFile(join(serverRuntimeDir, "hc.exe"), buildMinimalPeBuffer("x64"));
    await writeFile(join(serverRuntimeDir, "onnxruntime.dll"), binBytes);
    await mkdir(join(serverRuntimeDir, "conpty", "x64"), { recursive: true });
    await writeFile(join(serverRuntimeDir, "conpty", "conpty.dll"), buildMinimalPeBuffer("x64"));
    await writeFile(join(serverRuntimeDir, "conpty", "x64", "OpenConsole.exe"), buildMinimalPeBuffer("x64"));
    await mkdir(join(serverRuntimeDir, "herdr-core", "THIRD-PARTY-NOTICES"), { recursive: true });
    await writeFile(join(serverRuntimeDir, "herdr-core", "LICENSE"), "Apache-2.0\n");
    await writeFile(join(serverRuntimeDir, "herdr-core", "THIRD-PARTY-NOTICES", "herdr-core.txt"), "notices\n");
    await writeFile(join(serverRuntimeDir, "cua-driver.exe"), binBytes);
    await writeFile(join(serverRuntimeDir, "cua-cursor-theme.exe"), binBytes);
    await writeFile(join(serverRuntimeDir, "cua-driver-uia.exe"), binBytes);
  }
  const { publicKey } = generateKeyPairSync("ed25519");
  const pubKeyFile = join(baseDir, "release-public-key.pem");
  await writeFile(pubKeyFile, publicKey.export({ type: "spki", format: "pem" }).toString());
  return { repoRoot, binDir, electronDist, pubKeyFile, serverRuntimeDir };
}

async function listTree(root: string, rel = ""): Promise<string[]> {
  const out: string[] = [];
  for (const entry of await readdir(join(root, rel), { withFileTypes: true })) {
    const child = rel === "" ? entry.name : `${rel}/${entry.name}`;
    if (entry.isSymbolicLink()) out.push(`${child}@`);
    else if (entry.isDirectory()) out.push(`${child}/`, ...(await listTree(root, child)));
    else out.push(child);
  }
  return out;
}

describe("packagePlatformRelease", () => {
  it("packages a Linux server archive (host only) with every helper, Node and hc, and refuses a missing or linked piece", async () => {
    const work = await mkdtemp(join(tmpdir(), "goat2-pkg-server-"));
    try {
      const { repoRoot, binDir, serverRuntimeDir, pubKeyFile } = await seedCrossPlatformRepo(work, "linux", "x64");
      const outputDir = join(work, "out");
      let staged: string[] = [];
      const runner: CommandRunner = async (program, args) => {
        if (program === "tar" && args[0] === "-czf") {
          staged = await listTree(join(args[3] ?? "", args[4] ?? ""));
          await writeFile(args[1] ?? "", "fake-tar");
          return { exitCode: 0, stdout: "", stderr: "" };
        }
        throw new Error(`unexpected command ${program} ${args.join(" ")}`);
      };
      const options = {
        platform: "linux", arch: "x64", channel: "nightly", version: NIGHTLY_VERSION, sha: TEST_SHA,
        binDir, outputDir, repoRoot, serverRuntimeDir, hostOnly: true, publicKeyFile: pubKeyFile,
      } as const;

      const res = await packagePlatformRelease(options, runner);
      assert.equal(res.hostArchivePath, join(outputDir, "goat2-host-linux-x64.tar.gz"));
      assert.equal(res.desktopPackagePath, null);
      for (const rel of requiredServerArchiveEntries("linux", "x64")) {
        assert.ok(staged.includes(rel), `server archive lacks ${rel}: ${staged.join(", ")}`);
      }
      assert.deepEqual(staged.filter((e) => e.endsWith("@")), [], "the server archive holds no symlinks");

      // The host's updater checks SHA256SUMS.sig with the release key, so a server archive is never built without it.
      const { publicKeyFile: _key, ...withoutKey } = options;
      await assert.rejects(() => packagePlatformRelease(withoutKey, runner), /needs the release public key/u);

      await rm(join(repoRoot, "build", "forge-helper-deploy", "dist", "main.js"));
      await assert.rejects(() => packagePlatformRelease(options, runner), /server archive is missing forge-helper\/dist\/main\.js/u);
      await writeFile(join(repoRoot, "build", "forge-helper-deploy", "dist", "main.js"), "// helper\n");

      await rm(join(repoRoot, "build", "speech-helper-deploy", "dist", "main.js"));
      await assert.rejects(() => packagePlatformRelease(options, runner), /server archive is missing speech-helper\/dist\/main\.js/u);
      await writeFile(join(repoRoot, "build", "speech-helper-deploy", "dist", "main.js"), "// helper\n");

      await rm(join(serverRuntimeDir, "hc"));
      await assert.rejects(() => packagePlatformRelease(options, runner), /herdr-core hc/u);
      await writeFile(join(serverRuntimeDir, "hc"), buildMinimalElfBuffer("x64"), { mode: 0o755 });

      // Missing Linux CUA driver companion (wayland-helper/winrects@cua/metadata.json) fails closed.
      await rm(join(serverRuntimeDir, "wayland-helper", "winrects@cua", "metadata.json"));
      await assert.rejects(
        () => packagePlatformRelease(options, runner),
        /wayland-helper\/winrects@cua\/metadata\.json/u,
      );
      await writeFile(
        join(serverRuntimeDir, "wayland-helper", "winrects@cua", "metadata.json"),
        '{"uuid":"winrects@cua"}\n',
      );

      // The Pen 2 node ships beside goat2-host: no goat2-pen in --bin-dir (scripts/release/build-pen.sh) builds no archive,
      // and neither does one built for the wrong architecture.
      await rm(join(binDir, GOAT2_PEN_BINARY));
      await assert.rejects(() => packagePlatformRelease(options, runner), /Pen 2 node goat2-pen/u);
      await writeFile(join(binDir, GOAT2_PEN_BINARY), buildMinimalElfBuffer("arm64"), { mode: 0o755 });
      await assert.rejects(() => packagePlatformRelease(options, runner), /ELF architecture mismatch for Pen 2 node goat2-pen/u);
      await writeFile(join(binDir, GOAT2_PEN_BINARY), buildMinimalElfBuffer("x64"), { mode: 0o755 });

      // An isolated pnpm layout (package symlinks) cannot be installed by install-goat2-server.sh, which refuses links.
      const nm = join(repoRoot, "build", "engine-helper-deploy", "node_modules");
      await mkdir(join(nm, "real-dep"), { recursive: true });
      await symlink("real-dep", join(nm, "linked-dep"));
      await assert.rejects(() => packagePlatformRelease(options, runner), /helper deploy must be link-free/u);
    } finally {
      await rm(work, { recursive: true, force: true });
    }
  });

  it("packages Linux host tar.gz and desktop tar.gz with goat2-desktop-nightly, wrapper script, .desktop entry, and public key", async () => {
    const work = await mkdtemp(join(tmpdir(), "goat2-pkg-linux-"));
    try {
      const { repoRoot, binDir, electronDist, pubKeyFile, serverRuntimeDir } = await seedCrossPlatformRepo(work, "linux", "x64");
      const outputDir = join(work, "out");
      let sawDesktopEntry = false;
      let sawWrapper = false;
      let sawRenamedExe = false;
      let sawPubKey = false;
      let removedDefaultAsar = false;

      const runner: CommandRunner = async (program, args) => {
        if (program === process.execPath && args[0]?.endsWith("pack-app-asar.ts")) {
          packDirectoryToAsar(args[1] ?? "", args[2] ?? "");
          return { exitCode: 0, stdout: "packed", stderr: "" };
        }
        if (program === "tar" && args[0] === "-czf") {
          const outTar = args[1] ?? "";
          const parent = args[3] ?? "";
          const stem = args[4] ?? "";
          if (stem.startsWith("GOAT-2-")) {
            const root = join(parent, stem);
            sawRenamedExe = (await lstat(join(root, "goat2-desktop-nightly"))).isFile();
            const wrapperTxt = await readFile(join(root, "goat2-desktop-nightly.sh"), "utf8");
            if (process.platform !== "win32") assert.ok((await lstat(join(root, "goat2-desktop-nightly.sh"))).mode & 0o111, "archived launcher is executable");
            sawWrapper = wrapperTxt.includes("goat2-desktop-nightly") && wrapperTxt.startsWith("#!/usr/bin/env sh\n");
            const desktopTxt = await readFile(join(root, "goat2-desktop-nightly.desktop"), "utf8");
            sawDesktopEntry =
              desktopTxt.includes("Exec=goat2-desktop-nightly.sh %U") &&
              desktopTxt.includes("TryExec=goat2-desktop-nightly.sh") &&
              validateLinuxDesktopEntryExec(desktopTxt, "nightly") === null;
            sawPubKey = (await readFile(join(root, "resources", "release-public-key.pem"), "utf8")).includes("BEGIN PUBLIC KEY");
            assert.deepEqual((await verifyDesktopFuses("linux", root, join(root, "goat2-desktop-nightly"))).issues, [], "the archived Linux exe carries the release fuses");
            assert.ok((await lstat(join(root, "resources", "bin", "hc"))).isFile());
            const pen = await lstat(join(root, "resources", "bin", GOAT2_PEN_BINARY));
            assert.ok(pen.isFile() && (pen.mode & 0o111) !== 0, "resources/bin/goat2-pen is an executable file beside goat2-host");
            assert.ok((await lstat(join(root, "resources", "bin", "libonnxruntime.so"))).isFile());
            assert.ok((await lstat(join(root, "resources", "bin", "cua-driver"))).isFile());
            assert.ok((await lstat(join(root, "resources", "bin", "cua-cursor-theme"))).isFile());
            assert.ok((await lstat(join(root, "resources", "bin", "wayland-helper", "install.sh"))).isFile());
            assert.ok((await lstat(join(root, "resources", "bin", "wayland-helper", "winrects@cua", "metadata.json"))).isFile());
            assert.ok((await lstat(join(root, "resources", "bin", "wayland-helper", "winrects@cua", "extension.js"))).isFile());
            assert.ok((await lstat(join(root, "resources", "browser-helper", "dist", "main.js"))).isFile());
            try {
              await lstat(join(root, "resources", "default_app.asar"));
            } catch {
              removedDefaultAsar = true;
            }
          }
          await writeFile(outTar, "fake-tar");
          return { exitCode: 0, stdout: "", stderr: "" };
        }
        return { exitCode: 0, stdout: "", stderr: "" };
      };

      const res = await packagePlatformRelease(
        {
          platform: "linux",
          arch: "x64",
          channel: "nightly",
          version: NIGHTLY_VERSION,
          sha: TEST_SHA,
          binDir,
          outputDir,
          publicKeyFile: pubKeyFile,
          repoRoot,
          electronDist,
          serverRuntimeDir,
        },
        runner,
      );

      assert.equal(res.hostArchivePath, join(outputDir, "goat2-host-linux-x64.tar.gz"));
      assert.equal(res.desktopPackagePath, join(outputDir, `GOAT-2-nightly-${NIGHTLY_VERSION}-${TEST_SHORT_SHA}-linux-x64.tar.gz`));
      assert.equal(sawRenamedExe, true);
      assert.equal(sawWrapper, true);
      assert.equal(sawDesktopEntry, true);
      assert.equal(sawPubKey, true);
      assert.equal(removedDefaultAsar, true);
    } finally {
      await rm(work, { recursive: true, force: true });
    }
  });

  it("packages Windows host zip and safe NSIS setup exe and rejects wrong binary architectures", async () => {
    const work = await mkdtemp(join(tmpdir(), "goat2-pkg-win-"));
    try {
      const { repoRoot, binDir, electronDist, pubKeyFile, serverRuntimeDir } = await seedCrossPlatformRepo(work, "windows", "arm64");
      // R5-P1-1: Seed a hoisted link-free helper tree with transitive deps + .bin shim.
      const helperNm = join(repoRoot, "build", "engine-helper-deploy", "node_modules");
      await mkdir(join(helperNm, "@bufbuild", "protobuf"), { recursive: true });
      await writeFile(join(helperNm, "@bufbuild", "protobuf", "package.json"), JSON.stringify({ name: "@bufbuild/protobuf", type: "module", main: "index.js" }));
      await writeFile(join(helperNm, "@bufbuild", "protobuf", "index.js"), "export const protoOk = true;\n");
      await mkdir(join(helperNm, "@cursor", "sdk"), { recursive: true });
      await writeFile(join(helperNm, "@cursor", "sdk", "package.json"), JSON.stringify({ name: "@cursor/sdk", type: "module", main: "index.js" }));
      await writeFile(join(helperNm, "@cursor", "sdk", "index.js"), 'import { protoOk } from "@bufbuild/protobuf"; export const sdkOk = protoOk;\n');
      await mkdir(join(helperNm, ".bin"), { recursive: true });
      await writeFile(join(helperNm, ".bin", "rg.cmd"), "@echo off\r\n");
      const outputDir = join(work, "out");
      let nsiScript = "";
      let stagedFuseIssues: readonly string[] | undefined;
      let zipCalled = false;

      const runner: CommandRunner = async (program, args, options) => {
        if (program === process.execPath && args[0]?.endsWith("pack-app-asar.ts")) {
          packDirectoryToAsar(args[1] ?? "", args[2] ?? "");
          return { exitCode: 0, stdout: "", stderr: "" };
        }
        if (program === "pwsh") {
          zipCalled = true;
          const dst = options?.env?.["GOAT2_ZIP_DST"] ?? "";
          const src = options?.env?.["GOAT2_ZIP_SRC"] ?? "";
          await assert.rejects(() => lstat(join(src, "speech-helper")), { code: "ENOENT" });
          await writeFile(dst, "PK-zip");
          return { exitCode: 0, stdout: "", stderr: "" };
        }
        if (program === "makensis") {
          nsiScript = await readFile(args[0] ?? "", "utf8");
          const stageDir = /File \/r "([^"]+)\\\*\.\*"/u.exec(nsiScript)?.[1] ?? "";
          stagedFuseIssues = (await verifyDesktopFuses("windows", stageDir, join(stageDir, "GOAT 2.exe"))).issues;
          await assert.rejects(() => lstat(join(stageDir, "resources", "speech-helper")), { code: "ENOENT" });
          const outMatch = /OutFile "([^"]+)"/u.exec(nsiScript);
          if (outMatch?.[1]) await writeFile(outMatch[1], buildMinimalNsisPeBuffer("x86"));
          return { exitCode: 0, stdout: "", stderr: "" };
        }
        return { exitCode: 0, stdout: "", stderr: "" };
      };

      const res = await packagePlatformRelease(
        {
          platform: "windows",
          arch: "arm64",
          channel: "stable",
          version: "1.0.0",
          sha: TEST_SHA,
          binDir,
          outputDir,
          publicKeyFile: pubKeyFile,
          repoRoot,
          electronDist,
          serverRuntimeDir,
        },
        runner,
      );

      assert.equal(zipCalled, true);
      assert.equal(res.hostArchivePath, join(outputDir, "goat2-host-windows-arm64.zip"));
      assert.equal(res.desktopPackagePath, join(outputDir, `GOAT-2-stable-1.0.0-${TEST_SHORT_SHA}-win-arm64-setup.exe`));
      assert.match(nsiScript, /RequestExecutionLevel user/u);
      assert.deepEqual(stagedFuseIssues, [], "NSIS packs an exe with the release fuses and the app.asar integrity resource");
      assert.match(nsiScript, /\$LOCALAPPDATA\\Programs\\GOAT 2/u);
      assert.match(nsiScript, /WriteUninstaller/u);
      // makensis cannot open paths over MAX_PATH: stage under a short folder, not the 70-character setup name.
      assert.match(nsiScript, /File \/r "[^"]*[\\/]stage[\\/]app\\\*\.\*"/u);
      // R3-P2-2: Never emit wildcards or RMDir /r anywhere in Uninstall; delete only exact staged files/dirs.
      assert.doesNotMatch(nsiScript, /RMDir \/r/u);
      assert.doesNotMatch(nsiScript, /Delete "\$INSTDIR\\[^"]*\*/u);
      assert.match(nsiScript, /Delete "\$INSTDIR\\GOAT 2\.exe"/u);
      assert.match(nsiScript, /Delete "\$INSTDIR\\resources\\app\.asar"/u);
      assert.match(nsiScript, /SetRegView 64/u);
      assert.match(nsiScript, /QuietUninstallString/u);
      assert.match(nsiScript, /Delete "\$INSTDIR\\resources\\bin\\goat2-host\.exe"/u);
      assert.match(nsiScript, /Delete "\$INSTDIR\\resources\\bin\\hc\.exe"/u);
      assert.match(nsiScript, /Delete "\$INSTDIR\\resources\\bin\\goat2-pen\.exe"/u);
      assert.match(nsiScript, /Delete "\$INSTDIR\\resources\\bin\\onnxruntime\.dll"/u);
      assert.match(nsiScript, /Delete "\$INSTDIR\\resources\\bin\\cua-driver\.exe"/u);
      assert.match(nsiScript, /Delete "\$INSTDIR\\resources\\bin\\cua-cursor-theme\.exe"/u);
      assert.match(nsiScript, /Delete "\$INSTDIR\\resources\\bin\\cua-driver-uia\.exe"/u);
      assert.match(nsiScript, /Delete "\$INSTDIR\\resources\\bin\\conpty\\conpty\.dll"/u);
      assert.match(nsiScript, /Delete "\$INSTDIR\\resources\\browser-helper\\dist\\main\.js"/u);
      // R5-P1-1: Hoisted helper packages appear as exact Delete/RMDir targets.
      assert.match(nsiScript, /Delete "\$INSTDIR\\resources\\engine-helper\\node_modules\\@bufbuild\\protobuf\\index\.js"/u);
      assert.match(nsiScript, /Delete "\$INSTDIR\\resources\\engine-helper\\node_modules\\@cursor\\sdk\\index\.js"/u);
      assert.match(nsiScript, /RMDir "\$INSTDIR\\resources\\bin"/u);
      assert.match(nsiScript, /RMDir "\$INSTDIR\\resources"/u);
      assert.match(nsiScript, /RMDir "\$INSTDIR"/u);

      // R5-P1-1: Isolated pnpm directory symlinks must fail closed on Windows (require hoisted deploy).
      const isolatedLink = join(helperNm, "isolated-dep");
      await symlink("@bufbuild/protobuf", isolatedLink);
      await assert.rejects(
        () =>
          packagePlatformRelease(
            {
              platform: "windows",
              arch: "arm64",
              channel: "stable",
              version: "1.0.0",
              sha: TEST_SHA,
              binDir,
              outputDir,
              publicKeyFile: pubKeyFile,
              repoRoot,
              electronDist,
              serverRuntimeDir,
            },
            runner,
          ),
        /helper deploy must be link-free/u,
      );
      await rm(isolatedLink, { force: true });

      // R5-P1-1: Symlink escaping outside the helper root must fail closed on Windows.
      const outsideSecret = join(work, "outside-secret.txt");
      await writeFile(outsideSecret, "do-not-bundle");
      const escapeLink = join(helperNm, ".bin", "escape.cmd");
      await symlink(outsideSecret, escapeLink);
      await assert.rejects(
        () =>
          packagePlatformRelease(
            {
              platform: "windows",
              arch: "arm64",
              channel: "stable",
              version: "1.0.0",
              sha: TEST_SHA,
              binDir,
              outputDir,
              publicKeyFile: pubKeyFile,
              repoRoot,
              electronDist,
              serverRuntimeDir,
            },
            runner,
          ),
        /symlink escape outside helper root/u,
      );
      await rm(escapeLink, { force: true });

      // Wrong arch (requesting x64 with arm64 PE binaries) must be rejected before packing.
      await rm(join(serverRuntimeDir, "cua-driver-uia.exe"));
      await assert.rejects(
        () =>
          packagePlatformRelease(
            {
              platform: "windows",
              arch: "arm64",
              channel: "stable",
              version: "1.0.0",
              sha: TEST_SHA,
              binDir,
              outputDir,
              publicKeyFile: pubKeyFile,
              repoRoot,
              electronDist,
              serverRuntimeDir,
            },
            runner,
          ),
        /cua-driver-uia\.exe/u,
      );
      await writeFile(join(serverRuntimeDir, "cua-driver-uia.exe"), buildMinimalPeBuffer("arm64"));

      await assert.rejects(
        () =>
          packagePlatformRelease(
            {
              platform: "windows",
              arch: "x64",
              channel: "stable",
              version: "1.0.0",
              sha: TEST_SHA,
              binDir,
              outputDir,
              publicKeyFile: pubKeyFile,
              repoRoot,
              electronDist,
              serverRuntimeDir,
            },
            runner,
          ),
        /PE architecture mismatch/u,
      );

      // 4-byte MZ stub must be rejected before packing.
      await writeFile(join(binDir, "goat2-host.exe"), Buffer.from([0x4d, 0x5a, 0x90, 0x00]));
      await assert.rejects(
        () =>
          packagePlatformRelease(
            {
              platform: "windows",
              arch: "arm64",
              channel: "stable",
              version: "1.0.0",
              sha: TEST_SHA,
              binDir,
              outputDir,
              publicKeyFile: pubKeyFile,
              repoRoot,
              electronDist,
              serverRuntimeDir,
            },
            runner,
          ),
        /Invalid PE binary/u,
      );

      const parsed = parsePackagePlatformArgs([
        "--platform", "linux", "--arch", "arm64", "--channel", "stable",
        "--version", "1.0.0", "--sha", TEST_SHA, "--bin-dir", binDir, "--output-dir", outputDir,
        "--server-runtime-dir", serverRuntimeDir, "--host-only",
      ]);
      assert.equal(parsed.platform, "linux");
      assert.equal(parsed.arch, "arm64");
      assert.equal(parsed.serverRuntimeDir, serverRuntimeDir);
      assert.equal(parsed.hostOnly, true);
      assert.throws(
        () => parsePackagePlatformArgs([
          "--platform", "linux", "--arch", "arm64", "--channel", "stable",
          "--version", "1.0.0", "--sha", TEST_SHA, "--bin-dir", binDir, "--output-dir", outputDir,
        ]),
        /--server-runtime-dir/u,
      );
      assert.throws(() => parsePackagePlatformArgs(["--platform", "darwin"]));
    } finally {
      await rm(work, { recursive: true, force: true });
    }
  });

  it("refuses a Linux or Windows desktop bundle without goat2-pen beside goat2-host, or with a goat2-pen for another arch", async () => {
    for (const platform of ["linux", "windows"] as const) {
      const work = await mkdtemp(join(tmpdir(), `goat2-pkg-pen-${platform}-`));
      try {
        const { repoRoot, binDir, electronDist, pubKeyFile, serverRuntimeDir } = await seedCrossPlatformRepo(work, platform, "x64");
        const penName = platform === "windows" ? `${GOAT2_PEN_BINARY}.exe` : GOAT2_PEN_BINARY;
        const ok: CommandResult = { exitCode: 0, stdout: "", stderr: "" };
        const runner: CommandRunner = async (program, args, options) => {
          if (program === process.execPath && args[0]?.endsWith("pack-app-asar.ts")) packDirectoryToAsar(args[1] ?? "", args[2] ?? "");
          else if (program === "tar" && args[0] === "-czf") await writeFile(args[1] ?? "", "fake-tar");
          else if (program === "pwsh") await writeFile(options?.env?.["GOAT2_ZIP_DST"] ?? "", "PK-zip");
          else if (program === "makensis") {
            const outMatch = /OutFile "([^"]+)"/u.exec(await readFile(args[0] ?? "", "utf8"));
            if (outMatch?.[1]) await writeFile(outMatch[1], buildMinimalNsisPeBuffer("x86"));
          }
          return ok;
        };
        const options = {
          platform, arch: "x64", channel: "nightly", version: NIGHTLY_VERSION, sha: TEST_SHA, binDir,
          outputDir: join(work, "out"), publicKeyFile: pubKeyFile, repoRoot, electronDist, serverRuntimeDir,
        } as const;
        assert.ok((await packagePlatformRelease(options, runner)).desktopPackagePath !== null);

        await rm(join(binDir, penName));
        await assert.rejects(() => packagePlatformRelease(options, runner), /goat2-pen/u, `${platform}: missing goat2-pen is refused`);

        const wrongArch = platform === "windows" ? buildMinimalPeBuffer("arm64") : buildMinimalElfBuffer("arm64");
        await writeFile(join(binDir, penName), wrongArch, { mode: 0o755 });
        await assert.rejects(
          () => packagePlatformRelease(options, runner),
          /architecture mismatch for [^\n]*goat2-pen/u,
          `${platform}: an arm64 goat2-pen in an x64 bundle is refused`,
        );
      } finally {
        await rm(work, { recursive: true, force: true });
      }
    }
  });
});
