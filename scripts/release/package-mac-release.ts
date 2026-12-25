#!/usr/bin/env node
// Packages a signed GOAT 2 macOS .app bundle into notarized & stapled distributables:
//   - GOAT-2-<channel>-<version>-<shortSha>-darwin-arm64.zip
//   - GOAT-2-<channel>-<version>-<shortSha>-darwin-arm64.dmg
//   - goat2-host-darwin-arm64.tar.gz
// Lifted from v1 scripts/finalize-macos-dmg.ts and CLI archive packaging concepts.
import { chmod, copyFile, lstat, mkdir, mkdtemp, readdir, rm, stat, symlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { basename, dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { checkPreparedCompileCache } from "../../apps/desktop/scripts/prepare-compile-cache.ts";
import { copyLinkFreeHelperTree, writeLegacyBrowserHelperStandIns, writeLegacyEngineHelperStandIns, writeLegacyForgeHelperStandIns, writeLegacySpeechHelperStandIns } from "./package-platform-release.ts";
import { findAppleDoubleEntries } from "./verify-mac-signing.ts";
import {
  GOAT2_APPLE_TEAM_ID,
  GOAT2_CLI_BINARIES,
  GOAT2_PEN_BINARIES,
  GOAT2_SANDBOX_BINARY,
  findDsymEntries,
  serverHelpersForTarget,
  THIRD_PARTY_NOTICES_FILE,
  speechEngineEntries,
  SPEECH_ENGINE_DIR,
  cliArchiveFileName,
  cliArchiveStem,
  defaultCommandRunner,
  hasHardenedRuntimeFlag,
  isMainModule,
  macDmgFileName,
  macZipFileName,
  parseTeamIdentifier,
  requireCommand,
  releaseServerArchiveEntries,
  serverPenRelPaths,
  serverSandboxRelPaths,
  shortShaOf,
  validateAppleTeamId,
  validateFullSha,
  validateVersionForChannel,
  type CommandRunner,
  type ReleaseChannel,
  type RuntimeManifest,
} from "./release-types.ts";

const DEFAULT_NOTARY_PROFILE = "goat-notary";
// ditto stores extended attributes and resource forks (quarantine/provenance flags on the Electron files) as
// AppleDouble ._ entries in a zip; the verifier rejects those (dry run 47271483870), and a signed app keeps everything
// it needs (signatures, stapled ticket) in ordinary files.
const DITTO_ZIP_ARGS = ["-c", "-k", "--norsrc", "--noextattr", "--noacl", "--keepParent"] as const;
const SAFE_IDENTITY_RE = /^[A-Za-z0-9.,:_()/+\s@-]+$/u;
const SAFE_PROFILE_RE = /^[A-Za-z0-9._-]+$/u;

export interface NotaryConfig {
  readonly profile: string;
  readonly keychain?: string;
}

export interface NotaryResult {
  readonly status: string;
  readonly id?: string;
}

export interface CreateSignedDmgOptions {
  readonly appPath: string;
  readonly dmgPath: string;
  readonly identity: string;
  readonly keychain?: string;
  readonly notaryProfile?: string;
  readonly requireNotarization: boolean;
}

export interface BuildCliArchiveOptions {
  readonly appPath: string;
  readonly outputDir: string;
  readonly repoRoot: string;
  readonly version: string;
  readonly channel: ReleaseChannel;
  readonly sha: string;
  readonly identity?: string;
  readonly serverRuntimeDir?: string;
  readonly teamId?: string;
  readonly notaryProfile?: string;
  readonly keychain?: string;
  readonly requireNotarization: boolean;
}

export interface PackageMacReleaseOptions {
  readonly appPath: string;
  readonly channel: ReleaseChannel;
  readonly version: string;
  readonly sha: string;
  readonly outputDir: string;
  readonly identity: string;
  readonly notaryProfile: string;
  readonly keychain?: string;
  readonly teamId?: string;
  readonly repoRoot?: string;
  readonly serverRuntimeDir?: string;
  readonly requireNotarization: boolean;
  /** Fail closed before notarization when Contents/Resources/node-compile-cache is absent. */
  readonly requireCompileCache?: boolean;
}

export interface PackageMacReleaseResult {
  readonly shortSha: string;
  readonly dmgPath: string;
  readonly zipPath: string;
  readonly cliArchivePath: string;
  readonly notarized: boolean;
}

function validateIdentity(identity: string): string {
  const trimmed = identity.trim();
  if (trimmed.length === 0 || trimmed === "-") {
    throw new Error("Mac release packaging requires a Developer ID signing identity (not empty or '-').");
  }
  if (!SAFE_IDENTITY_RE.test(trimmed)) {
    throw new Error("Signing identity contains unsupported characters.");
  }
  return trimmed;
}

function validateNotaryProfile(profile: string): string {
  const trimmed = profile.trim();
  if (trimmed.length === 0 || !SAFE_PROFILE_RE.test(trimmed)) {
    throw new Error(`Invalid notarytool keychain profile name: ${JSON.stringify(profile)}`);
  }
  return trimmed;
}

function parseNotarySubmissionJson(stdout: string, artifactLabel: string): NotaryResult {
  const trimmed = stdout.trim();
  let parsed: unknown;
  try {
    parsed = JSON.parse(trimmed);
  } catch {
    throw new Error(`${artifactLabel}: notarytool did not return valid JSON.`);
  }
  if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) {
    throw new Error(`${artifactLabel}: notarytool JSON payload is not an object.`);
  }
  const record = parsed as Record<string, unknown>;
  const status = record["status"];
  if (typeof status !== "string" || status.trim().length === 0) {
    throw new Error(`${artifactLabel}: notarytool JSON response missing status.`);
  }
  const id = typeof record["id"] === "string" ? record["id"] : undefined;
  return id !== undefined ? { status, id } : { status };
}

export async function notarizeArtifact(
  artifactPath: string,
  config: NotaryConfig,
  runner: CommandRunner = defaultCommandRunner,
): Promise<NotaryResult> {
  const profile = validateNotaryProfile(config.profile);
  const args = [
    "notarytool",
    "submit",
    artifactPath,
    "--keychain-profile",
    profile,
    ...(config.keychain ? ["--keychain", config.keychain] : []),
    "--wait",
    "--output-format",
    "json",
  ];
  const submitted = await requireCommand(runner, "xcrun", args);
  const label = basename(artifactPath);
  const parsed = parseNotarySubmissionJson(submitted.stdout, label);
  if (parsed.status !== "Accepted") {
    const idSuffix = parsed.id ? ` (id=${parsed.id})` : "";
    throw new Error(`${label}: notarization rejected with status ${parsed.status}${idSuffix}`);
  }
  return parsed;
}

async function verifyCodeSignature(
  targetPath: string,
  expectedTeamId: string,
  options: { readonly deep: boolean; readonly requireRuntime: boolean },
  runner: CommandRunner,
): Promise<void> {
  const verifyArgs = options.deep
    ? ["--verify", "--deep", "--strict", targetPath]
    : ["--verify", "--strict", targetPath];
  await requireCommand(runner, "codesign", verifyArgs);
  const details = await requireCommand(runner, "codesign", ["-dvv", targetPath]);
  const combined = `${details.stdout}\n${details.stderr}`;
  const team = parseTeamIdentifier(combined);
  if (team !== expectedTeamId) {
    throw new Error(
      `${basename(targetPath)}: expected TeamIdentifier=${expectedTeamId}, got ${team ?? "none"}`,
    );
  }
  if (options.requireRuntime && !hasHardenedRuntimeFlag(combined)) {
    throw new Error(`${basename(targetPath)}: binary is missing hardened runtime (--options runtime)`);
  }
}

export async function createSignedDmg(
  options: CreateSignedDmgOptions,
  runner: CommandRunner = defaultCommandRunner,
): Promise<string> {
  const identity = validateIdentity(options.identity);
  const appPath = resolve(options.appPath);
  const dmgPath = resolve(options.dmgPath);
  const appBaseName = basename(appPath);
  if (!appBaseName.endsWith(".app")) {
    throw new Error(`Expected a .app bundle path, got: ${appPath}`);
  }
  const volumeName = appBaseName.slice(0, -".app".length);

  const stageParent = await mkdtemp(join(tmpdir(), "goat2-dmg-stage-"));
  try {
    const stageDir = join(stageParent, "stage");
    await mkdir(stageDir, { recursive: true });
    await requireCommand(runner, "ditto", [appPath, join(stageDir, appBaseName)]);
    await symlink("/Applications", join(stageDir, "Applications"));

    await mkdir(dirname(dmgPath), { recursive: true });
    await requireCommand(runner, "hdiutil", [
      "create",
      "-volname",
      volumeName,
      "-srcfolder",
      stageDir,
      "-ov",
      "-format",
      "UDZO",
      dmgPath,
    ]);

    const signArgs = [
      "--force",
      "--sign",
      identity,
      "--timestamp",
      ...(options.keychain ? ["--keychain", options.keychain] : []),
      dmgPath,
    ];
    await requireCommand(runner, "codesign", signArgs);

    if (options.requireNotarization) {
      const profile = validateNotaryProfile(options.notaryProfile ?? DEFAULT_NOTARY_PROFILE);
      await notarizeArtifact(
        dmgPath,
        { profile, ...(options.keychain ? { keychain: options.keychain } : {}) },
        runner,
      );
      await requireCommand(runner, "xcrun", ["stapler", "staple", dmgPath]);
      await requireCommand(runner, "xcrun", ["stapler", "validate", dmgPath]);
      await requireCommand(runner, "spctl", [
        "-a",
        "-t",
        "open",
        "--context",
        "context:primary-signature",
        "-v",
        dmgPath,
      ]);
    }
    return dmgPath;
  } finally {
    await rm(stageParent, { recursive: true, force: true });
  }
}

async function assertRegularFile(filePath: string, label: string): Promise<void> {
  let info;
  try {
    info = await lstat(filePath);
  } catch {
    throw new Error(`Missing required file for ${label}: ${filePath}`);
  }
  if (info.isSymbolicLink() || !info.isFile()) {
    throw new Error(`Expected regular file (not symlink) for ${label}: ${filePath}`);
  }
}

export async function buildCliArchive(
  options: BuildCliArchiveOptions,
  runner: CommandRunner = defaultCommandRunner,
): Promise<string> {
  const version = validateVersionForChannel(options.version, options.channel);
  const sha = validateFullSha(options.sha);
  const shortSha = shortShaOf(sha);
  const teamId = validateAppleTeamId(options.teamId ?? GOAT2_APPLE_TEAM_ID);

  const appPath = resolve(options.appPath);
  const binDir = join(appPath, "Contents", "Resources", "bin");
  const repoRoot = resolve(options.repoRoot);
  const outputDir = resolve(options.outputDir);

  const stem = cliArchiveStem("darwin", "arm64");
  const archiveName = cliArchiveFileName("darwin", "arm64");
  const archivePath = join(outputDir, archiveName);

  const tempParent = await mkdtemp(join(tmpdir(), "goat2-cli-stage-"));
  try {
    const stageDir = join(tempParent, stem);
    await mkdir(stageDir, { recursive: true });

    for (const binaryName of GOAT2_CLI_BINARIES) {
      const srcPath = join(binDir, binaryName);
      await assertRegularFile(srcPath, `CLI binary ${binaryName}`);
      const destPath = join(stageDir, binaryName);
      await copyFile(srcPath, destPath);
      await chmod(destPath, 0o755);
      await verifyCodeSignature(
        destPath,
        teamId,
        { deep: false, requireRuntime: true },
        runner,
      );
    }
    // The Pen 2 nodes (Go goat2-pen and Rust goat2-pen-rust) the desktop bundle signs beside goat2-host
    // (Contents/Resources/bin); goat2-host finds the selected one beside itself before PATH, so the server archive
    // carries the same signed copies.
    const penRels = serverPenRelPaths("darwin");
    for (const penRel of penRels) {
      const penSrc = join(binDir, penRel);
      await assertRegularFile(penSrc, `Pen 2 node ${penRel}`);
      const penDest = join(stageDir, penRel);
      await copyFile(penSrc, penDest);
      await chmod(penDest, 0o755);
      await verifyCodeSignature(penDest, teamId, { deep: false, requireRuntime: true }, runner);
    }
    // The sandbox launcher, the signed copy from the app like the Pen 2 nodes.
    const sandboxRels = serverSandboxRelPaths("darwin");
    for (const rel of sandboxRels) {
      const src = join(binDir, rel);
      await assertRegularFile(src, `sandbox launcher ${rel}`);
      const dest = join(stageDir, rel);
      await copyFile(src, dest);
      await chmod(dest, 0o755);
      await verifyCodeSignature(dest, teamId, { deep: false, requireRuntime: true }, runner);
    }

    const resourcesDir = join(appPath, "Contents", "Resources");
    for (const legalFile of ["LICENSE", "NOTICE"] as const) {
      const srcLegal = join(repoRoot, legalFile);
      await assertRegularFile(srcLegal, legalFile);
      await copyFile(srcLegal, join(stageDir, legalFile));
    }
    // The signed app carries it too (build-dev-app.sh), and both hold the same file.
    const notices = join(resourcesDir, THIRD_PARTY_NOTICES_FILE);
    await assertRegularFile(notices, THIRD_PARTY_NOTICES_FILE);
    await copyFile(notices, join(stageDir, THIRD_PARTY_NOTICES_FILE));

    const runtimeManifest: RuntimeManifest = {
      schemaVersion: 1,
      version,
      channel: options.channel,
      commit: sha,
      platform: "darwin",
      arch: "arm64",
      binaries: [...GOAT2_CLI_BINARIES, ...penRels, ...sandboxRels],
    };
    await writeFile(
      join(stageDir, "runtime-manifest.json"),
      `${JSON.stringify(runtimeManifest, null, 2)}\n`,
      "utf8",
    );

    const bundledPubKey = join(resourcesDir, "release-public-key.pem");
    await assertRegularFile(bundledPubKey, "release-public-key.pem");
    await copyFile(bundledPubKey, join(stageDir, "release-public-key.pem"));

    const hcSrc = join(binDir, "hc");
    await assertRegularFile(hcSrc, "herdr-core hc");
    const hcDest = join(stageDir, "hc");
    await copyFile(hcSrc, hcDest);
    await chmod(hcDest, 0o755);
    await verifyCodeSignature(hcDest, teamId, { deep: false, requireRuntime: true }, runner);
    await copyLinkFreeHelperTree(
      join(resourcesDir, "herdr-core"),
      join(stageDir, "herdr-core"),
      resourcesDir,
      "herdr-core",
    );

    for (const helper of serverHelpersForTarget("darwin", "arm64")) {
      const srcHelper = join(resourcesDir, helper);
      await assertRegularFile(join(srcHelper, "package.json"), `${helper}/package.json`);
      await mkdir(join(stageDir, helper), { recursive: true });
      await copyFile(join(srcHelper, "package.json"), join(stageDir, helper, "package.json"));
      await copyLinkFreeHelperTree(join(srcHelper, "dist"), join(stageDir, helper, "dist"), srcHelper, `${helper}/dist`);
      await copyLinkFreeHelperTree(
        join(srcHelper, "node_modules"),
        join(stageDir, helper, "node_modules"),
        srcHelper,
        `${helper}/node_modules`,
      );
    }

    // The native speech engine the signed app carries beside its goat2-host (goat2-host --speech-worker).
    for (const entry of speechEngineEntries("darwin", "arm64")) {
      await assertRegularFile(join(resourcesDir, "bin", entry), entry);
    }
    await copyLinkFreeHelperTree(
      join(resourcesDir, "bin", SPEECH_ENGINE_DIR),
      join(stageDir, SPEECH_ENGINE_DIR),
      join(resourcesDir, "bin"),
      SPEECH_ENGINE_DIR,
    );
    // Hosts from before the speech worker accept this archive only with the retired helper's three entries.
    await writeLegacySpeechHelperStandIns(stageDir);
    await writeLegacyBrowserHelperStandIns(stageDir);
    await writeLegacyEngineHelperStandIns(stageDir);
    await writeLegacyForgeHelperStandIns(stageDir);

    if (options.serverRuntimeDir === undefined) {
      throw new Error("macOS server archive requires --server-runtime-dir (for pinned darwin-arm64 Node).");
    }
    const runtimeDir = resolve(options.serverRuntimeDir);
    await copyLinkFreeHelperTree(join(runtimeDir, "node"), join(stageDir, "node"), runtimeDir, "server runtime node");
    const stagedNode = join(stageDir, "node", "bin", "node");
    await assertRegularFile(stagedNode, "node/bin/node");
    await chmod(stagedNode, 0o755);
    if (options.identity !== undefined) {
      const nodeEntitlements = join(repoRoot, "apps", "desktop", "resources", "entitlements.mac.renderer.plist");
      await assertRegularFile(nodeEntitlements, "entitlements.mac.renderer.plist");
      const signArgs = [
        "--force", "--timestamp", "--options", "runtime",
        "--entitlements", nodeEntitlements,
        ...(options.keychain ? ["--keychain", options.keychain] : []),
        "--sign", validateIdentity(options.identity),
        stagedNode,
      ];
      await requireCommand(runner, "codesign", signArgs);
    }
    await verifyCodeSignature(stagedNode, teamId, { deep: false, requireRuntime: true }, runner);

    for (const rel of releaseServerArchiveEntries("darwin", "arm64")) {
      const entryPath = join(stageDir, rel);
      const info = await lstat(entryPath).catch(() => null);
      if (info === null || info.isSymbolicLink() || (rel.endsWith("/") ? !info.isDirectory() : !info.isFile())) {
        throw new Error(`macOS server archive missing or invalid required piece: ${rel}`);
      }
    }
    const assertNoSymlinks = async (dir: string): Promise<void> => {
      for (const entry of await readdir(dir, { withFileTypes: true })) {
        const full = join(dir, entry.name);
        if (entry.isSymbolicLink()) throw new Error(`macOS server archive contains symlink: ${full}`);
        if (entry.isDirectory()) await assertNoSymlinks(full);
      }
    };
    await assertNoSymlinks(stageDir);

    if (options.requireNotarization) {
      const profile = validateNotaryProfile(options.notaryProfile ?? DEFAULT_NOTARY_PROFILE);
      const notaryZip = join(tempParent, `${stem}-notary.zip`);
      await requireCommand(runner, "ditto", [...DITTO_ZIP_ARGS, stageDir, notaryZip]);
      await notarizeArtifact(
        notaryZip,
        { profile, ...(options.keychain ? { keychain: options.keychain } : {}) },
        runner,
      );
    }

    await mkdir(outputDir, { recursive: true });
    await rm(archivePath, { force: true });
    await requireCommand(
      runner,
      "tar",
      ["-czf", archivePath, "-C", tempParent, stem],
      { env: { COPYFILE_DISABLE: "1" } },
    );
    return archivePath;
  } finally {
    await rm(tempParent, { recursive: true, force: true });
  }
}

export async function packageMacRelease(
  options: PackageMacReleaseOptions,
  runner: CommandRunner = defaultCommandRunner,
): Promise<PackageMacReleaseResult> {
  const version = validateVersionForChannel(options.version, options.channel);
  const sha = validateFullSha(options.sha);
  const shortSha = shortShaOf(sha);
  const identity = validateIdentity(options.identity);
  const teamId = validateAppleTeamId(options.teamId ?? GOAT2_APPLE_TEAM_ID);
  const notaryProfile = options.requireNotarization
    ? validateNotaryProfile(options.notaryProfile)
    : options.notaryProfile;

  const appPath = resolve(options.appPath);
  if (!basename(appPath).endsWith(".app")) {
    throw new Error(`--app must point to a .app bundle: ${appPath}`);
  }
  let appStat;
  try {
    appStat = await stat(appPath);
  } catch {
    throw new Error(`--app bundle does not exist: ${appPath}`);
  }
  if (!appStat.isDirectory()) {
    throw new Error(`--app is not a directory: ${appPath}`);
  }

  const outputDir = resolve(options.outputDir);
  const defaultRepoRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..", "..");
  const repoRoot = resolve(options.repoRoot ?? defaultRepoRoot);

  // Verify the built .app is already signed with the expected Apple Team ID.
  await verifyCodeSignature(appPath, teamId, { deep: true, requireRuntime: false }, runner);
  // The Pen 2 nodes (Go goat2-pen and Rust goat2-pen-rust) ship beside the goat2-host the app launches
  // (apps/desktop/src/main.ts: <Resources>/bin/goat2-host), where goat2-host looks for the selected one first.
  // scripts/build-dev-app.sh copies them there before the app is signed; an app without either, or with one not signed
  // by the team with hardened runtime, is refused before any notarization. The same holds for the sandbox launcher.
  for (const name of [...GOAT2_PEN_BINARIES, GOAT2_SANDBOX_BINARY]) {
    const appBin = join(appPath, "Contents", "Resources", "bin", name);
    await assertRegularFile(appBin, `desktop app Contents/Resources/bin/${name}`);
    await verifyCodeSignature(appBin, teamId, { deep: false, requireRuntime: true }, runner);
  }
  // Fail closed before notarization on a broken/missing prepared compile cache, .dSYM, or AppleDouble ._ entry.
  const ccProblems: string[] = [];
  const ccChecks: string[] = [];
  await checkPreparedCompileCache({
    platform: "darwin",
    arch: "arm64",
    appPath,
    version,
    shortSha,
    label: basename(appPath),
    problems: ccProblems,
    checks: ccChecks,
    ...(options.requireCompileCache === true ? { requirePresent: true } : {}),
  });
  if (ccProblems.length > 0) throw new Error(ccProblems.join("; "));
  const dsyms = await findDsymEntries(appPath);
  if (dsyms.length > 0) throw new Error(`${basename(appPath)}: contains forbidden .dSYM entries: ${dsyms.join(", ")}`);
  const appleDoubles = await findAppleDoubleEntries(appPath);
  if (appleDoubles.length > 0) throw new Error(`${basename(appPath)}: contains forbidden AppleDouble ._ entries: ${appleDoubles.join(", ")}`);

  await mkdir(outputDir, { recursive: true });

  const workDir = await mkdtemp(join(tmpdir(), "goat2-pkg-mac-"));
  try {
    if (options.requireNotarization) {
      const appNotaryZip = join(workDir, "app-notary.zip");
      await requireCommand(runner, "ditto", [...DITTO_ZIP_ARGS, appPath, appNotaryZip]);
      await notarizeArtifact(
        appNotaryZip,
        {
          profile: notaryProfile,
          ...(options.keychain ? { keychain: options.keychain } : {}),
        },
        runner,
      );
      await requireCommand(runner, "xcrun", ["stapler", "staple", appPath]);
      await requireCommand(runner, "xcrun", ["stapler", "validate", appPath]);
    }

    const zipPath = join(outputDir, macZipFileName(options.channel, version, shortSha));
    await rm(zipPath, { force: true });
    await requireCommand(runner, "ditto", [...DITTO_ZIP_ARGS, appPath, zipPath]);

    const dmgPath = await createSignedDmg(
      {
        appPath,
        dmgPath: join(outputDir, macDmgFileName(options.channel, version, shortSha)),
        identity,
        ...(options.keychain ? { keychain: options.keychain } : {}),
        notaryProfile,
        requireNotarization: options.requireNotarization,
      },
      runner,
    );

    const cliArchivePath = await buildCliArchive(
      {
        appPath,
        outputDir,
        repoRoot,
        version,
        channel: options.channel,
        sha,
        identity,
        ...(options.serverRuntimeDir !== undefined ? { serverRuntimeDir: options.serverRuntimeDir } : {}),
        teamId,
        notaryProfile,
        ...(options.keychain ? { keychain: options.keychain } : {}),
        requireNotarization: options.requireNotarization,
      },
      runner,
    );

    return {
      shortSha,
      dmgPath,
      zipPath,
      cliArchivePath,
      notarized: options.requireNotarization,
    };
  } finally {
    await rm(workDir, { recursive: true, force: true });
  }
}

function readRequiredArg(argv: readonly string[], index: number, flag: string): string {
  const value = argv[index];
  if (value === undefined || value.startsWith("--")) {
    throw new Error(`${flag} requires a value.`);
  }
  return value;
}

export function parsePackageArgs(argv: readonly string[]): PackageMacReleaseOptions {
  let appPath = "";
  let channel: ReleaseChannel | "" = "";
  let version = "";
  let sha = "";
  let outputDir = "";
  let identity = "";
  let notaryProfile = DEFAULT_NOTARY_PROFILE;
  let keychain: string | undefined;
  let repoRoot: string | undefined;
  let serverRuntimeDir: string | undefined;
  let requireNotarization = true;
  let requireCompileCache = false;

  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--app") {
      appPath = readRequiredArg(argv, ++i, "--app");
    } else if (arg === "--channel") {
      const val = readRequiredArg(argv, ++i, "--channel");
      if (val !== "nightly" && val !== "stable") {
        throw new Error(`--channel must be nightly or stable, got: ${val}`);
      }
      channel = val;
    } else if (arg === "--version") {
      version = readRequiredArg(argv, ++i, "--version");
    } else if (arg === "--sha") {
      sha = readRequiredArg(argv, ++i, "--sha");
    } else if (arg === "--output-dir") {
      outputDir = readRequiredArg(argv, ++i, "--output-dir");
    } else if (arg === "--identity") {
      identity = readRequiredArg(argv, ++i, "--identity");
    } else if (arg === "--notary-profile") {
      notaryProfile = readRequiredArg(argv, ++i, "--notary-profile");
    } else if (arg === "--keychain") {
      keychain = readRequiredArg(argv, ++i, "--keychain");
    } else if (arg === "--repo-root") {
      repoRoot = readRequiredArg(argv, ++i, "--repo-root");
    } else if (arg === "--server-runtime-dir") {
      serverRuntimeDir = readRequiredArg(argv, ++i, "--server-runtime-dir");
    } else if (arg === "--require-notarization") {
      requireNotarization = true;
    } else if (arg === "--skip-notarization") {
      requireNotarization = false;
    } else if (arg === "--require-compile-cache") {
      requireCompileCache = true;
    } else {
      throw new Error(`Unknown option: ${String(arg)}`);
    }
  }

  if (!appPath) throw new Error("Missing required flag: --app");
  if (!channel) throw new Error("Missing required flag: --channel");
  if (!version) throw new Error("Missing required flag: --version");
  if (!sha) throw new Error("Missing required flag: --sha");
  if (!outputDir) throw new Error("Missing required flag: --output-dir");
  if (!identity) throw new Error("Missing required flag: --identity");

  return {
    appPath,
    channel,
    version,
    sha,
    outputDir,
    identity,
    notaryProfile,
    ...(keychain !== undefined ? { keychain } : {}),
    ...(repoRoot !== undefined ? { repoRoot } : {}),
    ...(serverRuntimeDir !== undefined ? { serverRuntimeDir } : {}),
    requireNotarization,
    ...(requireCompileCache ? { requireCompileCache: true } : {}),
  };
}

if (isMainModule(import.meta.url)) {
  try {
    const options = parsePackageArgs(process.argv.slice(2));
    const result = await packageMacRelease(options);
    process.stdout.write(
      `Packaged GOAT 2 Mac release (${result.shortSha}, notarized=${result.notarized}):\n` +
        `  DMG: ${result.dmgPath}\n` +
        `  ZIP: ${result.zipPath}\n` +
        `  CLI: ${result.cliArchivePath}\n`,
    );
  } catch (error) {
    process.stderr.write(
      `package-mac-release: ${error instanceof Error ? error.message : String(error)}\n`,
    );
    process.exit(1);
  }
}
