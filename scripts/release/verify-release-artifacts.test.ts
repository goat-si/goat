import assert from "node:assert/strict";
import { generateKeyPairSync, verify } from "node:crypto";
import { mkdtempSync, rmSync } from "node:fs";
import { mkdir, mkdtemp, readFile, rm, symlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, it } from "node:test";
import {
  DEFAULT_ED25519_SIGNING_KEY_ENV, GOAT2_APPLE_TEAM_ID, GOAT2_CLI_BINARIES, GOAT2_PEN_BINARIES, GOAT2_RELEASES_REPO, GOAT2_SANDBOX_BINARY,
  cliArchiveFileName, cliArchiveStem, desktopPackageFileName, expectedCuHelperBundleId, expectedDesktopBundleId,
  macDmgFileName, macZipFileName, parseSha256Sums, releaseManifestFileName,
  verifyEd25519Base64, verifyReportFileName,
  type CommandResult, type CommandRunner, type CrossArch, type CrossPlatform, type MacVerifyReport, type PlatformVerifyReport,
} from "./release-types.ts";
import {
  assembleReleaseArtifacts, checkEntitlementsProblems, checkInfoPlistProblems, checkNestedEntitlementsProblems, parseVerifyArgs, parseXmlPlist,
  verifyMacArtifacts, verifyPlatformArtifacts,
} from "./verify-release-artifacts.ts";
import {
  buildMinimalElfBuffer, buildMinimalMachOBuffer, buildMinimalNsisPeBuffer, buildMinimalPeBuffer,
  inspectElfArch, inspectMachOArch, inspectNsisInstaller, inspectPeMachine, publicKeyPemSha256, readBundledPublicKeySha256,
} from "./verify-binary-format.ts";
import { DEFAULT_MLDSA65_SIGNING_KEY_ENV, SHA256SUMS_MLDSA65_SIG_FILE, verifyMlDsa65Base64 } from "./mldsa65.ts";
import { seedServerPieces } from "./release-test-fixtures.ts";
import { STOCK_ELECTRON_FUSE_WIRE, macAsarIntegrityPlistEntry, stageMacAppFuseFixture } from "./desktop-fuses.ts";
import { SERVER_ONLY_KEY_PEM, createMockPlatformRunner, seedWindowsStagedApp } from "./verify-platform-test-fixtures.ts";

