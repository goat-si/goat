import assert from "node:assert/strict";
import { generateKeyPairSync } from "node:crypto";
import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, it } from "node:test";
import { COMPILE_CACHE_DIR_NAME, PREPARED_MANIFEST_FILE, compileCacheVersionKey } from "../../apps/desktop/src/runtime/compileCache.ts";
import { packDirectoryToAsar } from "../../apps/desktop/scripts/pack-app-asar.ts";
import {
  GOAT2_APPLE_TEAM_ID,
  GOAT2_ASIDE_ACP_BINARY,
  GOAT2_CLI_BINARIES,
  GOAT2_PEN_BINARIES,
  GOAT2_SANDBOX_BINARY,
  GOAT2_SERVER_HELPERS,
  cliArchiveFileName,
  cliArchiveStem,
  expectedCuHelperBundleId,
  expectedDesktopBundleId,
  macDmgFileName,
  macZipFileName,
  type CommandResult,
  type CommandRunner,
  type MacVerifyReport,
} from "./release-types.ts";
import { packageMacRelease, parsePackageArgs } from "./package-mac-release.ts";
import { verifyMacArtifacts } from "./verify-release-artifacts.ts";
import { buildMinimalMachOBuffer } from "./verify-binary-format.ts";
import { macAsarIntegrityPlistEntry, releaseElectronFuseWire, withElectronFuseWire } from "./desktop-fuses.ts";
import { seedServerPieces } from "./release-test-fixtures.ts";

const TEST_SHA = "0123456789abcdef0123456789abcdef01234567";
const TEST_SHORT_SHA = "0123456789ab";
const NIGHTLY_VERSION = "0.2.0-nightly.20261213.1";
const TEST_IDENTITY = `Developer ID Application: GOAT Inc. (${GOAT2_APPLE_TEAM_ID})`;
const DARWIN_RUNTIME = { electron: "45.5.0", node: "v24.22.3", platform: "darwin", arch: "arm64", v8Tag: 3825254655 };
const TEST_PUB_PEM = generateKeyPairSync("ed25519").publicKey.export({ type: "spki", format: "pem" }).toString();

async function stageAppAsarWithChunks(appDir: string, chunks: readonly string[]): Promise<string> {
  const framework = join(appDir, "Contents", "Frameworks", "Electron Framework.framework");
  await mkdir(framework, { recursive: true });
  await writeFile(join(framework, "Electron Framework"), withElectronFuseWire(buildMinimalMachOBuffer("arm64"), "linux", releaseElectronFuseWire()));
  const resources = join(appDir, "Contents", "Resources");
  await mkdir(resources, { recursive: true });
  const src = await mkdtemp(join(tmpdir(), "goat2-mac-cc-asar-"));
  try {
    await mkdir(join(src, "dist"), { recursive: true });
    await writeFile(join(src, "package.json"), JSON.stringify({ name: "goat2-nightly", type: "module", main: "dist/main.js" }));
    await writeFile(join(src, "dist", "main.js"), "export {};\n");
    for (const chunk of chunks) {
      await writeFile(join(src, "dist", chunk), `export const c = ${JSON.stringify(chunk)};\n`);
    }
    return packDirectoryToAsar(src, join(resources, "app.asar")).headerHash;
  } finally {
    await rm(src, { recursive: true, force: true });
  }
}

async function writeMacPreparedCache(
  appDir: string,
  versionKey: string,
  entries: ReadonlyArray<readonly [string, string]>,
  opts: { readonly arch?: string; readonly strayFile?: string; readonly omitFile?: string } = {},
): Promise<void> {
  const preparedDir = join(appDir, "Contents", "Resources", COMPILE_CACHE_DIR_NAME);
  await mkdir(preparedDir, { recursive: true });
  for (const [, file] of entries) {
    if (file !== opts.omitFile) await writeFile(join(preparedDir, file), "v8-bytecode");
  }
  if (opts.strayFile !== undefined) {
    await writeFile(join(preparedDir, opts.strayFile), "stray");
  }
  const manifest = {
    format: 1,
    versionKey,
    runtime: { ...DARWIN_RUNTIME, ...(opts.arch !== undefined ? { arch: opts.arch } : {}) },
    entries: entries.map(([chunk, file]) => ({ module: "app.asar/dist/" + chunk, file })),
  };
  await writeFile(join(preparedDir, PREPARED_MANIFEST_FILE), JSON.stringify(manifest, null, 2) + "\n");
}

