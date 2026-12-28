import assert from "node:assert/strict";
import { createHash, generateKeyPairSync } from "node:crypto";
import { lstat, mkdir, mkdtemp, readdir, readFile, rm, symlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, it } from "node:test";
import {
  ALL_TARGET_KEYS,
  GOAT2_APPLE_TEAM_ID,
  GOAT2_ASIDE_ACP_BINARY,
  GOAT2_CLI_BINARIES,
  GOAT2_PEN_BINARY,
  GOAT2_PEN_BINARIES,
  GOAT2_PEN_RUST_BINARY,
  GOAT2_SANDBOX_BINARY,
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
import { LEGACY_BROWSER_HELPER_ENTRIES, LEGACY_ENGINE_HELPER_ENTRIES, LEGACY_FORGE_HELPER_ENTRIES } from "./server-archive-layout.ts";
import {
  buildMinimalElfBuffer,
  buildMinimalNsisPeBuffer,
  buildMinimalPeBuffer,
  validateLinuxDesktopEntryExec,
} from "./verify-binary-format.ts";
import { verifyDesktopFuses } from "./desktop-fuses.ts";
import { packDirectoryToAsar } from "../../apps/desktop/scripts/pack-app-asar.ts";
import { gzipHelp, releaseTarInputs, seedCrossPlatformRepo, TEST_BUILD_VERSION } from "./release-test-fixtures.ts";

const TEST_SHA = "a1b2c3d4e5f60718293a4b5c6d7e8f9012345678";
const TEST_SHORT_SHA = "a1b2c3d4e5f6";
const TEST_IDENTITY = `Developer ID Application: GOAT Inc. (${GOAT2_APPLE_TEAM_ID})`;
const NIGHTLY_VERSION = "0.2.0-nightly.20261203.1";

async function createFakeAppAndRepo(baseDir: string): Promise<{ appPath: string; repoRoot: string }> {
  const appPath = join(baseDir, "GOAT 2 (Nightly).app");
  const resDir = join(appPath, "Contents", "Resources");
  const binDir = join(resDir, "bin");
  await mkdir(binDir, { recursive: true });
  await writeFile(join(appPath, "Contents", "Info.plist"), "<plist version=\"1.0\"><dict/></plist>");
  for (const bin of [...GOAT2_CLI_BINARIES, ...GOAT2_PEN_BINARIES, GOAT2_SANDBOX_BINARY, GOAT2_ASIDE_ACP_BINARY, "hc"]) {
    await writeFile(join(binDir, bin), `#!/bin/sh\necho ${bin}\n`, { mode: 0o755 });
  }
  for (const pen of GOAT2_PEN_BINARIES) await writeFile(join(binDir, pen), "#!/bin/sh\necho pen\n", { mode: 0o755 });
  await mkdir(join(resDir, "herdr-core"), { recursive: true });
  await writeFile(join(resDir, "herdr-core", "LICENSE"), "Apache-2.0\n");
  await writeFile(join(resDir, "herdr-core", "THIRD-PARTY-NOTICES"), "notices\n");
  await writeFile(join(resDir, "THIRD-PARTY-NOTICES.txt"), "notices\n");
  const { publicKey } = generateKeyPairSync("ed25519");
  await writeFile(join(resDir, "release-public-key.pem"), publicKey.export({ type: "spki", format: "pem" }).toString());
  for (const helper of GOAT2_SERVER_HELPERS) {
    await mkdir(join(resDir, helper, "dist"), { recursive: true });
    await mkdir(join(resDir, helper, "node_modules"), { recursive: true });
    await writeFile(join(resDir, helper, "package.json"), "{}");
    await writeFile(join(resDir, helper, "dist", "main.js"), "// helper\n");
  }
  await mkdir(join(binDir, "speech-engine", "licenses"), { recursive: true });
  await writeFile(join(binDir, "speech-engine", "contract.json"), "{}");
  await writeFile(join(binDir, "speech-engine", "libtranscribe.dylib"), "lib\n");
  await writeFile(join(binDir, "speech-engine", "licenses", "LICENSE"), "MIT\n");
  const repoRoot = join(baseDir, "repo");
  await mkdir(join(repoRoot, "apps", "desktop", "resources"), { recursive: true });
  await writeFile(join(repoRoot, "LICENSE"), "MIT License\n");
  await writeFile(join(repoRoot, "NOTICE"), "GOAT 2 Notice\n");
  await writeFile(join(repoRoot, "apps", "desktop", "resources", "entitlements.mac.renderer.plist"), "<plist><dict/></plist>\n");
  return { appPath, repoRoot };
}

/** What the updater of a host from before the speech worker requires of an update archive, checked by that host before it
 * runs anything new (scripts/install-goat2-server.sh linux_server_pieces / darwin_server_pieces at c4a7d510bcb, which
 * crates/goat2-host-service/src/update/server_archive.rs required_entries mirrors). */
const PRE_SPEECH_WORKER_UPDATER_LINUX = "goat2-host goat2 goat2-acp-mcp-bridge goat2-screen-cell goat2-pen libonnxruntime.so LICENSE NOTICE runtime-manifest.json release-public-key.pem node/bin/node node/LICENSE engine-helper/package.json engine-helper/dist/main.js engine-helper/node_modules/ forge-helper/package.json forge-helper/dist/main.js forge-helper/node_modules/ browser-helper/package.json browser-helper/dist/main.js browser-helper/node_modules/ hc herdr-core/LICENSE herdr-core/THIRD-PARTY-NOTICES speech-helper/package.json speech-helper/dist/main.js speech-helper/node_modules/".split(" ");
const PRE_SPEECH_WORKER_UPDATER_DARWIN = "goat2-host goat2 goat2-acp-mcp-bridge goat2-screen-cell goat2-pen LICENSE NOTICE runtime-manifest.json release-public-key.pem node/bin/node node/LICENSE engine-helper/package.json engine-helper/dist/main.js engine-helper/node_modules/ forge-helper/package.json forge-helper/dist/main.js forge-helper/node_modules/ browser-helper/package.json browser-helper/dist/main.js browser-helper/node_modules/ hc herdr-core/LICENSE herdr-core/THIRD-PARTY-NOTICES speech-helper/package.json speech-helper/dist/main.js speech-helper/node_modules/".split(" ");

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
  it("keeps symbol stripping on the macOS host package when optimizing for size", async () => {
    const script = await readFile(new URL("../build-dev-app.sh", import.meta.url), "utf8");
    const build = script.replaceAll("\\\n", " ").split("\n").find((line) =>
      line.includes("cargo build --release") && line.includes("-p goat2-host"),
    );
    assert.ok(build);
    assert.ok(build.includes('profile.release.package.goat2-host.opt-level="s"'));
    assert.ok(build.includes('profile.release.package.goat2-host.strip="symbols"'));
  });

  it("notarizes, staples, builds signed DMG/ZIP/CLI archive, and cleans up temp dirs", async () => {
    const work = await mkdtemp(join(tmpdir(), "goat2-pkg-test-"));
    try {
      const { appPath, repoRoot } = await createFakeAppAndRepo(work);
      const outputDir = join(work, "out");
      const calls: Array<{ program: string; args: readonly string[]; env?: CommandOptions["env"] }> = [];
      let sawApplicationsSymlink = false;
      let capturedRuntimeManifest: Record<string, unknown> | null = null;
      let capturedStageParent = "";
      let capturedMacServerFiles: string[] = [];
      let nodeStandInIsScreenCell = false;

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
        if (program === "gzip") return gzipHelp;
        if (program === "tar") {
          const { archive: outTar, parent: parentDir, stem } = releaseTarInputs(args);
          capturedStageParent = parentDir;
          capturedMacServerFiles = await listTree(join(parentDir, stem));
          nodeStandInIsScreenCell = (await readFile(join(parentDir, stem, "node", "bin", "node"))).equals(await readFile(join(parentDir, stem, "goat2-screen-cell")));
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
          requireNotarization: true,
        },
        runner,
      );

      assert.equal(result.shortSha, TEST_SHORT_SHA);
      assert.equal(result.notarized, true);
      assert.equal(result.dmgPath, join(outputDir, macDmgFileName("nightly", NIGHTLY_VERSION, TEST_SHORT_SHA)));
      assert.equal(result.zipPath, join(outputDir, macZipFileName("nightly", NIGHTLY_VERSION, TEST_SHORT_SHA)));
      assert.equal(result.cliArchivePath, join(outputDir, cliArchiveFileName("darwin", "arm64")));
      assert.equal(sawApplicationsSymlink, true);
      for (const rel of requiredServerArchiveEntries("darwin", "arm64")) {
        assert.ok(capturedMacServerFiles.includes(rel), `macOS server archive lacks ${rel}`);
      }
      for (const rel of [GOAT2_SANDBOX_BINARY, GOAT2_ASIDE_ACP_BINARY]) assert.ok(capturedMacServerFiles.includes(rel), `macOS server archive lacks ${rel}`);
      for (const rel of PRE_SPEECH_WORKER_UPDATER_DARWIN) {
        assert.ok(capturedMacServerFiles.includes(rel), `a host from before the speech worker refuses this update: it lacks ${rel}`);
      }
      assert.deepEqual(capturedMacServerFiles.filter((e) => e.endsWith("@")), [], "macOS server archive holds no symlinks");
      assert.ok(nodeStandInIsScreenCell, "node/bin/node is a copy of the signed goat2-screen-cell");
      const standInCodesign = calls.filter((c) => c.program === "codesign" && c.args.some((a) => a.endsWith("node/bin/node")));
      assert.ok(!standInCodesign.some((c) => c.args.includes("--sign")), "the stand-in keeps goat2-screen-cell's signature");
      assert.ok(standInCodesign.some((c) => c.args.includes("--verify")), "the stand-in's signature is checked");

      assert.deepEqual(capturedRuntimeManifest, {
        schemaVersion: 1,
        version: NIGHTLY_VERSION,
        channel: "nightly",
        commit: TEST_SHA,
        platform: "darwin",
        arch: "arm64",
        binaries: [...GOAT2_CLI_BINARIES, ...GOAT2_PEN_BINARIES, GOAT2_SANDBOX_BINARY, GOAT2_ASIDE_ACP_BINARY],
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
      assert.equal(tarCall?.args.at(-1), cliArchiveStem("darwin", "arm64"));

      // Verify temp CLI staging directory was removed in finally.
      await assert.rejects(() => lstat(capturedStageParent));
    } finally {
      await rm(work, { recursive: true, force: true });
    }
  });

  it("rejects ad-hoc signing identity, rejected notarization, and missing hardened runtime", async () => {
    const work = await mkdtemp(join(tmpdir(), "goat2-pkg-fail-"));
    try {
      const { appPath, repoRoot } = await createFakeAppAndRepo(work);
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

  for (const penName of [...GOAT2_PEN_BINARIES, GOAT2_SANDBOX_BINARY]) it(`refuses an app without a signed, hardened ${penName} beside goat2-host before notarizing anything`, async () => {
    const work = await mkdtemp(join(tmpdir(), "goat2-pkg-pen-"));
    try {
      const { appPath, repoRoot } = await createFakeAppAndRepo(work);
      const penPath = join(appPath, "Contents", "Resources", "bin", penName);
      const options = {
        appPath, channel: "nightly", version: NIGHTLY_VERSION, sha: TEST_SHA, outputDir: join(work, "out"),
        identity: TEST_IDENTITY, notaryProfile: "goat-notary", repoRoot, requireNotarization: true,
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
      await assert.rejects(() => packageMacRelease(options, runnerWith(true)), (e: Error) => e.message.includes(`Contents/Resources/bin/${penName}:`));
      assert.equal(calls.some((c) => c.program === "xcrun"), false, `no notarization of an app without ${penName}`);

      await symlink("/bin/sh", penPath);
      await assert.rejects(() => packageMacRelease(options, runnerWith(true)), /regular file \(not symlink\)/u);
      await rm(penPath);

      await writeFile(penPath, "#!/bin/sh\necho pen\n", { mode: 0o755 });
      calls.length = 0;
      await assert.rejects(() => packageMacRelease(options, runnerWith(false)), (e: Error) => e.message.includes(`${penName}: binary is missing hardened runtime`));
      assert.ok(
        calls.some((c) => c.program === "codesign" && c.args[0] === "--verify" && c.args.at(-1) === penPath),
        `${penName}'s own signature is verified`,
      );
      assert.equal(calls.some((c) => c.program === "xcrun"), false, `no notarization of an app with an unhardened ${penName}`);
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
  it("packages a Linux server archive (host only) with every piece and hc, and refuses a missing or linked piece", async () => {
    const work = await mkdtemp(join(tmpdir(), "goat2-pkg-server-"));
    try {
      const { repoRoot, binDir, serverRuntimeDir, pubKeyFile } = await seedCrossPlatformRepo(work, "linux", "x64");
      const outputDir = join(work, "out");
      let staged: string[] = [];
      const runner: CommandRunner = async (program, args) => {
        if (program === "gzip") return gzipHelp;
        if (program === "tar" && args[0] === "-cf") {
          const { parent, stem } = releaseTarInputs(args);
          staged = await listTree(join(parent, stem));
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
      for (const rel of PRE_SPEECH_WORKER_UPDATER_LINUX) {
        assert.ok(staged.includes(rel), `a host from before the speech worker refuses this update: it lacks ${rel}`);
      }
      assert.deepEqual(staged.filter((e) => e.endsWith("@")), [], "the server archive holds no symlinks");

      // The host's updater checks SHA256SUMS.sig with the release key, so a server archive is never built without it.
      const { publicKeyFile: _key, ...withoutKey } = options;
      await assert.rejects(() => packagePlatformRelease(withoutKey, runner), /needs the release public key/u);

      await rm(join(repoRoot, "build", "speech-engine-deploy", "libtranscribe.so"));
      await assert.rejects(() => packagePlatformRelease(options, runner), /Missing required file for speech-engine\/libtranscribe\.so/u);
      await writeFile(join(repoRoot, "build", "speech-engine-deploy", "libtranscribe.so"), "lib\n");

      await rm(join(serverRuntimeDir, "hc"));
      await assert.rejects(() => packagePlatformRelease(options, runner), /herdr-core hc/u);
      await writeFile(join(serverRuntimeDir, "hc"), buildMinimalElfBuffer("x64"), { mode: 0o755 });

      // The Pen 2 node ships beside goat2-host: no goat2-pen-rust in --bin-dir builds no archive, and neither does one built
      // for the wrong architecture. A goat2-pen there is never packaged: that name is a copy of goat2-pen-rust.
      await writeFile(join(binDir, GOAT2_PEN_BINARY), "another program", { mode: 0o755 });
      await packagePlatformRelease(options, runner);
      await rm(join(binDir, GOAT2_PEN_RUST_BINARY));
      await assert.rejects(() => packagePlatformRelease(options, runner), /Pen 2 node goat2-pen-rust/u);
      await writeFile(join(binDir, GOAT2_PEN_RUST_BINARY), buildMinimalElfBuffer("arm64"), { mode: 0o755 });
      await assert.rejects(() => packagePlatformRelease(options, runner), /ELF architecture mismatch for Pen 2 node goat2-pen-rust/u);
      await writeFile(join(binDir, GOAT2_PEN_RUST_BINARY), buildMinimalElfBuffer("x64"), { mode: 0o755 });

      // An isolated pnpm layout (package symlinks) cannot be installed by install-goat2-server.sh, which refuses links.
      const nm = join(serverRuntimeDir, "herdr-core", "node_modules");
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
      // Exercise cross-build verification. A native host would be executed, and this fixture is only an ELF header.
      const arch = process.platform === "linux" && process.arch === "x64" ? "arm64" : "x64";
      const { repoRoot, binDir, electronDist, pubKeyFile, serverRuntimeDir } = await seedCrossPlatformRepo(work, "linux", arch);
      const outputDir = join(work, "out");
      let sawDesktopEntry = false;
      let sawWrapper = false;
      let sawRenamedExe = false;
      let sawPubKey = false;
      let removedDefaultAsar = false;
      let buildInfo: Record<string, unknown> | null = null;
      let appPackage: Record<string, unknown> | null = null;

      const runner: CommandRunner = async (program, args) => {
        if (program === process.execPath && args[0]?.endsWith("pack-app-asar.ts")) {
          buildInfo = JSON.parse(await readFile(join(args[1] ?? "", "build-info.json"), "utf8")) as Record<string, unknown>;
          appPackage = JSON.parse(await readFile(join(args[1] ?? "", "package.json"), "utf8")) as Record<string, unknown>;
          packDirectoryToAsar(args[1] ?? "", args[2] ?? "");
          return { exitCode: 0, stdout: "packed", stderr: "" };
        }
        if (program === "gzip") return gzipHelp;
        if (program === "tar") {
          const { archive: outTar, parent, stem } = releaseTarInputs(args);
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
            // No CUA driver on Linux until a glibc 2.28 build exists (CUA_DRIVER_BUNDLE_PLATFORMS, server-archive-layout.ts).
            for (const rel of ["cua-driver", "cua-cursor-theme", "wayland-helper"]) {
              await assert.rejects(() => lstat(join(root, "resources", "bin", rel)), { code: "ENOENT" }, `Linux resources/bin holds ${rel}`);
            }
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
          arch,
          channel: "nightly",
          version: NIGHTLY_VERSION,
          sha: TEST_SHA,
          binDir,
          outputDir,
          publicKeyFile: pubKeyFile,
          repoRoot,
          electronDist,
          buildVersion: TEST_BUILD_VERSION,
          serverRuntimeDir,
        },
        runner,
      );

      assert.equal(res.hostArchivePath, join(outputDir, `goat2-host-linux-${arch}.tar.gz`));
      assert.equal(res.desktopPackagePath, join(outputDir, `GOAT-2-nightly-${NIGHTLY_VERSION}-${TEST_SHORT_SHA}-linux-${arch}.tar.gz`));
      assert.equal(sawRenamedExe, true);
      assert.equal(sawWrapper, true);
      assert.equal(sawDesktopEntry, true);
      // Electron takes the app's Linux identity (notification desktop-entry, Wayland app_id, X11 WM_CLASS, launcher
      // badge) from desktopName; without it Electron falls back to a slug of the product name, which no shipped entry has.
      assert.equal((appPackage as Record<string, unknown> | null)?.desktopName, "goat2-desktop-nightly.desktop");
      assert.equal(sawPubKey, true);
      assert.equal(removedDefaultAsar, true);
      assert.deepEqual(buildInfo, {
        commit: TEST_SHORT_SHA, sha: TEST_SHA, branch: "goat2", dirty: false, builtAt: (buildInfo as { builtAt?: unknown } | null)?.builtAt,
        inspect: false, channel: "nightly", hostVersion: TEST_BUILD_VERSION,
        desktopHostCompatibility: "goat2-wire1-store1-helpers1",
      });

      // No build version, or one the bundled goat2-host was not built with: no desktop package.
      const base = {
        platform: "linux", arch, channel: "nightly", version: NIGHTLY_VERSION, sha: TEST_SHA, binDir, outputDir,
        publicKeyFile: pubKeyFile, repoRoot, electronDist, serverRuntimeDir,
      } as const;
      await assert.rejects(() => packagePlatformRelease(base, runner), /needs --build-version/u);
      await assert.rejects(
        () => packagePlatformRelease({ ...base, buildVersion: "goat2-v9.9.9" }, runner),
        /does not contain the build stamp goat2-v9\.9\.9/u,
      );
    } finally {
      await rm(work, { recursive: true, force: true });
    }
  });

  it("packages Windows host zip and safe NSIS setup exe and rejects wrong binary architectures", async () => {
    const work = await mkdtemp(join(tmpdir(), "goat2-pkg-win-"));
    try {
      const { repoRoot, binDir, electronDist, pubKeyFile, serverRuntimeDir } = await seedCrossPlatformRepo(work, "windows", "arm64");
      // R5-P1-1: Seed a hoisted link-free tree with transitive deps + .bin shim in herdr-core (no Node helper ships after
      // forge Step 6B and EH-2, and the desktop app ships no Node runtime; herdr-core goes through the same link-free copy
      // into both the server zip and the desktop app).
      const helperNm = join(serverRuntimeDir, "herdr-core", "node_modules");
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
          await assert.rejects(() => lstat(join(src, "speech-engine")), { code: "ENOENT" });
          assert.deepEqual((await listTree(src)).filter((rel) => rel.includes("sandbox-exec")), [], "Windows ships no sandbox launcher");
          for (const entry of [...LEGACY_BROWSER_HELPER_ENTRIES, ...LEGACY_ENGINE_HELPER_ENTRIES, ...LEGACY_FORGE_HELPER_ENTRIES]) {
            assert.ok(await lstat(join(src, entry)), `Windows ARM64 archive lacks ${entry}`);
          }
          await writeFile(dst, "PK-zip");
          return { exitCode: 0, stdout: "", stderr: "" };
        }
        if (program === "makensis") {
          nsiScript = await readFile(args[0] ?? "", "utf8");
          const stageDir = /File \/r "([^"]+)\\\*\.\*"/u.exec(nsiScript)?.[1] ?? "";
          stagedFuseIssues = (await verifyDesktopFuses("windows", stageDir, join(stageDir, "GOAT 2.exe"))).issues;
          await assert.rejects(() => lstat(join(stageDir, "resources", "bin", "speech-engine")), { code: "ENOENT" });
          assert.deepEqual((await listTree(stageDir)).filter((rel) => rel.includes("sandbox-exec")), [], "Windows ships no sandbox launcher");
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
          buildVersion: TEST_BUILD_VERSION,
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
      // R5-P1-1: Hoisted helper packages appear as exact Delete/RMDir targets.
      assert.match(nsiScript, /Delete "\$INSTDIR\\resources\\herdr-core\\node_modules\\@bufbuild\\protobuf\\index\.js"/u);
      assert.match(nsiScript, /Delete "\$INSTDIR\\resources\\herdr-core\\node_modules\\@cursor\\sdk\\index\.js"/u);
      // The desktop app ships no Node runtime (nor does the server zip).
      assert.doesNotMatch(nsiScript, /resources\\node\\/u);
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
              buildVersion: TEST_BUILD_VERSION,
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
              buildVersion: TEST_BUILD_VERSION,
              serverRuntimeDir,
            },
            runner,
          ),
        /symlink escape outside helper root/u,
      );
      await rm(escapeLink, { force: true });

      // Wrong arch (requesting x64 with arm64 PE binaries) must be rejected before packing.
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
              buildVersion: TEST_BUILD_VERSION,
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
              buildVersion: TEST_BUILD_VERSION,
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
      assert.equal(parsed.buildVersion, undefined);
      assert.equal(
        parsePackagePlatformArgs([
          "--platform", "linux", "--arch", "arm64", "--channel", "stable", "--version", "1.0.0", "--sha", TEST_SHA,
          "--bin-dir", binDir, "--output-dir", outputDir, "--server-runtime-dir", serverRuntimeDir,
          "--build-version", "goat2-v1.0.0",
        ]).buildVersion,
        "goat2-v1.0.0",
      );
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

  it("refuses a Linux or Windows desktop bundle without goat2-pen-rust beside goat2-host, or with one for another arch", async () => {
    for (const platform of ["linux", "windows"] as const) {
      const work = await mkdtemp(join(tmpdir(), `goat2-pkg-pen-${platform}-`));
      try {
        const arch = process.arch === "x64" ? "arm64" : "x64";
        const otherArch = arch === "arm64" ? "x64" : "arm64";
        const { repoRoot, binDir, electronDist, pubKeyFile, serverRuntimeDir } = await seedCrossPlatformRepo(work, platform, arch);
        const penName = platform === "windows" ? `${GOAT2_PEN_RUST_BINARY}.exe` : GOAT2_PEN_RUST_BINARY;
        const ok: CommandResult = { exitCode: 0, stdout: "", stderr: "" };
        const runner: CommandRunner = async (program, args, options) => {
          if (program === process.execPath && args[0]?.endsWith("pack-app-asar.ts")) packDirectoryToAsar(args[1] ?? "", args[2] ?? "");
          else if (program === "gzip") return gzipHelp;
          else if (program === "tar") await writeFile(releaseTarInputs(args).archive, "fake-tar");
          else if (program === "pwsh") await writeFile(options?.env?.["GOAT2_ZIP_DST"] ?? "", "PK-zip");
          else if (program === "makensis") {
            const outMatch = /OutFile "([^"]+)"/u.exec(await readFile(args[0] ?? "", "utf8"));
            if (outMatch?.[1]) await writeFile(outMatch[1], buildMinimalNsisPeBuffer("x86"));
          }
          return ok;
        };
        const options = {
          platform, arch, channel: "nightly", version: NIGHTLY_VERSION, sha: TEST_SHA, binDir,
          outputDir: join(work, "out"), publicKeyFile: pubKeyFile, repoRoot, electronDist, serverRuntimeDir, buildVersion: TEST_BUILD_VERSION,
        } as const;
        assert.ok((await packagePlatformRelease(options, runner)).desktopPackagePath !== null);

        await rm(join(binDir, penName));
        await assert.rejects(() => packagePlatformRelease(options, runner), /goat2-pen-rust/u, `${platform}: missing goat2-pen-rust is refused`);

        const wrongArch = platform === "windows" ? buildMinimalPeBuffer(otherArch) : buildMinimalElfBuffer(otherArch);
        await writeFile(join(binDir, penName), wrongArch, { mode: 0o755 });
        await assert.rejects(() => packagePlatformRelease(options, runner), /architecture mismatch for [^\n]*goat2-pen-rust/u, `${platform}: a ${otherArch} goat2-pen in a ${arch} bundle is refused`);
      } finally { await rm(work, { recursive: true, force: true }); }
    }
  });
});