const TEST_SHA = "0123456789abcdef0123456789abcdef01234567";
const TEST_SHORT_SHA = "0123456789ab";
const NIGHTLY_VERSION = "0.2.0-nightly.20261203.1";
const STABLE_VERSION = "0.2.0";
// The mock .app's app.asar header hash (stageMacAppFuseFixture packs the same archive every time).
const MAC_ASAR_HASH = ((): string => {
  const dir = mkdtempSync(join(tmpdir(), "goat2-mac-asar-hash-"));
  try {
    return stageMacAppFuseFixture(join(dir, "probe.app"), buildMinimalMachOBuffer("arm64"));
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
})();

function makeValidInfoPlistXml(
  version: string,
  sha: string,
  bundleId: string,
  extra = "",
  asarHash = MAC_ASAR_HASH,
): string {
  return `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key>
  <string>${bundleId}</string>
  <key>LSMinimumSystemVersion</key>
  <string>13.5</string>
  <key>CFBundleShortVersionString</key>
  <string>${version}</string>
  <key>GOAT2Commit</key>
  <string>${sha}</string>
  <key>GOAT2Dirty</key>
  <false/>
  <key>NSMicrophoneUsageDescription</key>
  <string>GOAT 2 uses this Mac&apos;s microphone for voice input.</string>
  <key>NSCameraUsageDescription</key>
  <string>Shows the screen of an iPhone or iPad connected by USB.</string>
  <key>NSAppleEventsUsageDescription</key><string>Commands may need to control other apps.</string>
  ${macAsarIntegrityPlistEntry(asarHash)}
  ${extra}
</dict>
</plist>`;
}

function makeHelperInfoPlistXml(bundleId: string, extraKeys = ""): string {
  return `<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict><key>CFBundleIdentifier</key><string>${bundleId}</string>${extraKeys}</dict></plist>`;
}

const VALID_ENTITLEMENTS_XML = `<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0">
<dict>
  <key>com.apple.security.cs.allow-jit</key><true/>
  <key>com.apple.security.device.audio-input</key><true/>
  <key>com.apple.security.device.camera</key><true/>
  <key>com.apple.security.automation.apple-events</key><true/>
</dict>
</plist>`;

interface MockVerifyConfig {
  readonly version: string;
  readonly channel: "nightly" | "stable";
  readonly sha: string;
  readonly shortSha: string;
  readonly infoPlistXml?: string;
  readonly helperBundleId?: string;
  readonly entitlementsXml?: string;
  readonly addDsymInApp?: boolean;
  readonly zipEntries?: readonly string[];
  readonly zipSymlinkEscape?: boolean;
  readonly tarVerboseLines?: readonly string[];
  readonly tarNameLines?: readonly string[];
  readonly spctlExecStdout?: string;
  readonly helperTeam?: string;
  readonly cliBadAuthority?: boolean;
  readonly cliFailVerify?: boolean;
  readonly manifestCommit?: string;
  readonly machOArch?: "arm64" | "x64" | "universal";
  readonly dmgPubKeyPem?: string;
  readonly zipPubKeyPem?: string;
  readonly omitAppPen?: boolean;
  readonly macFuseWire?: string;
}

async function seedMockAppTree(
  rootDir: string,
  addDsym: boolean,
  machOArch: "arm64" | "x64" | "universal",
  pubKeyPem?: string,
  omitPen = false,
  fuseWire?: string,
): Promise<void> {
  const appDir = join(rootDir, "GOAT 2 (Nightly).app");
  await mkdir(join(appDir, "Contents", "Resources", "bin"), { recursive: true });
  await mkdir(join(appDir, "Contents", "Helpers", "GOAT 2 Computer Use (Nightly).app", "Contents"), {
    recursive: true,
  });
  await writeFile(join(appDir, "Contents", "Info.plist"), "plist");
  await mkdir(join(appDir, "Contents", "Frameworks", "GOAT 2 (Nightly) Host.app", "Contents"), { recursive: true });
  await writeFile(
    join(appDir, "Contents", "Helpers", "GOAT 2 Computer Use (Nightly).app", "Contents", "Info.plist"),
    "helper-plist",
  );
  const machBuf = buildMinimalMachOBuffer(machOArch);
  stageMacAppFuseFixture(appDir, machBuf, fuseWire);
  for (const bin of [...GOAT2_CLI_BINARIES, "hc", ...(omitPen ? [] : [...GOAT2_PEN_BINARIES, GOAT2_SANDBOX_BINARY])]) {
    await writeFile(join(appDir, "Contents", "Resources", "bin", bin), machBuf);
  }
  if (pubKeyPem !== undefined) {
    await writeFile(join(appDir, "Contents", "Resources", "release-public-key.pem"), pubKeyPem, "utf8");
  }
  if (addDsym) {
    await mkdir(join(appDir, "Contents", "Resources", "bin", "goat2-host.dSYM"), { recursive: true });
  }
}

function createMockVerifyRunner(
  cfg: MockVerifyConfig,
  state: { detached: boolean; attached: boolean; executedCliSmoke: boolean },
): CommandRunner {
  const cliStem = cliArchiveStem("darwin", "arm64");
  const expectedAppId = expectedDesktopBundleId(cfg.channel);
  const expectedHelperId = cfg.helperBundleId ?? expectedCuHelperBundleId(cfg.channel);
  const machArch = cfg.machOArch ?? "arm64";

  return async (program, args): Promise<CommandResult> => {
    if (program === "hdiutil" && args[0] === "attach") {
      const mp = args[args.indexOf("-mountpoint") + 1] ?? "";
      await seedMockAppTree(mp, Boolean(cfg.addDsymInApp), machArch, cfg.dmgPubKeyPem, Boolean(cfg.omitAppPen), cfg.macFuseWire);
      state.attached = true;
      return { exitCode: 0, stdout: "", stderr: "" };
    }
    if (program === "hdiutil" && args[0] === "detach") {
      state.detached = true;
      return { exitCode: 0, stdout: "", stderr: "" };
    }
    if (program === "ditto" && args[0] === "-x") {
      const dest = args[3] ?? "";
      await seedMockAppTree(dest, false, machArch, cfg.zipPubKeyPem ?? cfg.dmgPubKeyPem, Boolean(cfg.omitAppPen), cfg.macFuseWire);
      if (cfg.zipSymlinkEscape) {
        await symlink("/etc/passwd", join(dest, "GOAT 2 (Nightly).app", "escape-link"));
      }
      return { exitCode: 0, stdout: "", stderr: "" };
    }
    if (program === "codesign" && args[0] === "--verify") {
      const target = args[args.length - 1] ?? "";
      if (cfg.cliFailVerify && target.includes(cliStem)) {
        return { exitCode: 1, stdout: "", stderr: "code object is not signed at all" };
      }
      return { exitCode: 0, stdout: "", stderr: "" };
    }
    if (program === "codesign" && args[0] === "-dvvv") {
      const target = args[1] ?? "";
      const team = target.includes("Helpers") && cfg.helperTeam !== undefined ? cfg.helperTeam : GOAT2_APPLE_TEAM_ID;
      const authority =
        cfg.cliBadAuthority && target.includes(cliStem)
          ? "Authority=Apple Development: Dev Cert"
          : `Authority=Developer ID Application: GOAT Inc. (${team})`;
      return {
        exitCode: 0,
        stdout: "",
        stderr: `CodeDirectory v=20500 flags=0x10000(runtime)\n${authority}\nTeamIdentifier=${team}\n`,
      };
    }
    if (program === "codesign" && args[0] === "-d" && args[1] === "--entitlements") {
      if (!(args.at(-1) ?? "").endsWith(".app")) return { exitCode: 0, stdout: "", stderr: "" };
      return { exitCode: 0, stdout: cfg.entitlementsXml ?? VALID_ENTITLEMENTS_XML, stderr: "" };
    }
    if (program === "plutil") {
      const plistPath = args[args.length - 1] ?? "";
      if (plistPath.includes("Host.app")) return { exitCode: 0, stdout: makeHelperInfoPlistXml(`${expectedAppId}.host`, "<key>LSBackgroundOnly</key><true/>"), stderr: "" };
      if (plistPath.includes("Helpers")) {
        return { exitCode: 0, stdout: makeHelperInfoPlistXml(expectedHelperId), stderr: "" };
      }
      return {
        exitCode: 0,
        stdout: cfg.infoPlistXml ?? makeValidInfoPlistXml(cfg.version, cfg.sha, expectedAppId),
        stderr: "",
      };
    }
    if (program === "spctl" && args.includes("exec")) {
      return {
        exitCode: 0,
        stdout: "",
        stderr:
          cfg.spctlExecStdout ??
          "GOAT 2 (Nightly).app: accepted\nsource=Notarized Developer ID\norigin=Developer ID Application: GOAT Inc. (U9ATA49N28)\n",
      };
    }
    if (program === "unzip" && args[0] === "-Z1") {
      const entries = cfg.zipEntries ?? [
        "GOAT 2 (Nightly).app/",
        "GOAT 2 (Nightly).app/Contents/Info.plist",
        "GOAT 2 (Nightly).app/Contents/Resources/bin/goat2-host",
      ];
      return { exitCode: 0, stdout: `${entries.join("\n")}\n`, stderr: "" };
    }
    if (program === "tar" && args[0] === "-tvzf") {
      const lines = cfg.tarVerboseLines ?? [
        `drwxr-xr-x 0/0 0 Dec 3 00:00 ${cliStem}/`,
        ...GOAT2_CLI_BINARIES.map((b) => `-rwxr-xr-x 0/0 100 Dec 3 00:00 ${cliStem}/${b}`),
        `-rw-r--r-- 0/0 20 Dec 3 00:00 ${cliStem}/LICENSE`,
        `-rw-r--r-- 0/0 20 Dec 3 00:00 ${cliStem}/NOTICE`,
        `-rw-r--r-- 0/0 200 Dec 3 00:00 ${cliStem}/runtime-manifest.json`,
      ];
      return { exitCode: 0, stdout: `${lines.join("\n")}\n`, stderr: "" };
    }
    if (program === "tar" && args[0] === "-tzf") {
      const lines = cfg.tarNameLines ?? [
        `${cliStem}/`,
        ...GOAT2_CLI_BINARIES.map((b) => `${cliStem}/${b}`),
        `${cliStem}/LICENSE`,
        `${cliStem}/NOTICE`,
        `${cliStem}/runtime-manifest.json`,
      ];
      return { exitCode: 0, stdout: `${lines.join("\n")}\n`, stderr: "" };
    }
    if (program.endsWith("/node/bin/node") && args[0] === "--version") {
      return { exitCode: 0, stdout: "v26.12.1\n", stderr: "" };
    }
    if (program.endsWith("/hc") && args[0] === "--version") {
      return { exitCode: 0, stdout: "herdr-core 0.1.23\n", stderr: "" };
    }
    if ((program.endsWith("/goat2-pen") || program.endsWith("/goat2-pen-rust")) && args[0] === "version") return { exitCode: 0, stdout: `pen ${cfg.version}\n`, stderr: "" };
    if (program === "tar" && args[0] === "-xzf") {
      const dest = args[args.indexOf("-C") + 1] ?? "";
      const rootDir = join(dest, cliStem);
      await mkdir(rootDir, { recursive: true });
      const machBuf = buildMinimalMachOBuffer(machArch);
      for (const bin of GOAT2_CLI_BINARIES) await writeFile(join(rootDir, bin), machBuf, { mode: 0o755 });
      await writeFile(join(rootDir, "LICENSE"), "MIT\n");
      await writeFile(join(rootDir, "NOTICE"), "Notice\n");
      await writeFile(
        join(rootDir, "runtime-manifest.json"),
        JSON.stringify({
          schemaVersion: 1,
          version: cfg.version,
          channel: cfg.channel,
          commit: cfg.manifestCommit ?? cfg.sha,
          platform: "darwin",
          arch: "arm64",
          binaries: [...GOAT2_CLI_BINARIES, "goat2-pen", "goat2-pen-rust", GOAT2_SANDBOX_BINARY],
        }),
      );
      await seedServerPieces(rootDir, "darwin", "arm64", machBuf, cfg.dmgPubKeyPem ?? SERVER_ONLY_KEY_PEM);
      return { exitCode: 0, stdout: "", stderr: "" };
    }
    if (program.endsWith("/goat2") || program.endsWith("/goat2-host")) {
      state.executedCliSmoke = true;
      if (program.endsWith("/goat2-host") && args[0] === "version") {
        return { exitCode: 0, stdout: `${JSON.stringify({ version: `0.0.0+${cfg.shortSha}` })}\n`, stderr: "" };
      }
      return { exitCode: 0, stdout: "ok", stderr: "" };
    }
    return { exitCode: 0, stdout: "ok", stderr: "" };
  };
}

// The server archive's release key when a test gives the desktop bundle none.
async function seedMacArtifactsDir(dir: string, channel: "nightly" | "stable", version: string, shortSha: string): Promise<void> {
  await mkdir(dir, { recursive: true });
  await writeFile(join(dir, macDmgFileName(channel, version, shortSha)), Buffer.from("dmg-payload-bytes"));
  await writeFile(join(dir, macZipFileName(channel, version, shortSha)), Buffer.from("zip-payload-bytes"));
  await writeFile(join(dir, cliArchiveFileName("darwin", "arm64")), Buffer.from("cli-darwin-arm64-bytes"));
}

async function seedAllFiveTargets(
  workDir: string,
  dir: string,
  reportsDir: string,
  channel: "nightly" | "stable",
  version: string,
  sha: string,
  shortSha: string,
  pubKeyPem?: string,
): Promise<void> {
  await seedMacArtifactsDir(dir, channel, version, shortSha);
  const state = { attached: false, detached: false, executedCliSmoke: false };
  await verifyMacArtifacts(
    { dir, version, channel, sha, team: GOAT2_APPLE_TEAM_ID, requireSigning: true, reportPath: join(reportsDir, verifyReportFileName("mac-arm64")) },
    createMockVerifyRunner({ version, channel, sha, shortSha, ...(pubKeyPem !== undefined ? { dmgPubKeyPem: pubKeyPem } : {}) }, state),
  );
  const targets: ReadonlyArray<{ readonly platform: CrossPlatform; readonly arch: CrossArch; readonly key: "linux-x64" | "linux-arm64" | "win-x64" | "win-arm64" }> = [
    { platform: "linux", arch: "x64", key: "linux-x64" },
    { platform: "linux", arch: "arm64", key: "linux-arm64" },
    { platform: "windows", arch: "x64", key: "win-x64" },
    { platform: "windows", arch: "arm64", key: "win-arm64" },
  ];
  for (const t of targets) {
    const desktopName = desktopPackageFileName(channel, version, shortSha, t.platform, t.arch);
    const cliName = cliArchiveFileName(t.platform, t.arch);
    await writeFile(
      join(dir, desktopName),
      t.platform === "windows" ? buildMinimalNsisPeBuffer("x86") : Buffer.from(`linux-desktop-${t.arch}`),
    );
    await writeFile(join(dir, cliName), Buffer.from(`host-${t.platform}-${t.arch}`));
    let stagedAppDir: string | undefined;
    if (t.platform === "windows") {
      stagedAppDir = join(workDir, `staged-${t.key}`);
      await seedWindowsStagedApp(stagedAppDir, channel, t.arch, pubKeyPem);
    }
    await verifyPlatformArtifacts(
      {
        platform: t.platform, arch: t.arch, dir, version, channel, sha,
        reportPath: join(reportsDir, verifyReportFileName(t.key)),
        ...(stagedAppDir !== undefined ? { stagedAppDir } : {}),
      },
      createMockPlatformRunner({
        platform: t.platform, arch: t.arch, version, channel, sha, shortSha,
        ...(pubKeyPem !== undefined ? { pubKeyPem } : {}),
      }),
    );
  }
}

describe("XML plist, binary format, and bundled public key validators", () => {
  it("validates CFBundleIdentifier, metadata, entitlements, ELF, PE, NSIS, Mach-O, and bundled public key", async () => {
    const parsed = parseXmlPlist(makeValidInfoPlistXml(NIGHTLY_VERSION, TEST_SHA, "si.goat.goat2.nightly")) as Record<string, unknown>;
    assert.deepEqual(checkInfoPlistProblems(parsed, { version: NIGHTLY_VERSION, sha: TEST_SHA, bundleId: "si.goat.goat2.nightly" }), []);
    assert.ok(checkInfoPlistProblems({ ...parsed, LSMinimumSystemVersion: "13.0" }, { version: NIGHTLY_VERSION, sha: TEST_SHA }).some((issue) => issue.includes("LSMinimumSystemVersion")));
    const badInfo = checkInfoPlistProblems(
      { CFBundleIdentifier: "si.goat.goat2.nightly", CFBundleShortVersionString: "0.0.1", GOAT2Commit: "deadbeef", GOAT2Dirty: true, NSCameraUsageDescription: "camera" },
      { version: STABLE_VERSION, sha: TEST_SHA, bundleId: "si.goat.goat2" },
    );
    assert.equal(badInfo.length, 8);
    assert.deepEqual(checkEntitlementsProblems(parseXmlPlist(VALID_ENTITLEMENTS_XML) as Record<string, unknown>), []);
    assert.equal(
      checkEntitlementsProblems({
        "com.apple.security.device.audio-input": false,
        "com.apple.security.device.camera": false,
        "com.apple.security.cs.disable-library-validation": true,
      }).length,
      4,
    );
    // The camera is the main executable's alone, and its usage text must name what it is for.
    assert.deepEqual(checkEntitlementsProblems({ "com.apple.security.device.audio-input": true, "com.apple.security.automation.apple-events": true }), ["missing or false com.apple.security.device.camera"]);
    assert.deepEqual(checkNestedEntitlementsProblems({ "com.apple.security.cs.allow-jit": true }), []);
    assert.deepEqual(checkNestedEntitlementsProblems({ "com.apple.security.device.camera": false }), ["claims forbidden com.apple.security.device.camera"]);
    const { NSCameraUsageDescription: _camera, ...withoutCamera } = parsed;
    assert.equal(checkInfoPlistProblems(withoutCamera, { version: NIGHTLY_VERSION, sha: TEST_SHA }).length, 1);

    assert.throws(() => parseXmlPlist("<not-plist/>"));

    const work = await mkdtemp(join(tmpdir(), "goat2-binfmt-"));
    try {
      await writeFile(join(work, "elf-x64"), buildMinimalElfBuffer("x64"));
      await writeFile(join(work, "elf-arm64"), buildMinimalElfBuffer("arm64"));
      assert.deepEqual(await inspectElfArch(join(work, "elf-x64")), { ok: true, arch: "x64" });
      assert.deepEqual(await inspectElfArch(join(work, "elf-arm64")), { ok: true, arch: "arm64" });

      await writeFile(join(work, "pe-x86"), buildMinimalPeBuffer("x86"));
      await writeFile(join(work, "pe-x64"), buildMinimalPeBuffer("x64"));
      await writeFile(join(work, "pe-arm64"), buildMinimalPeBuffer("arm64"));
      await writeFile(join(work, "mz-4bytes"), Buffer.from([0x4d, 0x5a, 0x90, 0x00]));
      assert.deepEqual(await inspectPeMachine(join(work, "pe-x86")), { ok: true, machine: "x86" });
      assert.deepEqual(await inspectPeMachine(join(work, "pe-x64")), { ok: true, machine: "x64" });
      assert.deepEqual(await inspectPeMachine(join(work, "pe-arm64")), { ok: true, machine: "arm64" });
      assert.equal((await inspectPeMachine(join(work, "mz-4bytes"))).ok, false);

      await writeFile(join(work, "nsis.exe"), buildMinimalNsisPeBuffer("x86"));
      assert.equal((await inspectNsisInstaller(join(work, "nsis.exe"))).ok, true);
      assert.equal((await inspectNsisInstaller(join(work, "pe-x64"))).ok, false);
      assert.equal((await inspectNsisInstaller(join(work, "mz-4bytes"))).ok, false);

      await writeFile(join(work, "macho-arm64"), buildMinimalMachOBuffer("arm64"));
      await writeFile(join(work, "macho-univ"), buildMinimalMachOBuffer("universal"));
      await writeFile(join(work, "macho-x64"), buildMinimalMachOBuffer("x64"));
      assert.deepEqual(await inspectMachOArch(join(work, "macho-arm64")), { ok: true, format: "macho64" });
      assert.deepEqual(await inspectMachOArch(join(work, "macho-univ")), { ok: true, format: "fat" });
      assert.equal((await inspectMachOArch(join(work, "macho-x64"))).ok, false);

      const { publicKey } = generateKeyPairSync("ed25519");
      const pubPem = publicKey.export({ type: "spki", format: "pem" }).toString();
      const pubPath = join(work, "release-public-key.pem");
      await writeFile(pubPath, pubPem, "utf8");
      const readKey = await readBundledPublicKeySha256(pubPath);
      assert.equal(readKey.present, true);
      if (readKey.present) assert.equal(readKey.sha256, publicKeyPemSha256(pubPem));
      assert.deepEqual(await readBundledPublicKeySha256(join(work, "missing.pem")), { present: false });
      await symlink(pubPath, join(work, "key-link.pem"));
      await assert.rejects(() => readBundledPublicKeySha256(join(work, "key-link.pem")), /regular non-symlink/u);
      await writeFile(join(work, "bad.pem"), "not a pem", "utf8");
      await assert.rejects(() => readBundledPublicKeySha256(join(work, "bad.pem")));
    } finally {
      await rm(work, { recursive: true, force: true });
    }
  });
});

describe("verifyMacArtifacts (P1-1, P1-7, R2-P1-2)", () => {
  it("passes full mac verification across DMG, extracted ZIP .app, bundled key, and CLI archive", async () => {
    const work = await mkdtemp(join(tmpdir(), "goat2-verify-ok-"));
    try {
      const dir = join(work, "artifacts");
      const reportPath = join(work, "reports", "verify-mac-arm64.json");
      const { publicKey } = generateKeyPairSync("ed25519");
      const pubPem = publicKey.export({ type: "spki", format: "pem" }).toString();
      const pubPath = join(work, "expected-pub.pem");
      await writeFile(pubPath, pubPem, "utf8");
      await seedMacArtifactsDir(dir, "nightly", NIGHTLY_VERSION, TEST_SHORT_SHA);
      const state = { attached: false, detached: false, executedCliSmoke: false };
      const report = await verifyMacArtifacts(
        { dir, version: NIGHTLY_VERSION, channel: "nightly", sha: TEST_SHA, team: GOAT2_APPLE_TEAM_ID, requireSigning: true, reportPath, expectPublicKeyFile: pubPath },
        createMockVerifyRunner({ version: NIGHTLY_VERSION, channel: "nightly", sha: TEST_SHA, shortSha: TEST_SHORT_SHA, dmgPubKeyPem: pubPem }, state),
      );
      assert.equal(report.ok, true);
      assert.equal(report.notarized, true);
      assert.equal(report.stapled, true);
      assert.equal(report.bundledPublicKeySha256, publicKeyPemSha256(pubPem));
      assert.equal(report.inputs.length, 3);
      assert.ok(report.checks.some((c) => c.includes("Contents/Resources/bin/goat2-pen Mach-O arm64")), "goat2-pen is a Mach-O arm64 binary");
      assert.ok(report.checks.some((c) => c.endsWith("Contents/Resources/bin/goat2-pen codesign")), "goat2-pen's own signature is verified");
      for (const archive of [".dmg", ".zip"]) {
        assert.ok(report.checks.some((c) => c.includes(archive) && c.includes("Electron fuses 7/7 (1 wire): RunAsNode=DISABLE")), `${archive} app fuses checked`);
        assert.ok(report.checks.some((c) => c.includes(archive) && c.endsWith("Electron fuses read from validly signed bytes (mach-o)")), `${archive} app fuses read post-sign`);
        assert.ok(report.checks.some((c) => c.includes(archive) && c.endsWith(`ASAR integrity: Resources/app.asar SHA256=${MAC_ASAR_HASH}`)), `${archive} app.asar checked`);
        assert.ok(report.checks.some((c) => c.includes(archive) && c.includes("no camera or Apple Events entitlement where it does not belong")), `${archive} nested entitlements checked`);
      }
      assert.equal(state.attached, true);
      assert.equal(state.detached, true);
      assert.equal(state.executedCliSmoke, true);
    } finally {
      await rm(work, { recursive: true, force: true });
    }
  });

  it("rejects a shipped .app with unfused Electron or an app.asar Info.plist does not name", async () => {
    const work = await mkdtemp(join(tmpdir(), "goat2-verify-fuses-"));
    try {
      const dir = join(work, "artifacts");
      const reportPath = join(work, "reports", "verify-mac-arm64.json");
      await seedMacArtifactsDir(dir, "nightly", NIGHTLY_VERSION, TEST_SHORT_SHA);
      const state = { attached: false, detached: false, executedCliSmoke: false };
      const infoPlistXml = makeValidInfoPlistXml(NIGHTLY_VERSION, TEST_SHA, expectedDesktopBundleId("nightly"), "", "0".repeat(64));
      await assert.rejects(() =>
        verifyMacArtifacts(
          { dir, version: NIGHTLY_VERSION, channel: "nightly", sha: TEST_SHA, team: GOAT2_APPLE_TEAM_ID, requireSigning: true, reportPath },
          createMockVerifyRunner({ version: NIGHTLY_VERSION, channel: "nightly", sha: TEST_SHA, shortSha: TEST_SHORT_SHA, macFuseWire: STOCK_ELECTRON_FUSE_WIRE, infoPlistXml }, state),
        ),
      );
      const problems = (JSON.parse(await readFile(reportPath, "utf8")) as MacVerifyReport).problems.join("\n");
      for (const archive of [".dmg", ".zip"]) {
        assert.match(problems, new RegExp(`\\${archive}: GOAT 2 \\(Nightly\\)\\.app: Electron fuse EnableNodeOptionsEnvironmentVariable: actual ENABLE, expected DISABLE`, "u"));
        assert.match(problems, new RegExp(`\\${archive}: GOAT 2 \\(Nightly\\)\\.app: ASAR integrity: ElectronAsarIntegrity hash mismatch: Info\\.plist has 0{64}`, "u"));
      }
    } finally {
      await rm(work, { recursive: true, force: true });
    }
  });

  it("rejects wrong bundle IDs, ZIP symlink escape, DMG/ZIP key mismatch, x64 Mach-O, and skips CLI exec on failed signature", async () => {
    const work = await mkdtemp(join(tmpdir(), "goat2-verify-sec-"));
    try {
      const dir = join(work, "artifacts");
      const reportPath = join(work, "reports", "verify-mac-arm64.json");
      const k1 = generateKeyPairSync("ed25519").publicKey.export({ type: "spki", format: "pem" }).toString();
      const k2 = generateKeyPairSync("ed25519").publicKey.export({ type: "spki", format: "pem" }).toString();
      const expectedKeyFile = join(work, "expect.pem");
      await writeFile(expectedKeyFile, k1, "utf8");
      await seedMacArtifactsDir(dir, "stable", STABLE_VERSION, TEST_SHORT_SHA);
      const state = { attached: false, detached: false, executedCliSmoke: false };
      await assert.rejects(() =>
        verifyMacArtifacts(
          { dir, version: STABLE_VERSION, channel: "stable", sha: TEST_SHA, team: GOAT2_APPLE_TEAM_ID, requireSigning: true, reportPath, expectPublicKeyFile: expectedKeyFile },
          createMockVerifyRunner(
            {
              version: STABLE_VERSION, channel: "stable", sha: TEST_SHA, shortSha: TEST_SHORT_SHA,
              infoPlistXml: makeValidInfoPlistXml(STABLE_VERSION, TEST_SHA, "si.goat.goat2.nightly"),
              helperBundleId: "si.goat.goat2.nightly.computer-use",
              zipSymlinkEscape: true, cliBadAuthority: true, machOArch: "x64", omitAppPen: true,
              dmgPubKeyPem: k2,
            },
            state,
          ),
        ),
      );
      assert.equal(state.detached, true);
      assert.equal(state.executedCliSmoke, false, "MUST NOT execute CLI binaries when signature/arch check fails");
      const saved = JSON.parse(await readFile(reportPath, "utf8")) as MacVerifyReport;
      const joined = saved.problems.join("\n");
      assert.match(joined, /CFBundleIdentifier mismatch \(expected si\.goat\.goat2,/u);
      assert.match(joined, /CFBundleIdentifier mismatch \(expected si\.goat\.goat2\.computer-use,/u);
      assert.match(joined, /symlink escape detected/u);
      assert.match(joined, /missing Authority=Developer ID Application:/u);
      assert.match(joined, /is not arm64/u);
      assert.match(joined, /bundled release-public-key\.pem mismatch/u);
      assert.match(joined, /skipped CLI smoke execution/u);
      assert.match(joined, /missing required binary Contents\/Resources\/bin\/goat2-pen/u);
    } finally {
      await rm(work, { recursive: true, force: true });
    }
  });
});

describe("verifyPlatformArtifacts (Linux & Windows, R2 binary/NSIS/desktop/key checks)", () => {
  it("verifies Windows NSIS + staged app dir + key and rejects 4-byte MZ stub, PE arch mismatch, and zip symlink", async () => {
    const work = await mkdtemp(join(tmpdir(), "goat2-verify-win-"));
    try {
      const dir = join(work, "artifacts");
      const stagedAppDir = join(work, "staged-win-x64");
      await mkdir(dir, { recursive: true });
      const pubPem = generateKeyPairSync("ed25519").publicKey.export({ type: "spki", format: "pem" }).toString();
      const pubPath = join(work, "pub.pem");
      await writeFile(pubPath, pubPem, "utf8");
      await seedWindowsStagedApp(stagedAppDir, "stable", "x64", pubPem);

      const winDesktop = desktopPackageFileName("stable", STABLE_VERSION, TEST_SHORT_SHA, "windows", "x64");
      const winCli = cliArchiveFileName("windows", "x64");
      await writeFile(join(dir, winDesktop), buildMinimalNsisPeBuffer("x86"));
      await writeFile(join(dir, winCli), Buffer.from("zip-bytes"));

      const report = await verifyPlatformArtifacts(
        { platform: "windows", arch: "x64", dir, version: STABLE_VERSION, channel: "stable", sha: TEST_SHA, reportPath: join(work, "verify-win-x64.json"), stagedAppDir, expectPublicKeyFile: pubPath },
        createMockPlatformRunner({ platform: "windows", arch: "x64", version: STABLE_VERSION, channel: "stable", sha: TEST_SHA, shortSha: TEST_SHORT_SHA, pubKeyPem: pubPem }),
      );
      assert.equal(report.ok, true);
      assert.equal(report.key, "win-x64");
      assert.equal(report.bundledPublicKeySha256, publicKeyPemSha256(pubPem));

      // 4-byte MZ stub, wrong PE arch in host zip, and symlink in zip must all fail closed.
      await writeFile(join(dir, winDesktop), Buffer.from([0x4d, 0x5a, 0x90, 0x00]));
      await assert.rejects(() =>
        verifyPlatformArtifacts(
          { platform: "windows", arch: "x64", dir, version: STABLE_VERSION, channel: "stable", sha: TEST_SHA, reportPath: join(work, "verify-win-x64-bad.json") },
          createMockPlatformRunner({
            platform: "windows", arch: "x64", version: STABLE_VERSION, channel: "stable", sha: TEST_SHA, shortSha: TEST_SHORT_SHA,
            winZipLines: ["L\tgoat2-host-windows-x64/evil.exe"],
          }),
        ),
      );
      const badReport = JSON.parse(await readFile(join(work, "verify-win-x64-bad.json"), "utf8")) as PlatformVerifyReport;
      assert.match(badReport.problems.join("\n"), /too small/u);
      assert.match(badReport.problems.join("\n"), /symlink or special entry/u);

      // PE arch mismatch in extracted host zip fails closed.
      await writeFile(join(dir, winDesktop), buildMinimalNsisPeBuffer("x86"));
      await assert.rejects(() =>
        verifyPlatformArtifacts(
          { platform: "windows", arch: "x64", dir, version: STABLE_VERSION, channel: "stable", sha: TEST_SHA, reportPath: join(work, "verify-win-arch-bad.json") },
          createMockPlatformRunner({
            platform: "windows", arch: "x64", version: STABLE_VERSION, channel: "stable", sha: TEST_SHA, shortSha: TEST_SHORT_SHA,
            binaryArchOverride: "arm64",
          }),
        ),
      );
      const archBad = JSON.parse(await readFile(join(work, "verify-win-arch-bad.json"), "utf8")) as PlatformVerifyReport;
      assert.match(archBad.problems.join("\n"), /PE arch mismatch/u);
    } finally {
      await rm(work, { recursive: true, force: true });
    }
  });

  it("checks Authenticode only for the scopes a signing step reported signed (installer, installed exe, every first-party binary)", async () => {
    const work = await mkdtemp(join(tmpdir(), "goat2-verify-win-authenticode-"));
    try {
      const dir = join(work, "artifacts");
      const stagedAppDir = join(work, "staged-win-x64");
      await mkdir(dir, { recursive: true });
      const pubPem = generateKeyPairSync("ed25519").publicKey.export({ type: "spki", format: "pem" }).toString();
      await seedWindowsStagedApp(stagedAppDir, "stable", "x64", pubPem);
      const winDesktop = desktopPackageFileName("stable", STABLE_VERSION, TEST_SHORT_SHA, "windows", "x64");
      await writeFile(join(dir, winDesktop), buildMinimalNsisPeBuffer("x86"));
      await writeFile(join(dir, cliArchiveFileName("windows", "x64")), Buffer.from("zip-bytes"));
      const base = createMockPlatformRunner({ platform: "windows", arch: "x64", version: STABLE_VERSION, channel: "stable", sha: TEST_SHA, shortSha: TEST_SHORT_SHA, pubKeyPem: pubPem });
      const signed = { status: "Valid", statusMessage: "", signerSubject: "CN=SignPath Foundation, O=SignPath Foundation", thumbprint: "AA11", timestamped: true };
      const withAuthenticode = (seen: string[], unsignedName?: string): CommandRunner => async (program, args, options) => {
        const path = options?.env?.["GOAT2_AUTHENTICODE_PATH"];
        if (program !== "pwsh" || path === undefined) return base(program, args, options);
        seen.push(path);
        const sig = path.endsWith(unsignedName ?? "\0") ? { ...signed, status: "NotSigned", signerSubject: null, thumbprint: null, timestamped: false } : signed;
        return { exitCode: 0, stdout: JSON.stringify(sig), stderr: "" };
      };
      const options = { platform: "windows", arch: "x64", dir, version: STABLE_VERSION, channel: "stable", sha: TEST_SHA, stagedAppDir } as const;

      const unsignedSeen: string[] = [];
      const plain = await verifyPlatformArtifacts({ ...options, reportPath: join(work, "plain.json") }, withAuthenticode(unsignedSeen));
      assert.equal(plain.ok, true);
      assert.deepEqual(unsignedSeen, [], "an unsigned build never asks for a signature");

      const seen: string[] = [];
      const all = await verifyPlatformArtifacts(
        { ...options, reportPath: join(work, "signed.json"), authenticode: { trust: "release", scopes: ["cli", "desktop-exe", "installer"] } },
        withAuthenticode(seen),
      );
      assert.equal(all.ok, true, all.problems.join("\n"));
      const names = seen.map((p) => p.split(/[\\/]/u).slice(-3).join("/"));
      assert.ok(names.some((n) => n.endsWith(winDesktop)), "the setup exe");
      assert.ok(names.some((n) => n.endsWith("staged-win-x64/GOAT 2.exe")), "the installed desktop exe");
      for (const bin of [...GOAT2_CLI_BINARIES.map((b) => `${b}.exe`), "goat2-pen.exe"]) {
        assert.ok(names.includes(`resources/bin/${bin}`), `installed ${bin}`);
        assert.ok(names.some((n) => n.endsWith(`goat2-host-windows-x64/${bin}`)), `zipped ${bin}`);
      }
      assert.ok(!names.some((n) => /hc\.exe|node\.exe|cua-driver/u.test(n)), "third-party files are never expected to carry our signature");

      await assert.rejects(() =>
        verifyPlatformArtifacts(
          { ...options, reportPath: join(work, "bad.json"), authenticode: { trust: "release", scopes: ["installer"] } },
          withAuthenticode([], "-setup.exe"),
        ),
      );
      const bad = JSON.parse(await readFile(join(work, "bad.json"), "utf8")) as PlatformVerifyReport;
      assert.match(bad.problems.join("\n"), /-setup\.exe: .*-setup\.exe: no Authenticode signature/u);

      const { stagedAppDir: _omit, ...withoutStage } = options;
      await assert.rejects(() =>
        verifyPlatformArtifacts(
          { ...withoutStage, reportPath: join(work, "nostage.json"), authenticode: { trust: "release", scopes: ["desktop-exe"] } },
          withAuthenticode([]),
        ),
      );
      assert.match((JSON.parse(await readFile(join(work, "nostage.json"), "utf8")) as PlatformVerifyReport).problems.join("\n"), /needs --staged-app-dir/u);

      const parsed = parseVerifyArgs([
        "platform", "--platform", "windows", "--arch", "x64", "--dir", dir, "--version", STABLE_VERSION, "--channel", "stable",
        "--sha", TEST_SHA, "--report", join(work, "r.json"), "--expect-authenticode", "test", "--authenticode-scopes", "installer,cli",
      ]);
      assert.equal(parsed.subcommand, "platform");
      assert.deepEqual(parsed.subcommand === "platform" ? parsed.options.authenticode : undefined, { trust: "test", scopes: ["installer", "cli"] });
      const none = parseVerifyArgs([
        "platform", "--platform", "windows", "--arch", "x64", "--dir", dir, "--version", STABLE_VERSION, "--channel", "stable",
        "--sha", TEST_SHA, "--report", join(work, "r.json"), "--expect-authenticode", "", "--authenticode-scopes", "",
      ]);
      assert.equal(none.subcommand === "platform" ? none.options.authenticode : "wrong", undefined, "nothing signed: nothing checked");
      assert.throws(() => parseVerifyArgs([
        "platform", "--platform", "windows", "--arch", "x64", "--dir", dir, "--version", STABLE_VERSION, "--channel", "stable",
        "--sha", TEST_SHA, "--report", join(work, "r.json"), "--expect-authenticode", "release",
      ]), /go together/u);

      // A desktop exe reported signed: the fuses are read from it with a valid signature (post-sign); a signature that
      // no longer verifies fails the fuse readout as well as the Authenticode scope check.
      assert.ok(all.checks.some((c) => c.endsWith("installed GOAT 2.exe: Electron fuses read from validly signed bytes (authenticode)")), all.checks.join("\n"));
      assert.ok(!plain.checks.some((c) => c.includes("validly signed bytes")), "nothing claimed signed: no post-sign claim");
      await assert.rejects(() =>
        verifyPlatformArtifacts(
          { ...options, reportPath: join(work, "stale.json"), authenticode: { trust: "release", scopes: ["desktop-exe"] } },
          withAuthenticode([], "GOAT 2.exe"),
        ),
      );
      const stale = (JSON.parse(await readFile(join(work, "stale.json"), "utf8")) as PlatformVerifyReport).problems;
      assert.ok(stale.some((p) => /installed GOAT 2\.exe: Electron fuse post-sign audit: GOAT 2\.exe: no Authenticode signature/u.test(p)), stale.join("\n"));
    } finally {
      await rm(work, { recursive: true, force: true });
    }
  });

  it("verifies Linux extracted desktop tree + ELF arch + .desktop Exec + key and rejects bare Exec=goat2 and wrong ELF arch", async () => {
    const work = await mkdtemp(join(tmpdir(), "goat2-verify-linux-"));
    try {
      const dir = join(work, "artifacts");
      await mkdir(dir, { recursive: true });
      const pubPem = generateKeyPairSync("ed25519").publicKey.export({ type: "spki", format: "pem" }).toString();
      const otherPem = generateKeyPairSync("ed25519").publicKey.export({ type: "spki", format: "pem" }).toString();
      const pubPath = join(work, "pub.pem");
      await writeFile(pubPath, pubPem, "utf8");

      const linuxDesktop = desktopPackageFileName("stable", STABLE_VERSION, TEST_SHORT_SHA, "linux", "x64");
      const linuxCli = cliArchiveFileName("linux", "x64");
      await writeFile(join(dir, linuxDesktop), Buffer.from("tar-desktop"));
      await writeFile(join(dir, linuxCli), Buffer.from("tar-cli"));

      const okReport = await verifyPlatformArtifacts(
        { platform: "linux", arch: "x64", dir, version: STABLE_VERSION, channel: "stable", sha: TEST_SHA, reportPath: join(work, "verify-linux-x64.json"), expectPublicKeyFile: pubPath },
        createMockPlatformRunner({ platform: "linux", arch: "x64", version: STABLE_VERSION, channel: "stable", sha: TEST_SHA, shortSha: TEST_SHORT_SHA, pubKeyPem: pubPem }),
      );
      assert.equal(okReport.ok, true);
      assert.equal(okReport.bundledPublicKeySha256, publicKeyPemSha256(pubPem));
      assert.ok(okReport.checks.some((c) => c.endsWith(`resources/bin/goat2-pen version (pen ${STABLE_VERSION})`)), okReport.checks.join("\n"));

      // Reject bare Exec=goat2 %U, wrong ELF arch (arm64 in x64 package), and mismatched bundled public key.
      await assert.rejects(() =>
        verifyPlatformArtifacts(
          { platform: "linux", arch: "x64", dir, version: STABLE_VERSION, channel: "stable", sha: TEST_SHA, reportPath: join(work, "verify-linux-bad.json"), expectPublicKeyFile: pubPath },
          createMockPlatformRunner({
            platform: "linux", arch: "x64", version: STABLE_VERSION, channel: "stable", sha: TEST_SHA, shortSha: TEST_SHORT_SHA,
            binaryArchOverride: "arm64", desktopExecLine: "Exec=goat2 %U", pubKeyPem: otherPem,
          }),
        ),
      );
      const bad = JSON.parse(await readFile(join(work, "verify-linux-bad.json"), "utf8")) as PlatformVerifyReport;
      const joined = bad.problems.join("\n");
      assert.match(joined, /ELF arch mismatch \(expected x64, got arm64\)/u);
      assert.match(joined, /invalid \.desktop Exec= command/u);
      assert.match(joined, /bundled release-public-key\.pem mismatch/u);
    } finally {
      await rm(work, { recursive: true, force: true });
    }
  });
});

describe("verifyPlatformArtifacts server archive pieces", () => {
  it("rejects a server archive without a helper, Node or hc, and a Node other than the pinned one", async () => {
    const work = await mkdtemp(join(tmpdir(), "goat2-verify-server-"));
    try {
      const dir = join(work, "artifacts");
      await mkdir(dir, { recursive: true });
      await writeFile(join(dir, desktopPackageFileName("stable", STABLE_VERSION, TEST_SHORT_SHA, "linux", "x64")), Buffer.from("tar-desktop"));
      await writeFile(join(dir, cliArchiveFileName("linux", "x64")), Buffer.from("tar-cli"));
      const base = { platform: "linux", arch: "x64", version: STABLE_VERSION, channel: "stable", sha: TEST_SHA, shortSha: TEST_SHORT_SHA } as const;

      const ok = await verifyPlatformArtifacts(
        { platform: "linux", arch: "x64", dir, version: STABLE_VERSION, channel: "stable", sha: TEST_SHA, reportPath: join(work, "ok.json") },
        createMockPlatformRunner(base),
      );
      assert.equal(ok.ok, true);
      // forge-helper/dist/main.js is a legacy stand-in (LEGACY_FORGE_HELPER_ENTRIES): the verifier keeps requiring it so
      // updaters from before Forge Step 6B accept the archive, while nothing ships a working forge helper.
      assert.ok(ok.checks.some((c) => c.includes("forge-helper/dist/main.js")), ok.checks.join("\n"));
      assert.ok(ok.checks.some((c) => c.includes("speech-engine/libtranscribe.so")), ok.checks.join("\n"));
      assert.ok(ok.checks.some((c) => c.includes("node/bin/node --version (v26.12.1)")), ok.checks.join("\n"));

      await assert.rejects(() =>
        verifyPlatformArtifacts(
          { platform: "linux", arch: "x64", dir, version: STABLE_VERSION, channel: "stable", sha: TEST_SHA, reportPath: join(work, "missing.json") },
          createMockPlatformRunner({ ...base, omitServerPieces: ["THIRD-PARTY-NOTICES.txt", "forge-helper/dist/main.js", "speech-engine/libtranscribe.so", "node/bin/node", "hc", "engine-helper/node_modules/"] }),
        ),
      );
      const missing = (JSON.parse(await readFile(join(work, "missing.json"), "utf8")) as PlatformVerifyReport).problems.join("\n");
      assert.match(missing, /missing server piece THIRD-PARTY-NOTICES\.txt/u);
      assert.match(missing, /missing server piece forge-helper\/dist\/main\.js/u);
      assert.match(missing, /missing server piece speech-engine\/libtranscribe\.so/u);
      assert.match(missing, /missing server piece node\/bin\/node/u);
      assert.match(missing, /missing server piece hc/u);
      assert.match(missing, /missing server piece engine-helper\/node_modules\//u);
      // The Pen 2 node ships beside goat2-host in every server archive; one without it, or not this release's build, is refused.
      assert.ok(ok.checks.some((c) => c.includes(`goat2-pen version (pen ${STABLE_VERSION})`)), ok.checks.join("\n"));
      const penCases = [["no-pen", { omitServerPieces: ["goat2-pen"] }, /missing server piece goat2-pen/u], ["no-sandbox", { omitServerPieces: ["goat2-sandbox-exec"] }, /missing server piece goat2-sandbox-exec/u], ["pen-version", { penVersionStdout: "pen dev\n" }, /goat2-pen version printed "pen dev", expected "pen /u]] as const;
      for (const [name, opts, problem] of penCases) {
        const reportPath = join(work, `${name}.json`);
        await assert.rejects(() => verifyPlatformArtifacts({ platform: "linux", arch: "x64", dir, version: STABLE_VERSION, channel: "stable", sha: TEST_SHA, reportPath }, createMockPlatformRunner({ ...base, ...opts })));
        assert.match((JSON.parse(await readFile(reportPath, "utf8")) as PlatformVerifyReport).problems.join("\n"), problem);
      }

      await assert.rejects(() =>
        verifyPlatformArtifacts(
          { platform: "linux", arch: "x64", dir, version: STABLE_VERSION, channel: "stable", sha: TEST_SHA, reportPath: join(work, "node.json") },
          createMockPlatformRunner({ ...base, nodeVersionStdout: "v22.1.0\n" }),
        ),
      );
      const node = (JSON.parse(await readFile(join(work, "node.json"), "utf8")) as PlatformVerifyReport).problems.join("\n");
      assert.match(node, /node\/bin\/node --version printed v22\.1\.0, expected v26\.12\.1/u);

      // The server archive's release key must be the desktop bundle's: the host updater checks SHA256SUMS.sig with it.
      const keyed = { ...base, pubKeyPem: generateKeyPairSync("ed25519").publicKey.export({ type: "spki", format: "pem" }).toString() };
      const sameKey = await verifyPlatformArtifacts(
        { platform: "linux", arch: "x64", dir, version: STABLE_VERSION, channel: "stable", sha: TEST_SHA, reportPath: join(work, "same-key.json") },
        createMockPlatformRunner(keyed),
      );
      assert.ok(sameKey.checks.some((c) => c.includes("release-public-key.pem (= the desktop bundle's key)")), sameKey.checks.join("\n"));
      await assert.rejects(() =>
        verifyPlatformArtifacts(
          { platform: "linux", arch: "x64", dir, version: STABLE_VERSION, channel: "stable", sha: TEST_SHA, reportPath: join(work, "other-key.json") },
          createMockPlatformRunner({ ...keyed, serverKeyPem: SERVER_ONLY_KEY_PEM }),
        ),
      );
      const otherKey = (JSON.parse(await readFile(join(work, "other-key.json"), "utf8")) as PlatformVerifyReport).problems.join("\n");
      assert.match(otherKey, /release-public-key\.pem differs from the desktop bundle's key/u);
      await assert.rejects(() =>
        verifyPlatformArtifacts(
          { platform: "linux", arch: "x64", dir, version: STABLE_VERSION, channel: "stable", sha: TEST_SHA, reportPath: join(work, "no-key.json") },
          createMockPlatformRunner({ ...base, omitServerPieces: ["release-public-key.pem"] }),
        ),
      );
      assert.match(
        (JSON.parse(await readFile(join(work, "no-key.json"), "utf8")) as PlatformVerifyReport).problems.join("\n"),
        /missing server piece release-public-key\.pem/u,
      );

      // A host-only build (scripts/build-goat2-server-archive.sh) has no desktop package to verify.
      await rm(join(dir, desktopPackageFileName("stable", STABLE_VERSION, TEST_SHORT_SHA, "linux", "x64")));
      const hostOnly = await verifyPlatformArtifacts(
        { platform: "linux", arch: "x64", dir, version: STABLE_VERSION, channel: "stable", sha: TEST_SHA, reportPath: join(work, "host-only.json"), hostOnly: true },
        createMockPlatformRunner(base),
      );
      assert.equal(hostOnly.ok, true);
      await assert.rejects(() =>
        verifyPlatformArtifacts(
          { platform: "linux", arch: "x64", dir, version: STABLE_VERSION, channel: "stable", sha: TEST_SHA, reportPath: join(work, "needs-desktop.json") },
          createMockPlatformRunner(base),
        ),
      );
    } finally {
      await rm(work, { recursive: true, force: true });
    }
  });
});

describe("assembleReleaseArtifacts (P1-2, R2-P1-2, R2-P1-4, P2-2, 5 targets)", () => {
  it("assembles all 5 targets with signed feeds, verified bundled keys, and Ed25519 SHA256SUMS.sig", async () => {
    const work = await mkdtemp(join(tmpdir(), "goat2-assemble-5-"));
    try {
      const dir = join(work, "artifacts");
      const reportsDir = join(work, "reports");
      const { privateKey, publicKey } = generateKeyPairSync("ed25519");
      const privatePem = privateKey.export({ type: "pkcs8", format: "pem" }).toString();
      const publicPem = publicKey.export({ type: "spki", format: "pem" }).toString();
      const pubKeyFile = join(work, "release-public-key.pem");
      await writeFile(pubKeyFile, publicPem, "utf8");
      const mldsa = generateKeyPairSync("ml-dsa-65");
      const mldsaPrivatePem = mldsa.privateKey.export({ type: "pkcs8", format: "pem" }).toString();
      const mldsaPublicPem = mldsa.publicKey.export({ type: "spki", format: "pem" }).toString();
      const mldsaPubFile = join(work, "release-mldsa65-public-key.pem");
      await writeFile(mldsaPubFile, mldsaPublicPem, "utf8");

      await seedAllFiveTargets(work, dir, reportsDir, "stable", STABLE_VERSION, TEST_SHA, TEST_SHORT_SHA, publicPem);
      await writeFile(join(dir, `goat2-web-dist-${TEST_SHORT_SHA}.tar.gz`), "signed web dist fixture\n", "utf8");

      const assembled = await assembleReleaseArtifacts({
        dir, reportsDir, version: STABLE_VERSION, channel: "stable", sha: TEST_SHA,
        tag: `goat2-v${STABLE_VERSION}`, repo: GOAT2_RELEASES_REPO, publicKeyFile: pubKeyFile,
        mldsa65PublicKeyFile: mldsaPubFile,
        requireFeedSignature: true, promotedFromTag: `goat2-v${NIGHTLY_VERSION}`,
        builtAt: "2026-12-03T08:00:00.000Z",
        env: { [DEFAULT_ED25519_SIGNING_KEY_ENV]: privatePem, [DEFAULT_MLDSA65_SIGNING_KEY_ENV]: mldsaPrivatePem },
      });

      assert.equal(assembled.signedFeed && assembled.feed.channel === "latest" && typeof assembled.feed.manifestSignature === "string", true);
      assert.equal(assembled.manifest.promotedFromTag, `goat2-v${NIGHTLY_VERSION}`);
      assert.equal(assembled.manifest.promotedFromVersion, NIGHTLY_VERSION);
      assert.equal(assembled.manifest.assets.length, 12);
      assert.ok(assembled.manifest.assets.some((asset) => asset.name === `goat2-web-dist-${TEST_SHORT_SHA}.tar.gz`));
      assert.equal(await readFile(assembled.latestPath, "utf8"), `goat2-v${STABLE_VERSION}\n`);

      const expectedDesktopKeys = ["darwin-arm64", "linux-x64", "linux-arm64", "win32-x64", "win32-arm64"];
      assert.deepEqual(Object.keys(assembled.feed.platforms).sort(), expectedDesktopKeys.sort());
      for (const k of expectedDesktopKeys) {
        const entry = assembled.feed.platforms[k];
        assert.ok(entry !== undefined && typeof entry.signature === "string");
        assert.equal(verifyEd25519Base64(await readFile(join(dir, entry.fileName)), entry.signature, publicPem), true);
      }

      assert.equal(assembled.hostFeedPath, join(dir, "host-latest.json"));
      const expectedHostKeys = ["darwin-arm64", "linux-x64", "linux-arm64", "windows-x64", "windows-arm64"];
      assert.deepEqual(Object.keys(assembled.hostFeed.archives).sort(), expectedHostKeys.sort());

      // SHA256SUMS includes the standalone public key and excludes the checksum file and signatures.
      const sumsBytes = await readFile(assembled.sha256SumsPath);
      const sums = parseSha256Sums(sumsBytes.toString("utf8"));
      assert.equal(sums.length, 17);
      const names = sums.map((s) => s.name);
      assert.ok(names.includes("latest") && names.includes("latest.json") && names.includes("host-latest.json"));
      assert.ok(names.includes(releaseManifestFileName("stable", STABLE_VERSION, TEST_SHORT_SHA)));
      assert.ok(names.includes("release-public-key.pem"));
      assert.ok(names.includes(`goat2-web-dist-${TEST_SHORT_SHA}.tar.gz`));
      assert.ok(!names.includes("SHA256SUMS") && !names.includes("SHA256SUMS.sig"));

      // R2-P1-4: SHA256SUMS.sig is written and verifies against the exact bytes of SHA256SUMS.
      assert.equal(assembled.sha256SumsSigPath, join(dir, "SHA256SUMS.sig"));
      const sumsSig = (await readFile(join(dir, "SHA256SUMS.sig"), "utf8")).trim();
      assert.equal(verifyEd25519Base64(sumsBytes, sumsSig, publicPem), true);
      const publishedKey = await readFile(join(dir, "release-public-key.pem"), "utf8");
      assert.equal(publishedKey, publicPem);
      assert.equal(verifyEd25519Base64(sumsBytes, sumsSig, publishedKey), true);

      // R4-PQ-1: SHA256SUMS.mldsa65.sig beside it, outside SHA256SUMS, over the same bytes, release context only.
      assert.equal(assembled.sha256SumsMldsa65SigPath, join(dir, SHA256SUMS_MLDSA65_SIG_FILE));
      assert.ok(!names.includes(SHA256SUMS_MLDSA65_SIG_FILE));
      const mldsaSig = await readFile(join(dir, SHA256SUMS_MLDSA65_SIG_FILE), "utf8");
      assert.match(mldsaSig, /^[A-Za-z0-9+/]{4412}\n$/u);
      assert.equal(verifyMlDsa65Base64(sumsBytes, mldsaSig, mldsaPublicPem), true);
      assert.equal(verify(null, sumsBytes, mldsa.publicKey, Buffer.from(mldsaSig.trim(), "base64")), false, "an empty context must not verify");
    } finally {
      await rm(work, { recursive: true, force: true });
    }
  });

  it("enforces R2-P1-2 bundled key policy across reports, required signature, P2-2 exact inputs, and CLI flags", async () => {
    const work = await mkdtemp(join(tmpdir(), "goat2-assemble-guards-"));
    try {
      const dir = join(work, "artifacts");
      const reportsDir = join(work, "reports");
      const pairA = generateKeyPairSync("ed25519");
      const pairB = generateKeyPairSync("ed25519");
      const privA = pairA.privateKey.export({ type: "pkcs8", format: "pem" }).toString();
      const pubA = pairA.publicKey.export({ type: "spki", format: "pem" }).toString();
      const pubB = pairB.publicKey.export({ type: "spki", format: "pem" }).toString();
      const wrongPubFile = join(work, "wrong-pub.pem");
      await writeFile(wrongPubFile, pubB, "utf8");

      await seedMacArtifactsDir(dir, "stable", STABLE_VERSION, TEST_SHORT_SHA);
      const state = { attached: false, detached: false, executedCliSmoke: false };
      const macReportPath = join(reportsDir, verifyReportFileName("mac-arm64"));
      await verifyMacArtifacts(
        { dir, version: STABLE_VERSION, channel: "stable", sha: TEST_SHA, team: GOAT2_APPLE_TEAM_ID, requireSigning: true, reportPath: macReportPath },
        createMockVerifyRunner({ version: STABLE_VERSION, channel: "stable", sha: TEST_SHA, shortSha: TEST_SHORT_SHA }, state),
      );

      // Missing Linux/Windows reports fails closed by default.
      await assert.rejects(
        () => assembleReleaseArtifacts({ dir, reportsDir, version: STABLE_VERSION, channel: "stable", sha: TEST_SHA, tag: `goat2-v${STABLE_VERSION}`, repo: GOAT2_RELEASES_REPO, env: {} }),
        /Missing required verification report:.*verify-linux-x64\.json/u,
      );

      // Missing private key when --require-feed-signature is set fails closed.
      await assert.rejects(
        () => assembleReleaseArtifacts({ dir, reportsDir, version: STABLE_VERSION, channel: "stable", sha: TEST_SHA, tag: `goat2-v${STABLE_VERSION}`, repo: GOAT2_RELEASES_REPO, allowPartialPlatforms: true, requireFeedSignature: true, env: {} }),
        /Missing Ed25519 signing private key/u,
      );

      // R2-P1-2: requireFeedSignature fails closed if report has bundledPublicKeySha256 === null.
      await assert.rejects(
        () => assembleReleaseArtifacts({ dir, reportsDir, version: STABLE_VERSION, channel: "stable", sha: TEST_SHA, tag: `goat2-v${STABLE_VERSION}`, repo: GOAT2_RELEASES_REPO, allowPartialPlatforms: true, requireFeedSignature: true, env: { [DEFAULT_ED25519_SIGNING_KEY_ENV]: privA } }),
        /bundledPublicKeySha256 \(absent\) does not match Ed25519 signing key/u,
      );

      // Mismatched --public-key-file fails closed.
      await assert.rejects(
        () => assembleReleaseArtifacts({ dir, reportsDir, version: STABLE_VERSION, channel: "stable", sha: TEST_SHA, tag: `goat2-v${STABLE_VERSION}`, repo: GOAT2_RELEASES_REPO, allowPartialPlatforms: true, publicKeyFile: wrongPubFile, env: { [DEFAULT_ED25519_SIGNING_KEY_ENV]: privA } }),
        /does not match bundled --public-key-file/u,
      );

      // R2-P1-2 dry-run guard: if report bundles a public key while signing private key is absent (or mismatched), fail closed.
      await verifyMacArtifacts(
        { dir, version: STABLE_VERSION, channel: "stable", sha: TEST_SHA, team: GOAT2_APPLE_TEAM_ID, requireSigning: true, reportPath: macReportPath },
        createMockVerifyRunner({ version: STABLE_VERSION, channel: "stable", sha: TEST_SHA, shortSha: TEST_SHORT_SHA, dmgPubKeyPem: pubB }, state),
      );
      await assert.rejects(
        () => assembleReleaseArtifacts({ dir, reportsDir, version: STABLE_VERSION, channel: "stable", sha: TEST_SHA, tag: `goat2-v${STABLE_VERSION}`, repo: GOAT2_RELEASES_REPO, allowPartialPlatforms: true, env: {} }),
        /bundles release public key.*signing private key is missing/u,
      );
      await assert.rejects(
        () => assembleReleaseArtifacts({ dir, reportsDir, version: STABLE_VERSION, channel: "stable", sha: TEST_SHA, tag: `goat2-v${STABLE_VERSION}`, repo: GOAT2_RELEASES_REPO, allowPartialPlatforms: true, env: { [DEFAULT_ED25519_SIGNING_KEY_ENV]: privA } }),
        /bundledPublicKeySha256.*does not match Ed25519 signing key/u,
      );

      // P2-2: extra injected input in verify-mac-arm64.json fails closed.
      const rawReport = JSON.parse(await readFile(macReportPath, "utf8")) as Record<string, unknown>;
      const inputs = rawReport["inputs"] as Array<Record<string, unknown>>;
      inputs.push({ name: "extra-injected.bin", size: 10, sha256: "a".repeat(64) });
      await writeFile(macReportPath, JSON.stringify(rawReport));
      await assert.rejects(
        () => assembleReleaseArtifacts({ dir, reportsDir, version: STABLE_VERSION, channel: "stable", sha: TEST_SHA, tag: `goat2-v${STABLE_VERSION}`, repo: GOAT2_RELEASES_REPO, allowPartialPlatforms: true, env: { [DEFAULT_ED25519_SIGNING_KEY_ENV]: privA } }),
        /unexpected extra input/u,
      );

      // CLI arg parser covers --expect-public-key-file, --expect-host-version, and --staged-app-dir flags.
      const parsedPlat = parseVerifyArgs([
        "platform", "--platform", "windows", "--arch", "x64", "--dir", dir, "--version", STABLE_VERSION,
        "--channel", "stable", "--sha", TEST_SHA, "--report", macReportPath,
        "--expect-public-key-file", wrongPubFile, "--expect-host-version", `goat2-v${STABLE_VERSION}`, "--staged-app-dir", work,
      ]);
      assert.equal(parsedPlat.subcommand, "platform");
      assert.equal(parsedPlat.options.expectPublicKeyFile, wrongPubFile);
      assert.equal(parsedPlat.options.expectHostVersion, `goat2-v${STABLE_VERSION}`);
      assert.equal(parsedPlat.options.stagedAppDir, work);

      const parsedMac = parseVerifyArgs([
        "mac", "--dir", dir, "--version", STABLE_VERSION, "--channel", "stable", "--sha", TEST_SHA,
        "--report", macReportPath, "--expect-public-key-file", wrongPubFile, "--expect-host-version", `goat2-v${STABLE_VERSION}`,
      ]);
      assert.equal(parsedMac.subcommand, "mac");
      assert.equal(parsedMac.options.expectPublicKeyFile, wrongPubFile);
      assert.equal(parsedMac.options.expectHostVersion, `goat2-v${STABLE_VERSION}`);

      // R3-P1-1: --expect-host-version rejects a host binary whose `version` JSON does not match the release tag.
      await assert.rejects(
        () =>
          verifyMacArtifacts(
            {
              dir, version: STABLE_VERSION, channel: "stable", sha: TEST_SHA, team: GOAT2_APPLE_TEAM_ID,
              requireSigning: true, reportPath: macReportPath, expectHostVersion: `goat2-v${STABLE_VERSION}`,
            },
            createMockVerifyRunner({ version: STABLE_VERSION, channel: "stable", sha: TEST_SHA, shortSha: TEST_SHORT_SHA }, state),
          ),
        /goat2-host version mismatch/u,
      );
      void pubA;
    } finally {
      await rm(work, { recursive: true, force: true });
    }
  });
});