function makeInfoPlistXml(version: string, sha: string, bundleId: string, asarHash: string): string {
  return `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleIdentifier</key><string>${bundleId}</string>
  <key>LSMinimumSystemVersion</key><string>13.5</string>
  <key>CFBundleShortVersionString</key><string>${version}</string>
  <key>GOAT2Commit</key><string>${sha}</string>
  <key>GOAT2Dirty</key><false/>
  <key>NSMicrophoneUsageDescription</key><string>Mic</string>
  <key>NSCameraUsageDescription</key><string>Shows the screen of an iPhone or iPad connected by USB.</string>
  <key>NSAppleEventsUsageDescription</key><string>Commands may need to control other apps.</string>
  ${macAsarIntegrityPlistEntry(asarHash)}
</dict></plist>`;
}

const VALID_ENTITLEMENTS_XML = `<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>com.apple.security.cs.allow-jit</key><true/>
  <key>com.apple.security.device.audio-input</key><true/>
  <key>com.apple.security.device.camera</key><true/>
  <key>com.apple.security.automation.apple-events</key><true/>
</dict></plist>`;

async function seedMacDir(dir: string): Promise<void> {
  await mkdir(dir, { recursive: true });
  await writeFile(join(dir, macDmgFileName("nightly", NIGHTLY_VERSION, TEST_SHORT_SHA)), "dmg");
  await writeFile(join(dir, macZipFileName("nightly", NIGHTLY_VERSION, TEST_SHORT_SHA)), "zip");
  await writeFile(join(dir, cliArchiveFileName("darwin", "arm64")), "tar");
}

async function seedFullMockMacApp(
  rootDir: string,
  chunks: readonly string[],
  cacheMode: "valid" | "missing-chunk" | "stray" | "wrong-arch" | "appledouble",
): Promise<string> {
  const appDir = join(rootDir, "GOAT 2 (Nightly).app");
  await mkdir(join(appDir, "Contents", "Resources", "bin"), { recursive: true });
  await mkdir(join(appDir, "Contents", "Helpers", "GOAT 2 Computer Use (Nightly).app", "Contents"), { recursive: true });
  await mkdir(join(appDir, "Contents", "Frameworks", "GOAT 2 (Nightly) Host.app", "Contents"), { recursive: true });
  await writeFile(join(appDir, "Contents", "Info.plist"), "plist");
  await writeFile(join(appDir, "Contents", "Helpers", "GOAT 2 Computer Use (Nightly).app", "Contents", "Info.plist"), "helper");
  const asarHash = await stageAppAsarWithChunks(appDir, chunks);
  const machBuf = buildMinimalMachOBuffer("arm64");
  for (const bin of [...GOAT2_CLI_BINARIES, "hc", ...GOAT2_PEN_BINARIES, GOAT2_SANDBOX_BINARY, GOAT2_ASIDE_ACP_BINARY]) {
    await writeFile(join(appDir, "Contents", "Resources", "bin", bin), machBuf);
  }
  await writeFile(join(appDir, "Contents", "Resources", "release-public-key.pem"), TEST_PUB_PEM, "utf8");
  const versionKey = compileCacheVersionKey(NIGHTLY_VERSION, TEST_SHORT_SHA);
  if (cacheMode === "valid") {
    await writeMacPreparedCache(appDir, versionKey, [["a.js", "0000000a"], ["b.js", "0000000b"]]);
  } else if (cacheMode === "missing-chunk") {
    await writeMacPreparedCache(appDir, versionKey, [["a.js", "0000000a"]]);
  } else if (cacheMode === "stray") {
    await writeMacPreparedCache(appDir, versionKey, [["a.js", "0000000a"], ["b.js", "0000000b"]], { strayFile: "._manifest.json" });
  } else if (cacheMode === "wrong-arch") {
    await writeMacPreparedCache(appDir, versionKey, [["a.js", "0000000a"], ["b.js", "0000000b"]], { arch: "x64" });
  } else if (cacheMode === "appledouble") {
    await writeMacPreparedCache(appDir, versionKey, [["a.js", "0000000a"], ["b.js", "0000000b"]]);
    await writeFile(join(appDir, "Contents", "Resources", "._app.asar"), "appledouble");
  }
  return asarHash;
}

function mockMacVerifyRunner(cacheMode: "valid" | "missing-chunk" | "stray" | "wrong-arch" | "appledouble"): CommandRunner {
  const cliStem = cliArchiveStem("darwin", "arm64");
  const expectedAppId = expectedDesktopBundleId("nightly");
  const expectedHelperId = expectedCuHelperBundleId("nightly");
  const chunks = ["a.js", "b.js"];
  let asarHash = "";
  return async (program, args): Promise<CommandResult> => {
    if (program === "hdiutil" && args[0] === "attach") {
      asarHash = await seedFullMockMacApp(args[args.indexOf("-mountpoint") + 1] ?? "", chunks, cacheMode);
      return { exitCode: 0, stdout: "", stderr: "" };
    }
    if (program === "hdiutil" && args[0] === "detach") return { exitCode: 0, stdout: "", stderr: "" };
    if (program === "ditto" && args[0] === "-x") {
      asarHash = await seedFullMockMacApp(args[3] ?? "", chunks, cacheMode);
      return { exitCode: 0, stdout: "", stderr: "" };
    }
    if (program === "unzip" && args[0] === "-Z1") {
      return { exitCode: 0, stdout: "GOAT 2 (Nightly).app/\nGOAT 2 (Nightly).app/Contents/Info.plist\n", stderr: "" };
    }
    if (program === "codesign" && args[0] === "--verify") return { exitCode: 0, stdout: "", stderr: "" };
    if (program === "codesign" && args[0] === "-dvvv") {
      return { exitCode: 0, stdout: "", stderr: `CodeDirectory v=20500 flags=0x10000(runtime)\nAuthority=Developer ID Application: GOAT Inc. (${GOAT2_APPLE_TEAM_ID})\nTeamIdentifier=${GOAT2_APPLE_TEAM_ID}\n` };
    }
    if (program === "codesign" && args[0] === "-d" && args[1] === "--entitlements") {
      return { exitCode: 0, stdout: (args.at(-1) ?? "").endsWith(".app") ? VALID_ENTITLEMENTS_XML : "", stderr: "" };
    }
    if (program === "plutil") {
      const plistPath = args[args.length - 1] ?? "";
      if (plistPath.includes("Host.app")) {
        return { exitCode: 0, stdout: `<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict><key>CFBundleIdentifier</key><string>${expectedAppId}.host</string><key>LSBackgroundOnly</key><true/></dict></plist>`, stderr: "" };
      }
      if (plistPath.includes("Helpers")) {
        return { exitCode: 0, stdout: `<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict><key>CFBundleIdentifier</key><string>${expectedHelperId}</string></dict></plist>`, stderr: "" };
      }
      return { exitCode: 0, stdout: makeInfoPlistXml(NIGHTLY_VERSION, TEST_SHA, expectedAppId, asarHash), stderr: "" };
    }
    if (program === "xcrun" && args[0] === "stapler") return { exitCode: 0, stdout: "The validate action worked!", stderr: "" };
    if (program === "spctl") return { exitCode: 0, stdout: "accepted\nsource=Notarized Developer ID", stderr: "" };
    if (program === "tar" && args[0] === "-tvzf") {
      return { exitCode: 0, stdout: `-rwxr-xr-x 0/0 100 ${cliStem}/goat2-host\n`, stderr: "" };
    }
    if (program === "tar" && args[0] === "-tzf") {
      return { exitCode: 0, stdout: `${cliStem}/goat2-host\n`, stderr: "" };
    }
    if (program === "tar" && args[0] === "-xzf") {
      const dest = args[args.indexOf("-C") + 1] ?? "";
      const rootDir = join(dest, cliStem);
      await mkdir(rootDir, { recursive: true });
      const machBuf = buildMinimalMachOBuffer("arm64");
      for (const bin of [...GOAT2_CLI_BINARIES, ...GOAT2_PEN_BINARIES, GOAT2_SANDBOX_BINARY, GOAT2_ASIDE_ACP_BINARY, "hc"]) await writeFile(join(rootDir, bin), machBuf, { mode: 0o755 });
      await writeFile(join(rootDir, "LICENSE"), "MIT\n");
      await writeFile(join(rootDir, "NOTICE"), "Notice\n");
      await writeFile(join(rootDir, "runtime-manifest.json"), JSON.stringify({
        schemaVersion: 1, version: NIGHTLY_VERSION, channel: "nightly", commit: TEST_SHA,
        platform: "darwin", arch: "arm64", binaries: [...GOAT2_CLI_BINARIES, ...GOAT2_PEN_BINARIES, GOAT2_SANDBOX_BINARY, GOAT2_ASIDE_ACP_BINARY],
      }));
      await seedServerPieces(rootDir, "darwin", "arm64", machBuf, TEST_PUB_PEM);
      return { exitCode: 0, stdout: "", stderr: "" };
    }
    if (program.endsWith("/node")) return { exitCode: 0, stdout: "v26.12.1\n", stderr: "" };
    if (program.endsWith("/hc")) return { exitCode: 0, stdout: "hc 0.1.23\n", stderr: "" };
    if (program.endsWith("/goat2-pen") || program.endsWith("/goat2-pen-rust")) return { exitCode: 0, stdout: `pen ${NIGHTLY_VERSION}\n`, stderr: "" };
    if (program.endsWith("/goat2-host")) return { exitCode: 0, stdout: JSON.stringify({ version: `goat2-v${NIGHTLY_VERSION}` }), stderr: "" };
    return { exitCode: 0, stdout: "ok\n", stderr: "" };
  };
}

describe("verifyMacArtifacts compile cache and AppleDouble checks (P14-7)", () => {
  it("verifies a complete macOS prepared compile cache across both DMG and ZIP .app bundles", async () => {
    const work = await mkdtemp(join(tmpdir(), "goat2-verify-mac-cc-ok-"));
    try {
      const dir = join(work, "artifacts");
      const reportPath = join(work, "report.json");
      await seedMacDir(dir);
      const report = await verifyMacArtifacts(
        { dir, version: NIGHTLY_VERSION, channel: "nightly", sha: TEST_SHA, team: GOAT2_APPLE_TEAM_ID, requireSigning: true, reportPath },
        mockMacVerifyRunner("valid"),
      );
      assert.equal(report.ok, true);
      for (const archive of [".dmg", ".zip"]) {
        assert.ok(report.checks.some((c) => c.includes(archive) && c.includes("prepared compile cache (2 entries)")), `${archive} compile cache verified`);
        assert.ok(report.checks.some((c) => c.includes(archive) && c.includes("zero AppleDouble ._")), `${archive} zero AppleDouble checked`);
      }
    } finally {
      await rm(work, { recursive: true, force: true });
    }
  });

  it("rejects missing chunks, stray ._ files, wrong arch, and AppleDouble files inside macOS .app bundles", async () => {
    const cases: ReadonlyArray<readonly ["missing-chunk" | "stray" | "wrong-arch" | "appledouble", RegExp]> = [
      ["missing-chunk", /prepared compile cache: no entry for app\.asar\/dist\/b\.js/u],
      ["stray", /prepared compile cache: unlisted files: \._manifest\.json/u],
      ["wrong-arch", /prepared compile cache: made on darwin-x64, package is darwin-arm64/u],
      ["appledouble", /contains forbidden AppleDouble \._ entries: Contents\/Resources\/\._app\.asar/u],
    ];
    for (const [mode, pattern] of cases) {
      const work = await mkdtemp(join(tmpdir(), `goat2-verify-mac-cc-${mode}-`));
      try {
        const dir = join(work, "artifacts");
        const reportPath = join(work, "report.json");
        await seedMacDir(dir);
        await assert.rejects(() =>
          verifyMacArtifacts(
            { dir, version: NIGHTLY_VERSION, channel: "nightly", sha: TEST_SHA, team: GOAT2_APPLE_TEAM_ID, requireSigning: true, reportPath },
            mockMacVerifyRunner(mode),
          ),
        );
        const saved = JSON.parse(await readFile(reportPath, "utf8")) as MacVerifyReport;
        assert.match(saved.problems.join("\n"), pattern, mode);
      } finally {
        await rm(work, { recursive: true, force: true });
      }
    }
  });
});

describe("packageMacRelease pre-notarization compile cache and hygiene checks (P14-7)", () => {
  async function createPkgFixture(baseDir: string) {
    const appPath = join(baseDir, "GOAT 2 (Nightly).app");
    const resDir = join(appPath, "Contents", "Resources");
    const binDir = join(resDir, "bin");
    await mkdir(binDir, { recursive: true });
    await writeFile(join(appPath, "Contents", "Info.plist"), "<plist version=\"1.0\"><dict/></plist>");
    for (const bin of [...GOAT2_CLI_BINARIES, ...GOAT2_PEN_BINARIES, GOAT2_SANDBOX_BINARY, GOAT2_ASIDE_ACP_BINARY, "hc"]) {
      await writeFile(join(binDir, bin), `#!/bin/sh\necho ${bin}\n`, { mode: 0o755 });
    }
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
    await writeFile(join(repoRoot, "LICENSE"), "MIT\n");
    await writeFile(join(repoRoot, "NOTICE"), "Notice\n");
    await writeFile(join(repoRoot, "apps", "desktop", "resources", "entitlements.mac.renderer.plist"), "<plist><dict/></plist>\n");
    const serverRuntimeDir = join(baseDir, "runtime");
    await mkdir(join(serverRuntimeDir, "node", "bin"), { recursive: true });
    await writeFile(join(serverRuntimeDir, "node", "bin", "node"), "#!/bin/sh\necho v26.12.1\n", { mode: 0o755 });
    await writeFile(join(serverRuntimeDir, "node", "LICENSE"), "Node\n");
    return { appPath, repoRoot, serverRuntimeDir };
  }

  it("refuses broken compile cache, missing required cache, .dSYM, and ._ files before calling xcrun notarytool", async () => {
    const work = await mkdtemp(join(tmpdir(), "goat2-pkg-mac-cc-"));
    try {
      const { appPath, repoRoot, serverRuntimeDir } = await createPkgFixture(work);
      await stageAppAsarWithChunks(appPath, ["a.js", "b.js"]);
      const calls: string[] = [];
      const runner: CommandRunner = async (program, args) => {
        calls.push(program);
        if (program === "codesign" && args[0] === "-dvv") {
          return { exitCode: 0, stdout: "", stderr: `CodeDirectory v=20500 flags=0x10000(runtime)\nTeamIdentifier=${GOAT2_APPLE_TEAM_ID}\n` };
        }
        return { exitCode: 0, stdout: "", stderr: "" };
      };
      const base = {
        appPath, channel: "nightly" as const, version: NIGHTLY_VERSION, sha: TEST_SHA,
        outputDir: join(work, "out"), identity: TEST_IDENTITY, notaryProfile: "goat-notary",
        repoRoot, serverRuntimeDir, requireNotarization: true,
      };

      // Missing cache refused when requireCompileCache is set.
      await assert.rejects(() => packageMacRelease({ ...base, requireCompileCache: true }, runner), /prepared compile cache/u);
      assert.equal(calls.includes("xcrun"), false, "never notarizes when required compile cache is missing");

      // Incomplete cache refused even when requireCompileCache is false.
      const versionKey = compileCacheVersionKey(NIGHTLY_VERSION, TEST_SHORT_SHA);
      await writeMacPreparedCache(appPath, versionKey, [["a.js", "0000000a"]]);
      calls.length = 0;
      await assert.rejects(() => packageMacRelease(base, runner), /no entry for app\.asar\/dist\/b\.js/u);
      assert.equal(calls.includes("xcrun"), false, "never notarizes an incomplete compile cache");

      // Valid cache + forbidden AppleDouble ._ file refused.
      await rm(join(appPath, "Contents", "Resources", COMPILE_CACHE_DIR_NAME), { recursive: true, force: true });
      await writeMacPreparedCache(appPath, versionKey, [["a.js", "0000000a"], ["b.js", "0000000b"]]);
      await writeFile(join(appPath, "Contents", "Resources", "._stray"), "x");
      calls.length = 0;
      await assert.rejects(() => packageMacRelease({ ...base, requireCompileCache: true }, runner), /AppleDouble \._/u);
      assert.equal(calls.includes("xcrun"), false);
      await rm(join(appPath, "Contents", "Resources", "._stray"));

      // Forbidden .dSYM refused.
      await mkdir(join(appPath, "Contents", "Resources", "bin", "goat2-host.dSYM"), { recursive: true });
      calls.length = 0;
      await assert.rejects(() => packageMacRelease({ ...base, requireCompileCache: true }, runner), /\.dSYM/u);
      assert.equal(calls.includes("xcrun"), false);

      // CLI flag --require-compile-cache parses cleanly.
      const parsed = parsePackageArgs([
        "--app", "/tmp/GOAT 2.app", "--channel", "stable", "--version", "1.0.0", "--sha", TEST_SHA,
        "--output-dir", "/tmp/out", "--identity", TEST_IDENTITY, "--require-compile-cache",
      ]);
      assert.equal(parsed.requireCompileCache, true);
    } finally {
      await rm(work, { recursive: true, force: true });
    }
  });
});
