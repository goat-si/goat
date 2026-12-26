#!/usr/bin/env node
// Verifies GOAT 2 release artifacts (macOS, Linux, Windows) and assembles the final release
// directory (manifest, desktop feed, host feed, latest tag pointer, SHA256SUMS).
import { lstat, mkdir, mkdtemp, readdir, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { tarOwnerProblems } from "./linux-tar-owner.ts";
import * as rt from "./release-types.ts";
import type {
  AssetDigest, CommandRunner, CrossArch, CrossPlatform, HostReleaseFeed, HostReleaseFeedArchive,
  MacVerifyInput, MacVerifyReport, PlatformVerifyReport, ReleaseChannel, ReleaseManifest,
  UpdateFeedArtifact,
} from "./release-types.ts";
import {
  assertCommonReportMatch, checkBundledPenVersion, checkEntitlementsProblems, checkExpectedBundledKey,
  checkInfoPlistProblems, extractReportBundledKeySha, inspectHostBinariesArch,
  inspectLinuxDesktopTree, inspectMachOArch, inspectNsisInstaller, inspectWindowsStagedAppDir,
  isPlainObject, parseVerifyReport, publicKeyPemSha256, readBundledPublicKeySha256,
  validateHostVersionStdout, validateLinuxDesktopTarEntries, validateMacZipListingEntries, validateReportInputsExact,
  verifyBundledKeysMatchSigningPolicy,
} from "./verify-binary-format.ts";
import { MACOS_SERVER_NODE_MAX_MINOS_VERSION, auditLinuxTreeElfFloors, auditMacTreeMachOFloors } from "./verify-abi-floor.ts";
import { checkServerPieces } from "./verify-server-archive.ts";
import { removeTempTree } from "./temp-cleanup.ts";
import { resolveMldsa65Signing, writeMldsa65SumsSignature } from "./mldsa65.ts";
import { writeReleaseChecksums } from "./release-checksums.ts";
import { writeReleaseDeltas } from "./release-deltas.ts";
import { desktopFeedExpiresAt, desktopFeedRollout, desktopFeedSerial, signDesktopFeed, validateDesktopFeedMinOs, type SignableDesktopFeedManifest } from "./desktop-feed.ts";
import { checkRegularFile, verifyCuaDriverFiles } from "./cua-artifacts.ts";
import { type SignedCtx, findAppleDoubleEntries, readXmlDict, runSignedCheck, verifyHostLauncherBundle, verifyNestedEntitlements, verifyTeamCodeSign } from "./verify-mac-signing.ts";
import { type AuthenticodeExpectation, checkAuthenticodeScope, parseAuthenticodeScopes, parseTrust } from "./windows-signing.ts";
import { extractWindowsZip, inspectWindowsZip } from "./windows-zip.ts";

export { parseXmlPlist } from "./release-types.ts";
export { checkEntitlementsProblems, checkInfoPlistProblems, checkNestedEntitlementsProblems } from "./verify-binary-format.ts";

const REPO_SLUG_RE = /^[A-Za-z0-9._-]+\/[A-Za-z0-9._-]+$/u;
const CROSS_TARGETS: ReadonlyArray<{ readonly platform: CrossPlatform; readonly arch: CrossArch }> = [
  { platform: "linux", arch: "x64" },
  { platform: "linux", arch: "arm64" },
  { platform: "windows", arch: "x64" },
  { platform: "windows", arch: "arm64" },
];

async function collectExpectedArtifacts(
  dir: string,
  names: readonly string[],
  problems: string[],
  checks: string[],
): Promise<{ readonly inputs: MacVerifyInput[]; readonly present: Set<string> }> {
  const inputs: MacVerifyInput[] = [];
  const present = new Set<string>();
  for (const name of names) {
    const filePath = join(dir, name);
    try {
      const st = await lstat(filePath);
      if (!st.isFile() || st.isSymbolicLink() || st.size === 0) {
        problems.push(`${name}: expected non-empty regular file`);
        continue;
      }
      const hashed = await rt.hashFile(filePath);
      inputs.push({ name, size: hashed.size, sha256: hashed.sha256 });
      present.add(name);
      checks.push(`present: ${name}`);
    } catch {
      problems.push(`missing expected artifact: ${name}`);
    }
  }
  return { inputs, present };
}

async function writeReportAndThrowIfFailed<T extends { readonly problems: readonly string[] }>(
  reportPath: string,
  report: T,
  label: string,
): Promise<T> {
  const resolved = resolve(reportPath);
  await mkdir(dirname(resolved), { recursive: true });
  await writeFile(resolved, `${JSON.stringify(report, null, 2)}\n`, "utf8");
  if (report.problems.length > 0) {
    throw new Error(`${label} verification failed with ${report.problems.length} problem(s):\n- ${report.problems.join("\n- ")}`);
  }
  return report;
}

async function verifyAppBundle(
  ctx: SignedCtx,
  appPath: string,
  label: string,
): Promise<{ readonly spctlOk: boolean; readonly staplerOk: boolean; readonly bundledKeySha256: string | null }> {
  await verifyTeamCodeSign(ctx, appPath, true, label);
  const staplerOk = await runSignedCheck(ctx, "xcrun", ["stapler", "validate", appPath], `${label}: stapler validate`);
  const spctlOk = await runSignedCheck(
    ctx, "spctl", ["-a", "-t", "exec", "-vv", appPath], `${label}: spctl exec (Notarized Developer ID)`,
    (out) => (/\baccepted\b/iu.test(out) && /Notarized Developer ID/iu.test(out) ? null : `spctl did not report accepted Notarized Developer ID (${out})`),
  );

  const infoRes = await readXmlDict(ctx.runner, "plutil", ["-convert", "xml1", "-o", "-", join(appPath, "Contents", "Info.plist")]);
  if (!infoRes.ok) ctx.problems.push(`${label}: Info.plist error: ${infoRes.error}`);
  else {
    const issues = checkInfoPlistProblems(infoRes.dict, { version: ctx.version, sha: ctx.sha, bundleId: rt.expectedDesktopBundleId(ctx.channel) });
    if (issues.length === 0) ctx.checks.push(`${label}: Info.plist metadata and bundle ID`);
    else for (const issue of issues) ctx.problems.push(`${label}: Info.plist: ${issue}`);
  }
  const { checkMacDesktopFuses } = await import("./desktop-fuses.ts"); // fuses 7/7 in every framework slice; signed: codesign-verified bytes
  await checkMacDesktopFuses({ appPath, infoPlist: infoRes.ok ? infoRes.dict : null, label, problems: ctx.problems, checks: ctx.checks, signing: { requireSigned: ctx.requireSigning, team: ctx.team, runner: ctx.runner } });

  const entRes = await readXmlDict(ctx.runner, "codesign", ["-d", "--entitlements", "-", "--xml", appPath]);
  if (!entRes.ok) {
    if (ctx.requireSigning) ctx.problems.push(`${label}: entitlements error: ${entRes.error}`);
    else ctx.checks.push(`unsigned/unverified: ${label}: entitlements`);
  } else {
    const issues = checkEntitlementsProblems(entRes.dict);
    if (issues.length === 0) ctx.checks.push(`${label}: entitlements`);
    else if (ctx.requireSigning) for (const issue of issues) ctx.problems.push(`${label}: entitlements: ${issue}`);
    else ctx.checks.push(`unsigned/unverified: ${label}: entitlements`);
  }

  await verifyNestedEntitlements(ctx, appPath, infoRes.ok ? infoRes.dict : null, label);

  const resBinDir = join(appPath, "Contents", "Resources", "bin");
  try {
    const binFiles = (await readdir(resBinDir, { withFileTypes: true })).filter((e) => e.isFile() && !e.isSymbolicLink());
    const binNames = new Set(binFiles.map((e) => e.name));
    if (binFiles.length === 0) ctx.problems.push(`${label}: Contents/Resources/bin contains no binaries`);
    // Every file here is codesign-verified and Mach-O arm64 checked below, the Pen 2 nodes (goat2-pen, goat2-pen-rust)
    // and the sandbox launcher included.
    for (const reqBin of [...rt.GOAT2_CLI_BINARIES, "hc", ...rt.GOAT2_PEN_BINARIES, rt.GOAT2_SANDBOX_BINARY]) {
      if (!binNames.has(reqBin)) ctx.problems.push(`${label}: missing required binary Contents/Resources/bin/${reqBin}`);
    }
    for (const entry of binFiles) {
      const binPath = join(resBinDir, entry.name);
      await verifyTeamCodeSign(ctx, binPath, false, `${label}: Contents/Resources/bin/${entry.name}`);
      const machRes = await inspectMachOArch(binPath);
      if (!machRes.ok) ctx.problems.push(`${label}: Contents/Resources/bin/${entry.name}: ${machRes.error}`);
      else ctx.checks.push(`${label}: Contents/Resources/bin/${entry.name} Mach-O arm64 (${machRes.format})`);
    }
  } catch { ctx.problems.push(`${label}: missing Contents/Resources/bin directory`); }

  const helpersDir = join(appPath, "Contents", "Helpers");
  try {
    const expectedHelperId = rt.expectedCuHelperBundleId(ctx.channel);
    for (const helper of await readdir(helpersDir, { withFileTypes: true })) {
      if (!helper.isDirectory() || helper.isSymbolicLink() || !helper.name.endsWith(".app")) continue;
      const helperPath = join(helpersDir, helper.name);
      const helperLabel = `${label}: Contents/Helpers/${helper.name}`;
      await verifyTeamCodeSign(ctx, helperPath, true, helperLabel);
      const hInfo = await readXmlDict(ctx.runner, "plutil", ["-convert", "xml1", "-o", "-", join(helperPath, "Contents", "Info.plist")]);
      if (!hInfo.ok) ctx.problems.push(`${helperLabel}: Info.plist error: ${hInfo.error}`);
      else if (hInfo.dict["CFBundleIdentifier"] !== expectedHelperId) {
        ctx.problems.push(`${helperLabel}: CFBundleIdentifier mismatch (expected ${expectedHelperId}, got ${String(hInfo.dict["CFBundleIdentifier"])})`);
      } else ctx.checks.push(`${helperLabel}: CFBundleIdentifier`);
    }
  } catch { /* Helpers directory may be absent in minimal fixtures. */ }
  await verifyHostLauncherBundle(ctx, appPath, label);

  let bundledKeySha256: string | null = null;
  try {
    const keyRes = await readBundledPublicKeySha256(join(appPath, "Contents", "Resources", "release-public-key.pem"));
    if (keyRes.present) {
      bundledKeySha256 = keyRes.sha256;
      ctx.checks.push(`${label}: Contents/Resources/release-public-key.pem valid`);
    }
  } catch (error) {
    ctx.problems.push(`${label}: invalid Contents/Resources/release-public-key.pem: ${error instanceof Error ? error.message : String(error)}`);
  }

  const dsyms = await rt.findDsymEntries(appPath);
  if (dsyms.length > 0) ctx.problems.push(`${label}: contains forbidden .dSYM entries: ${dsyms.join(", ")}`);
  else ctx.checks.push(`${label}: zero .dSYM`);
  const appleDoubles = await findAppleDoubleEntries(appPath);
  if (appleDoubles.length > 0) ctx.problems.push(`${label}: contains forbidden AppleDouble ._ entries: ${appleDoubles.join(", ")}`);
  else ctx.checks.push(`${label}: zero AppleDouble ._`);
  await (await import("../../apps/desktop/scripts/prepare-compile-cache.ts")).checkPreparedCompileCache({ platform: "darwin", arch: "arm64", appPath, version: ctx.version, shortSha: rt.shortShaOf(ctx.sha), label, problems: ctx.problems, checks: ctx.checks });
  await auditMacTreeMachOFloors({ rootDir: appPath, label, problems: ctx.problems, checks: ctx.checks });
  return { spctlOk, staplerOk, bundledKeySha256 };
}

async function verifyHostMetadataAndSmoke(params: {
  readonly rootDir: string; readonly archiveLabel: string; readonly platform: string; readonly arch: string;
  readonly version: string; readonly channel: ReleaseChannel; readonly sha: string; readonly binaries: readonly string[];
  readonly expectHostVersion?: string; readonly runSmoke: boolean; readonly skipSmokeReason?: string;
  readonly runner: CommandRunner; readonly problems: string[]; readonly checks: string[];
}): Promise<void> {
  const { rootDir, archiveLabel, problems, checks } = params;
  for (const legal of ["LICENSE", "NOTICE"] as const) await checkRegularFile(join(rootDir, legal), archiveLabel, legal, problems);
  if (params.runSmoke) {
    const cliExe = params.platform === "windows" ? "goat2.exe" : "goat2";
    const hostExe = params.platform === "windows" ? "goat2-host.exe" : "goat2-host";
    const cliHelp = await params.runner(join(rootDir, cliExe), ["--help"]);
    if (cliHelp.exitCode !== 0) problems.push(`${archiveLabel}: ${cliExe} --help failed (exit ${cliHelp.exitCode})`);
    else checks.push(`${archiveLabel}: ${cliExe} --help`);
    const cliVer = await params.runner(join(rootDir, cliExe), ["--version"]);
    if (cliVer.exitCode !== 0) problems.push(`${archiveLabel}: ${cliExe} --version failed (exit ${cliVer.exitCode})`);
    else checks.push(`${archiveLabel}: ${cliExe} --version`);
    const hostVer = await params.runner(join(rootDir, hostExe), ["version"]);
    if (hostVer.exitCode !== 0) problems.push(`${archiveLabel}: ${hostExe} version failed (exit ${hostVer.exitCode})`);
    else if (params.expectHostVersion !== undefined) {
      const verErr = validateHostVersionStdout(hostVer.stdout, params.expectHostVersion);
      if (verErr !== null) problems.push(`${archiveLabel}: ${verErr}`);
      else checks.push(`${archiveLabel}: ${hostExe} version (${params.expectHostVersion})`);
    } else checks.push(`${archiveLabel}: ${hostExe} version`);
  } else if (params.skipSmokeReason) problems.push(`${archiveLabel}: ${params.skipSmokeReason}`);

  const before = problems.length;
  try {
    const parsed: unknown = JSON.parse(await readFile(join(rootDir, "runtime-manifest.json"), "utf8"));
    if (!isPlainObject(parsed)) { problems.push(`${archiveLabel}: runtime-manifest.json is not an object`); return; }
    const bins = parsed["binaries"];
    const hasAll = Array.isArray(bins) && params.binaries.every((n) => bins.includes(n)) && bins.length === params.binaries.length;
    if (parsed["schemaVersion"] !== 1) problems.push(`${archiveLabel}: runtime-manifest.json schemaVersion !== 1`);
    if (parsed["version"] !== params.version) problems.push(`${archiveLabel}: runtime-manifest.json version mismatch`);
    if (parsed["channel"] !== params.channel) problems.push(`${archiveLabel}: runtime-manifest.json channel mismatch`);
    if (parsed["commit"] !== params.sha) problems.push(`${archiveLabel}: runtime-manifest.json commit mismatch`);
    if (parsed["platform"] !== params.platform || parsed["arch"] !== params.arch) problems.push(`${archiveLabel}: runtime-manifest.json platform/arch mismatch`);
    if (!hasAll) problems.push(`${archiveLabel}: runtime-manifest.json binaries mismatch`);
    if (problems.length === before) checks.push(`${archiveLabel}: runtime-manifest.json`);
  } catch (error) {
    problems.push(`${archiveLabel}: failed to read/parse runtime-manifest.json: ${error instanceof Error ? error.message : String(error)}`);
  }
}

async function resolveExpectedPublicKeySha256(expectPublicKeyFile?: string): Promise<string | undefined> {
  if (expectPublicKeyFile === undefined) return undefined;
  const res = await readBundledPublicKeySha256(resolve(expectPublicKeyFile));
  if (!res.present) throw new Error(`Missing --expect-public-key-file: ${expectPublicKeyFile}`);
  return res.sha256;
}

export interface VerifyMacOptions {
  readonly dir: string;
  readonly version: string;
  readonly channel: ReleaseChannel;
  readonly stage?: "rc" | "stable";
  readonly sha: string;
  readonly team: string;
  readonly requireSigning: boolean;
  readonly reportPath: string;
  readonly expectPublicKeyFile?: string;
  readonly expectHostVersion?: string;
}

export async function verifyMacArtifacts(
  options: VerifyMacOptions,
  runner: CommandRunner = rt.defaultCommandRunner,
): Promise<MacVerifyReport> {
  const version = rt.validateVersionForChannel(options.version, options.channel);
  const sha = rt.validateFullSha(options.sha);
  const shortSha = rt.shortShaOf(sha);
  const team = options.requireSigning ? rt.validateAppleTeamId(options.team) : options.team;
  const expectedPubSha256 = await resolveExpectedPublicKeySha256(options.expectPublicKeyFile);

  const dir = resolve(options.dir);
  const dmgName = rt.macDmgFileName(options.channel, version, shortSha);
  const zipName = rt.macZipFileName(options.channel, version, shortSha);
  const cliStem = rt.cliArchiveStem("darwin", "arm64");
  const cliName = rt.cliArchiveFileName("darwin", "arm64");

  const problems: string[] = [];
  const checks: string[] = [];
  const ctx: SignedCtx = { channel: options.channel, version, sha, team, requireSigning: options.requireSigning, runner, problems, checks };
  const { inputs, present } = await collectExpectedArtifacts(dir, [dmgName, zipName, cliName], problems, checks);

  let dmgSpctlOk = false;
  let dmgAppSpctlOk = false;
  let zipAppSpctlOk = false;
  let dmgStaplerOk = false;
  let dmgAppStaplerOk = false;
  let zipAppStaplerOk = false;
  let dmgAppInspected = false;
  let zipAppInspected = false;
  let dmgKeySha: string | null = null;
  let zipKeySha: string | null = null;

  if (present.has(dmgName)) {
    const dmgPath = join(dir, dmgName);
    await verifyTeamCodeSign(ctx, dmgPath, false, dmgName);
    dmgStaplerOk = await runSignedCheck(ctx, "xcrun", ["stapler", "validate", dmgPath], `${dmgName}: stapler`);
    dmgSpctlOk = await runSignedCheck(ctx, "spctl", ["-a", "-t", "open", "--context", "context:primary-signature", "-v", dmgPath], `${dmgName}: spctl`);

    const tempMount = await mkdtemp(join(tmpdir(), "goat2-verify-dmg-"));
    const mountPoint = join(tempMount, "mnt");
    await mkdir(mountPoint, { recursive: true });
    let attached = false;
    try {
      const attach = await runner("hdiutil", ["attach", "-nobrowse", "-readonly", "-mountpoint", mountPoint, dmgPath]);
      if (attach.exitCode !== 0) problems.push(`${dmgName}: hdiutil attach failed: ${(attach.stderr || attach.stdout).trim()}`);
      else {
        attached = true;
        checks.push(`${dmgName}: hdiutil attach`);
        const apps = (await readdir(mountPoint, { withFileTypes: true })).filter((e) => e.isDirectory() && !e.isSymbolicLink() && e.name.endsWith(".app"));
        if (apps.length !== 1) problems.push(`${dmgName}: expected exactly 1 .app bundle in DMG, found ${apps.length}`);
        else {
          const appName = apps[0]?.name ?? "";
          const res = await verifyAppBundle(ctx, join(mountPoint, appName), `${dmgName}: ${appName}`);
          dmgAppSpctlOk = res.spctlOk;
          dmgAppStaplerOk = res.staplerOk;
          dmgAppInspected = true;
          dmgKeySha = res.bundledKeySha256;
        }
      }
    } finally {
      if (attached) {
        const detach = await runner("hdiutil", ["detach", mountPoint]);
        if (detach.exitCode !== 0) problems.push(`${dmgName}: hdiutil detach failed: ${(detach.stderr || detach.stdout).trim()}`);
      }
      await removeTempTree(tempMount);
    }
  }

  if (present.has(zipName)) {
    const zipPath = join(dir, zipName);
    const listing = await runner("unzip", ["-Z1", zipPath]);
    let safeToExtract = false;
    if (listing.exitCode !== 0) {
      problems.push(`${zipName}: unzip -Z1 failed: ${(listing.stderr || listing.stdout).trim()}`);
    } else {
      const entries = listing.stdout.split(/\r?\n/u).map((l) => l.trim()).filter((l) => l.length > 0);
      safeToExtract = validateMacZipListingEntries(entries, zipName, problems);
      if (!problems.some((p) => p.startsWith(`${zipName}:`))) checks.push(`${zipName}: zip listing structure and zero .dSYM`);
    }

    if (safeToExtract) {
      const tempZip = await mkdtemp(join(tmpdir(), "goat2-verify-zip-"));
      try {
        const extracted = await runner("ditto", ["-x", "-k", zipPath, tempZip]);
        if (extracted.exitCode !== 0) {
          problems.push(`${zipName}: ditto -x -k failed: ${(extracted.stderr || extracted.stdout).trim()}`);
        } else {
          const escapes = await rt.findSymlinkEscapes(tempZip);
          if (escapes.length > 0) problems.push(`${zipName}: symlink escape detected: ${escapes.join(", ")}`);
          else checks.push(`${zipName}: zero symlink escapes`);
          const zipDsyms = await rt.findDsymEntries(tempZip);
          if (zipDsyms.length > 0) problems.push(`${zipName}: extracted tree contains forbidden .dSYM entries: ${zipDsyms.join(", ")}`);
          if (escapes.length === 0) {
            const apps = (await readdir(tempZip, { withFileTypes: true })).filter((e) => e.isDirectory() && !e.isSymbolicLink() && e.name.endsWith(".app"));
            if (apps.length !== 1) problems.push(`${zipName}: expected exactly 1 extracted .app bundle, found ${apps.length}`);
            else {
              const appName = apps[0]?.name ?? "";
              const res = await verifyAppBundle(ctx, join(tempZip, appName), `${zipName}: ${appName}`);
              zipAppSpctlOk = res.spctlOk;
              zipAppStaplerOk = res.staplerOk;
              zipAppInspected = true;
              zipKeySha = res.bundledKeySha256;
            }
          }
        }
      } finally {
        await removeTempTree(tempZip);
      }
    }
  }

  let bundledPublicKeySha256: string | null = null;
  if (dmgAppInspected && zipAppInspected && dmgKeySha !== zipKeySha) {
    problems.push(`bundled release-public-key.pem mismatch between DMG (${dmgKeySha ?? "absent"}) and ZIP (${zipKeySha ?? "absent"})`);
  } else {
    bundledPublicKeySha256 = dmgAppInspected ? dmgKeySha : zipAppInspected ? zipKeySha : null;
  }
  checkExpectedBundledKey(bundledPublicKeySha256, expectedPubSha256, problems, checks);

  if (present.has(cliName)) {
    const cliPath = join(dir, cliName);
    const structure = await rt.verifyTarArchiveStructure(cliPath, cliName, cliStem, runner);
    problems.push(...structure.problems);
    if (structure.ok) {
      checks.push(`${cliName}: tar entry types and paths`);
      const tempExtract = await mkdtemp(join(tmpdir(), "goat2-verify-cli-"));
      try {
        const extracted = await runner("tar", ["-xzf", cliPath, "-C", tempExtract]);
        if (extracted.exitCode !== 0) {
          problems.push(`${cliName}: tar -xzf failed: ${(extracted.stderr || extracted.stdout).trim()}`);
        } else {
          const rootDir = join(tempExtract, cliStem);
          const beforeBins = problems.length;
          for (const binaryName of [...rt.GOAT2_CLI_BINARIES, ...rt.serverPenRelPaths("darwin"), ...rt.serverSandboxRelPaths("darwin"), "hc", "node/bin/node"]) {
            const binPath = join(rootDir, binaryName);
            if (await checkRegularFile(binPath, cliName, binaryName, problems)) {
              await verifyTeamCodeSign(ctx, binPath, false, `${cliName}: ${binaryName}`);
              const machRes = await inspectMachOArch(binPath);
              if (!machRes.ok) problems.push(`${cliName}: ${binaryName}: ${machRes.error}`);
              else checks.push(`${cliName}: ${binaryName} Mach-O arm64 (${machRes.format})`);
            }
          }
          await auditMacTreeMachOFloors({
            rootDir, label: cliName,
            perPathMaxMinos: { [rt.serverNodeRelPath("darwin")]: MACOS_SERVER_NODE_MAX_MINOS_VERSION },
            problems, checks,
          });
          const cliSigFailed = problems.length > beforeBins;
          await verifyHostMetadataAndSmoke({
            rootDir, archiveLabel: cliName, platform: "darwin", arch: "arm64", version, channel: options.channel,
            sha, binaries: [...rt.GOAT2_CLI_BINARIES, ...rt.serverPenRelPaths("darwin"), ...rt.serverSandboxRelPaths("darwin")], runSmoke: !cliSigFailed,
            ...(options.expectHostVersion !== undefined ? { expectHostVersion: options.expectHostVersion } : {}),
            ...(cliSigFailed ? { skipSmokeReason: "skipped CLI smoke execution due to failed signature/arch check" } : {}),
            runner, problems, checks,
          });
          await checkServerPieces({
            rootDir, cliName, platform: "darwin", arch: "arm64", runNode: !cliSigFailed, runner, problems, checks, version,
            expectedKeys: [
              ...(bundledPublicKeySha256 !== null ? [{ sha256: bundledPublicKeySha256, source: "the desktop bundle's key" }] : []),
              ...(expectedPubSha256 !== undefined ? [{ sha256: expectedPubSha256, source: "--expect-public-key-file" }] : []),
            ],
          });
        }
      } finally {
        await removeTempTree(tempExtract);
      }
    }
  }

  return writeReportAndThrowIfFailed(
    options.reportPath,
    {
      schemaVersion: 1, mode: "mac", platform: "darwin", arch: "arm64", version, channel: options.channel,
      sha, shortSha, team, requireSigning: options.requireSigning,
      notarized: options.requireSigning && dmgSpctlOk && dmgAppSpctlOk && zipAppSpctlOk,
      stapled: options.requireSigning && dmgStaplerOk && dmgAppStaplerOk && zipAppStaplerOk,
      bundledPublicKeySha256, ok: problems.length === 0, inputs, checks, problems, verifiedAt: new Date().toISOString(),
    } satisfies MacVerifyReport,
    "Mac release",
  );
}

export interface VerifyPlatformOptions {
  readonly platform: CrossPlatform;
  readonly arch: CrossArch;
  readonly dir: string;
  readonly version: string;
  readonly channel: ReleaseChannel;
  readonly stage?: "rc" | "stable";
  readonly sha: string;
  readonly reportPath: string;
  readonly expectPublicKeyFile?: string;
  readonly expectHostVersion?: string;
  readonly stagedAppDir?: string;
  /** Only the server core archive (package-platform-release.ts --host-only, scripts/build-goat2-server-archive.sh). */
  readonly hostOnly?: boolean;
  /** Windows, opt-in: the parts a SignPath step reported signed (docs/operations/windows-signpath.md). */
  readonly authenticode?: AuthenticodeExpectation;
}

export async function verifyPlatformArtifacts(
  options: VerifyPlatformOptions,
  runner: CommandRunner = rt.defaultCommandRunner,
): Promise<PlatformVerifyReport> {
  const platform = rt.validateCrossPlatform(options.platform);
  const arch = rt.validateCrossArch(options.arch);
  const version = rt.validateVersionForChannel(options.version, options.channel);
  const sha = rt.validateFullSha(options.sha);
  const shortSha = rt.shortShaOf(sha);
  const key = rt.targetKeyFor(platform, arch);
  const expectedPubSha256 = await resolveExpectedPublicKeySha256(options.expectPublicKeyFile);

  const dir = resolve(options.dir);
  const desktopName = rt.desktopPackageFileName(options.channel, version, shortSha, platform, arch);
  const cliStem = rt.cliArchiveStem(platform, arch);
  const cliName = rt.cliArchiveFileName(platform, arch);
  const expectedBins = platform === "windows" ? rt.GOAT2_CLI_BINARIES.map((b) => `${b}.exe`) : [...rt.GOAT2_CLI_BINARIES];

  const problems: string[] = [];
  const checks: string[] = [];
  let bundledPublicKeySha256: string | null = null;
  const expectedNames = options.hostOnly === true ? [cliName] : [desktopName, cliName];
  const authenticodeScopes = options.authenticode?.scopes ?? [];
  if (authenticodeScopes.length > 0 && platform !== "windows") throw new Error("Authenticode checks apply to Windows artifacts only");
  const firstPartyExes = [...expectedBins, ...rt.serverPenRelPaths(platform)];
  const { inputs, present } = await collectExpectedArtifacts(dir, expectedNames, problems, checks);

  if (present.has(desktopName)) {
    const desktopPath = join(dir, desktopName);
    if (platform === "linux") {
      const desktopStem = desktopName.slice(0, -".tar.gz".length);
      const listRes = await runner("tar", ["-tzf", desktopPath]);
      let safeDesktopExtract = false;
      if (listRes.exitCode !== 0) {
        problems.push(`${desktopName}: tar -tzf failed: ${(listRes.stderr || listRes.stdout).trim()}`);
      } else {
        const entries = listRes.stdout.split(/\r?\n/u).filter((l) => l.length > 0);
        safeDesktopExtract = validateLinuxDesktopTarEntries(entries, desktopName, desktopStem, problems);
        problems.push(...(await tarOwnerProblems(desktopPath, desktopName, runner)));
      }
      if (safeDesktopExtract) {
        const tempDesktop = await mkdtemp(join(tmpdir(), "goat2-verify-linux-app-"));
        try {
          const ext = await runner("tar", ["-xzf", desktopPath, "-C", tempDesktop]);
          if (ext.exitCode !== 0) {
            problems.push(`${desktopName}: tar -xzf failed: ${(ext.stderr || ext.stdout).trim()}`);
          } else {
            const appRoot = join(tempDesktop, desktopStem);
            const tree = await inspectLinuxDesktopTree({
              extractRoot: tempDesktop, appRoot, label: desktopName, channel: options.channel, arch, problems, checks,
            });
            bundledPublicKeySha256 = tree.bundledPublicKeySha256;
            const exeName = options.channel === "nightly" ? "goat2-desktop-nightly" : "goat2-desktop"; // archived exe: macOS fuse policy
            const { checkDesktopFuses } = await import("./desktop-fuses.ts");
            await checkDesktopFuses({ platform: "linux", appDir: appRoot, exeName, label: desktopName, problems, checks });
            await (await import("../../apps/desktop/scripts/prepare-compile-cache.ts")).checkPreparedCompileCache({ platform: "linux", arch, appPath: appRoot, version, shortSha, label: desktopName, problems, checks });
            const desktopCuaOk = await verifyCuaDriverFiles({ binDir: join(appRoot, "resources", "bin"), label: desktopName, prefix: "resources/bin", platform: "linux", arch, problems, checks });
            if (tree.smokeReady) {
              const resBin = join(appRoot, "resources", "bin");
              const hostVer = await runner(join(resBin, "goat2-host"), ["version"]);
              if (hostVer.exitCode !== 0) problems.push(`${desktopName}: resources/bin/goat2-host version failed (exit ${hostVer.exitCode})`);
              else if (options.expectHostVersion !== undefined) {
                const verErr = validateHostVersionStdout(hostVer.stdout, options.expectHostVersion);
                if (verErr !== null) problems.push(`${desktopName}: resources/bin/goat2-host: ${verErr}`);
                else checks.push(`${desktopName}: resources/bin/goat2-host version (${options.expectHostVersion})`);
              } else checks.push(`${desktopName}: resources/bin/goat2-host version`);
              const cliHelp = await runner(join(resBin, "goat2"), ["--help"]);
              if (cliHelp.exitCode !== 0) problems.push(`${desktopName}: resources/bin/goat2 --help failed (exit ${cliHelp.exitCode})`);
              else checks.push(`${desktopName}: resources/bin/goat2 --help`);
              const hcVer = await runner(join(resBin, "hc"), ["--version"]);
              if (hcVer.exitCode !== 0) problems.push(`${desktopName}: resources/bin/hc --version failed (exit ${hcVer.exitCode})`);
              else checks.push(`${desktopName}: resources/bin/hc --version`);
              if (tree.penOk) await checkBundledPenVersion({ runner, penPath: join(resBin, rt.GOAT2_PEN_BINARY), version, label: desktopName, problems, checks });
              if (tree.penRustOk) await checkBundledPenVersion({ runner, penPath: join(resBin, rt.GOAT2_PEN_RUST_BINARY), binary: rt.GOAT2_PEN_RUST_BINARY, version, label: desktopName, problems, checks });
              if (desktopCuaOk) {
                const cuaVer = await runner(join(resBin, "cua-driver"), ["--version"]);
                if (cuaVer.exitCode !== 0) problems.push(`${desktopName}: resources/bin/cua-driver --version failed (exit ${cuaVer.exitCode})`);
                else checks.push(`${desktopName}: resources/bin/cua-driver --version`);
              }
            }
          }
        } finally {
          await removeTempTree(tempDesktop);
        }
      }
    } else {
      const nsis = await inspectNsisInstaller(desktopPath);
      if (!nsis.ok) problems.push(`${desktopName}: ${nsis.error}`);
      else checks.push(`${desktopName}: NSIS PE installer (${nsis.machine}, ${nsis.size} bytes)`);
      await checkAuthenticodeScope({ expected: options.authenticode, scope: "installer", label: desktopName, files: [desktopPath], runner, problems, checks });
      if (options.stagedAppDir !== undefined) {
        const stagedAppDir = resolve(options.stagedAppDir);
        bundledPublicKeySha256 = await inspectWindowsStagedAppDir({
          stagedAppDir, channel: options.channel, arch, problems, checks,
        });
        const exeName = `${options.channel === "nightly" ? "GOAT 2 (Nightly)" : "GOAT 2"}.exe`; // installed exe: fuses + integrity; reported signed: read post-sign
        const { checkDesktopFuses } = await import("./desktop-fuses.ts");
        await checkDesktopFuses({ platform: "windows", appDir: stagedAppDir, exeName, label: `${desktopName} installed ${exeName}`, problems, checks, signing: { requireSigned: authenticodeScopes.includes("desktop-exe"), ...(options.authenticode !== undefined ? { trust: options.authenticode.trust } : {}), runner } });
        await (await import("../../apps/desktop/scripts/prepare-compile-cache.ts")).checkPreparedCompileCache({ platform: "win32", arch, appPath: stagedAppDir, version, shortSha, label: `${desktopName} installed`, problems, checks });
        await verifyCuaDriverFiles({ binDir: join(stagedAppDir, "resources", "bin"), label: "staged-app-dir", prefix: "resources/bin", platform: "windows", arch, problems, checks });
        const installedLabel = `${desktopName} installed`;
        await checkAuthenticodeScope({ expected: options.authenticode, scope: "desktop-exe", label: installedLabel, files: [join(stagedAppDir, exeName)], runner, problems, checks });
        await checkAuthenticodeScope({
          expected: options.authenticode, scope: "cli", label: installedLabel, runner, problems, checks,
          files: firstPartyExes.map((name) => join(stagedAppDir, "resources", "bin", name)),
        });
      } else if (authenticodeScopes.includes("desktop-exe")) {
        problems.push(`${desktopName}: the desktop-exe Authenticode check needs --staged-app-dir (the installed app)`);
      }
    }
  }

  checkExpectedBundledKey(bundledPublicKeySha256, expectedPubSha256, problems, checks);

  if (present.has(cliName)) {
    const cliPath = join(dir, cliName);
    let safeToExtract = false;
    let validatedByNodeZip = false;
    if (platform === "linux") {
      const structure = await rt.verifyTarArchiveStructure(cliPath, cliName, cliStem, runner);
      problems.push(...structure.problems, ...(await tarOwnerProblems(cliPath, cliName, runner)));
      safeToExtract = structure.ok;
      if (structure.ok) checks.push(`${cliName}: tar entry types and paths`);
    } else {
      const zipInspect = await inspectWindowsZip({ cliPath, cliName, cliStem, runner, problems, checks });
      safeToExtract = zipInspect.safeToExtract;
      validatedByNodeZip = zipInspect.validatedByNode;
    }

    if (safeToExtract) {
      const tempExtract = await mkdtemp(join(tmpdir(), `goat2-verify-${platform}-`));
      try {
        let extractOk = false;
        if (platform === "linux") {
          const extractRes = await runner("tar", ["-xzf", cliPath, "-C", tempExtract]);
          if (extractRes.exitCode !== 0) {
            problems.push(`${cliName}: extraction failed: ${(extractRes.stderr || extractRes.stdout).trim()}`);
          } else {
            extractOk = true;
          }
        } else {
          extractOk = await extractWindowsZip({
            cliPath, cliName, cliStem, tempExtract, validatedByNode: validatedByNodeZip, runner, problems, checks,
          });
        }
        if (extractOk) {
          const escapes = await rt.findSymlinkEscapes(tempExtract);
          if (escapes.length > 0) problems.push(`${cliName}: symlink escape detected: ${escapes.join(", ")}`);
          const dsyms = await rt.findDsymEntries(tempExtract);
          if (dsyms.length > 0) problems.push(`${cliName}: contains forbidden .dSYM entries: ${dsyms.join(", ")}`);
          const rootDir = join(tempExtract, cliStem);
          const binsOk = await inspectHostBinariesArch({
            rootDir, cliName, platform, arch, binaries: expectedBins, problems, checks,
          });
          await verifyHostMetadataAndSmoke({
            rootDir, archiveLabel: cliName, platform, arch, version, channel: options.channel,
            sha, binaries: [...expectedBins, ...rt.serverPenRelPaths(platform), ...rt.serverSandboxRelPaths(platform)], runSmoke: binsOk && escapes.length === 0, runner, problems, checks,
            ...(options.expectHostVersion !== undefined ? { expectHostVersion: options.expectHostVersion } : {}),
          });
          await checkServerPieces({
            rootDir, cliName, platform, arch, runNode: escapes.length === 0, runner, problems, checks, version,
            expectedKeys: [
              ...(bundledPublicKeySha256 !== null ? [{ sha256: bundledPublicKeySha256, source: "the desktop bundle's key" }] : []),
              ...(expectedPubSha256 !== undefined ? [{ sha256: expectedPubSha256, source: "--expect-public-key-file" }] : []),
            ],
          });
          await verifyCuaDriverFiles({ binDir: rootDir, label: cliName, prefix: "", platform, arch, problems, checks });
          await checkAuthenticodeScope({
            expected: options.authenticode, scope: "cli", label: cliName, runner, problems, checks,
            files: firstPartyExes.map((name) => join(rootDir, name)),
          });
          if (platform === "linux") {
            await auditLinuxTreeElfFloors({ rootDir, label: cliName, arch, problems, checks });
          }
        }
      } finally {
        await removeTempTree(tempExtract);
      }
    }
  }

  return writeReportAndThrowIfFailed(
    options.reportPath,
    {
      schemaVersion: 1, mode: "platform", key, platform, arch, version, channel: options.channel,
      sha, shortSha, bundledPublicKeySha256, ok: problems.length === 0, inputs, checks, problems,
      verifiedAt: new Date().toISOString(),
    } satisfies PlatformVerifyReport,
    key,
  );
}

export interface AssembleReleaseOptions {
  readonly dir: string;
  readonly reportsDir: string;
  readonly version: string;
  readonly channel: ReleaseChannel;
  readonly stage?: "rc" | "stable";
  readonly sha: string;
  readonly tag: string;
  readonly repo: string;
  readonly signingKeyEnv?: string;
  readonly publicKeyFile?: string;
  readonly requireFeedSignature?: boolean;
  /** The committed ML-DSA-65 release public key, when the commit has one (mldsa65.ts resolveMldsa65Signing). */
  readonly mldsa65PublicKeyFile?: string;
  /** Verified files of earlier releases, one folder per tag (fetch-prior-releases.ts), to build delta patches from. */
  readonly deltaBaseDir?: string;
  readonly promotedFromTag?: string;
  readonly allowPartialPlatforms?: boolean;
  readonly builtAt?: string;
  readonly minOsByPlatform?: Readonly<Record<string, string>>;
  readonly env?: Readonly<Record<string, string | undefined>>;
}

export interface AssembleReleaseResult {
  readonly manifestPath: string;
  readonly feedPath: string;
  readonly hostFeedPath: string;
  readonly latestPath: string;
  readonly sha256SumsPath: string;
  readonly sha256SumsSigPath?: string;
  readonly sha256SumsMldsa65SigPath?: string;
  readonly signedFeed: boolean;
  readonly manifest: ReleaseManifest;
  readonly feed: SignableDesktopFeedManifest;
  readonly hostFeed: HostReleaseFeed;
}

export async function assembleReleaseArtifacts(options: AssembleReleaseOptions): Promise<AssembleReleaseResult> {
  const version = rt.validateVersionForChannel(options.version, options.channel);
  const sha = rt.validateFullSha(options.sha);
  const shortSha = rt.shortShaOf(sha);
  const parsedTag = rt.parseReleaseTag(options.tag);
  if (parsedTag.version !== version || parsedTag.channel !== options.channel) {
    throw new Error(`Tag ${options.tag} (${parsedTag.channel} ${parsedTag.version}) does not match --channel ${options.channel} --version ${version}.`);
  }
  if (!REPO_SLUG_RE.test(options.repo)) throw new Error(`Invalid repository slug: ${JSON.stringify(options.repo)}`);

  let promotedFromTag: string | undefined;
  let promotedFromVersion: string | undefined;
  if (options.promotedFromTag !== undefined) {
    if (options.channel !== "stable") throw new Error("--promoted-from-tag is only valid when assembling a stable release.");
    const parsedPromoted = rt.parseReleaseTag(options.promotedFromTag);
    if (parsedPromoted.dryRun || parsedPromoted.channel !== "nightly") {
      throw new Error(`--promoted-from-tag must be a non-dryrun nightly tag, got: ${options.promotedFromTag}`);
    }
    promotedFromTag = parsedPromoted.tag;
    promotedFromVersion = parsedPromoted.version;
  }

  const dir = resolve(options.dir);
  const reportsDir = resolve(options.reportsDir);
  const macReportName = rt.verifyReportFileName("mac-arm64");
  const macReportPath = join(reportsDir, macReportName);
  let macRaw: string;
  try {
    macRaw = await readFile(macReportPath, "utf8");
  } catch {
    throw new Error(`Missing required verification report: ${macReportPath}`);
  }
  const macReport = parseVerifyReport<MacVerifyReport>(macRaw, macReportName, "mac");
  assertCommonReportMatch(macReport, macReportName, { version, channel: options.channel, sha, shortSha });
  if (macReport.team !== rt.GOAT2_APPLE_TEAM_ID) throw new Error(`${macReportName} team mismatch (expected ${rt.GOAT2_APPLE_TEAM_ID}, got ${macReport.team}).`);
  if (!macReport.requireSigning || !macReport.notarized || !macReport.stapled) throw new Error(`${macReportName} must prove signing, notarization, and stapling.`);

  const dmgName = rt.macDmgFileName(options.channel, version, shortSha);
  const zipName = rt.macZipFileName(options.channel, version, shortSha);
  const macCliName = rt.cliArchiveFileName("darwin", "arm64");
  const verifiedInputs: MacVerifyInput[] = [...validateReportInputsExact(macReportName, macReport.inputs, [dmgName, zipName, macCliName])];
  const desktopPub = [{ feedKey: rt.desktopFeedPlatformKey("darwin", "arm64"), fileName: dmgName }];
  const hostPub = [{ hostKey: rt.hostFeedPlatformKey("darwin", "arm64"), fileName: macCliName }];
  const loadedKeyReports: Array<{ readonly fileName: string; readonly bundledPublicKeySha256: string | null }> = [
    { fileName: macReportName, bundledPublicKeySha256: extractReportBundledKeySha(macReport, macReportName) },
  ];

  for (const target of CROSS_TARGETS) {
    const tKey = rt.targetKeyFor(target.platform, target.arch);
    const reportName = rt.verifyReportFileName(tKey);
    const reportPath = join(reportsDir, reportName);
    let raw: string | null = null;
    try {
      raw = await readFile(reportPath, "utf8");
    } catch {
      if (!options.allowPartialPlatforms) throw new Error(`Missing required verification report: ${reportPath}`);
      continue;
    }
    const platReport = parseVerifyReport<PlatformVerifyReport>(raw, reportName, "platform");
    assertCommonReportMatch(platReport, reportName, { version, channel: options.channel, sha, shortSha });
    if (platReport.key !== tKey || platReport.platform !== target.platform || platReport.arch !== target.arch) {
      throw new Error(`${reportName} platform/arch/key mismatch.`);
    }
    const desktopName = rt.desktopPackageFileName(options.channel, version, shortSha, target.platform, target.arch);
    const cliName = rt.cliArchiveFileName(target.platform, target.arch);
    verifiedInputs.push(...validateReportInputsExact(reportName, platReport.inputs, [desktopName, cliName]));
    desktopPub.push({ feedKey: rt.desktopFeedPlatformKey(target.platform, target.arch), fileName: desktopName });
    hostPub.push({ hostKey: rt.hostFeedPlatformKey(target.platform, target.arch), fileName: cliName });
    loadedKeyReports.push({ fileName: reportName, bundledPublicKeySha256: extractReportBundledKeySha(platReport, reportName) });
  }

  const digestByName = new Map<string, AssetDigest>();
  const assets: AssetDigest[] = [];
  for (const input of verifiedInputs) {
    const filePath = join(dir, input.name);
    let st;
    try {
      st = await lstat(filePath);
    } catch {
      throw new Error(`Recorded artifact missing on disk: ${input.name}`);
    }
    if (!st.isFile() || st.isSymbolicLink()) throw new Error(`Recorded artifact is not a regular file: ${input.name}`);
    const hashed = await rt.hashFile(filePath);
    if (hashed.size !== input.size || hashed.sha256 !== input.sha256) {
      throw new Error(`Artifact ${input.name} on disk does not match verification report (size/SHA-256 mismatch).`);
    }
    const digest: AssetDigest = { name: input.name, size: hashed.size, sha256: hashed.sha256, sha512: hashed.sha512 };
    assets.push(digest);
    digestByName.set(input.name, digest);
  }
  // Optional channel-safe input for future Stable promotions. Older release runs omit it and keep the normal web build
  // fallback. When present, bind it into the release manifest and the signed SHA256SUMS generated below.
  const channelSafeWebDistName = `goat2-web-dist-${shortSha}.tar.gz`;
  let webStat: Awaited<ReturnType<typeof lstat>> | undefined;
  try {
    webStat = await lstat(join(dir, channelSafeWebDistName));
  } catch (error) {
    if (typeof error !== "object" || error === null || !("code" in error) || (error as { code?: unknown }).code !== "ENOENT") throw error;
  }
  if (webStat !== undefined) {
    if (!webStat.isFile() || webStat.isSymbolicLink() || webStat.size === 0) {
      throw new Error(`Optional channel-safe web dist is not a non-empty regular file: ${channelSafeWebDistName}`);
    }
    const webHash = await rt.hashFile(join(dir, channelSafeWebDistName));
    const webDigest: AssetDigest = { name: channelSafeWebDistName, size: webHash.size, sha256: webHash.sha256, sha512: webHash.sha512 };
    assets.push(webDigest);
    digestByName.set(channelSafeWebDistName, webDigest);
  }
  assets.sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));

  const env = options.env ?? process.env;
  const signingKeyEnv = options.signingKeyEnv ?? rt.DEFAULT_ED25519_SIGNING_KEY_ENV;
  const rawPrivateKey = env[signingKeyEnv]?.trim();
  const hasPrivateKey = rawPrivateKey !== undefined && rawPrivateKey.length > 0;
  if (!hasPrivateKey && (options.requireFeedSignature || options.publicKeyFile !== undefined)) {
    throw new Error(
      `Missing Ed25519 signing private key in environment variable ${signingKeyEnv} (required by ${options.requireFeedSignature ? "--require-feed-signature" : "--public-key-file"}).`,
    );
  }
  let derivedPubPem: string | undefined;
  let derivedPubSha256: string | undefined;
  let bundledPubPem: string | undefined;
  if (hasPrivateKey) {
    derivedPubPem = rt.deriveEd25519PublicKeyPem(rawPrivateKey);
    derivedPubSha256 = publicKeyPemSha256(derivedPubPem);
    if (options.publicKeyFile !== undefined) {
      let rawPub: string;
      try {
        rawPub = await readFile(resolve(options.publicKeyFile), "utf8");
      } catch {
        throw new Error(`Unable to read --public-key-file: ${options.publicKeyFile}`);
      }
      bundledPubPem = rt.normalizeEd25519PublicKeyPem(rawPub);
      if (bundledPubPem !== derivedPubPem) throw new Error("Ed25519 signing private key does not match bundled --public-key-file.");
    }
  }
  verifyBundledKeysMatchSigningPolicy({
    loadedKeyReports,
    requireFeedSignature: Boolean(options.requireFeedSignature),
    derivedPubSha256,
    signingKeyEnv,
  });

  // ML-DSA-65 (R4-PQ-1): settled before anything is written, so a misconfigured release stops here.
  const mldsaSigning = await resolveMldsa65Signing({ publicKeyFile: options.mldsa65PublicKeyFile, env, channel: options.channel, production: Boolean(options.requireFeedSignature) });
  const builtAt = options.builtAt ?? new Date().toISOString();
  const releaseName = rt.formatReleaseName(options.channel, version, sha);
  const manifest: ReleaseManifest = {
    schemaVersion: 1, version, channel: options.channel, tag: options.tag, commit: sha, shortSha, releaseName, builtAt,
    ...(promotedFromTag !== undefined ? { promotedFromTag } : {}),
    ...(promotedFromVersion !== undefined ? { promotedFromVersion } : {}),
    desktop: { teamId: rt.GOAT2_APPLE_TEAM_ID, notarized: true, stapled: true }, assets,
  };
  const manifestPath = join(dir, rt.releaseManifestFileName(options.channel, version, shortSha));
  await writeFile(manifestPath, `${JSON.stringify(manifest, null, 2)}\n`, "utf8");

  const dlBase = `https://github.com/${options.repo}/releases/download/${encodeURIComponent(options.tag)}`;
  const platforms: Record<string, UpdateFeedArtifact> = {};
  for (const entry of desktopPub) {
    const digest = digestByName.get(entry.fileName);
    if (digest === undefined) throw new Error(`Missing digest for desktop artifact ${entry.fileName}`);
    let signature: string | undefined;
    if (hasPrivateKey && derivedPubPem !== undefined) {
      const payload = await readFile(join(dir, entry.fileName));
      signature = rt.signEd25519Base64(payload, rawPrivateKey);
      if (!rt.verifyEd25519Base64(payload, signature, derivedPubPem)) throw new Error(`Ed25519 signature self-verification failed for ${entry.fileName}.`);
      if (bundledPubPem !== undefined && !rt.verifyEd25519Base64(payload, signature, bundledPubPem)) {
        throw new Error(`Ed25519 signature verification against bundled public key failed for ${entry.fileName}.`);
      }
    }
    const platformMinOs = options.minOsByPlatform?.[entry.feedKey];
    platforms[entry.feedKey] = {
      url: `${dlBase}/${encodeURIComponent(entry.fileName)}`, sha256: digest.sha256, sha512: digest.sha512,
      size: digest.size, fileName: entry.fileName,
      ...(signature !== undefined ? { signature, signatureAlgorithm: "ed25519" as const } : {}),
      ...(platformMinOs !== undefined ? { minOs: validateDesktopFeedMinOs(platformMinOs) } : {}),
    };
  }
  if (options.stage !== undefined && options.stage !== "stable" && options.stage !== "rc") throw new Error(`Invalid assemble --stage: ${String(options.stage)}`);
  if (options.stage === "rc" && options.channel !== "stable") throw new Error("assemble --stage rc is only valid with --channel stable.");
  const feedChannel = options.channel === "stable" && options.stage === "rc" ? "rc" : rt.feedChannelForReleaseChannel(options.channel);
  const unsignedFeed: SignableDesktopFeedManifest = {
    version, releaseDate: builtAt, releaseName, releaseNotes: `${releaseName} (${options.tag})`, platforms,
    channel: feedChannel, serial: desktopFeedSerial(builtAt), expiresAt: desktopFeedExpiresAt(builtAt), ...desktopFeedRollout(builtAt, env["GOAT2_DESKTOP_ROLLOUT_HOURS"]),
  };
  // Packaged Desktop builds take only a signed feed (issue #4762): every field is signed, expiry and channel included.
  const feed = hasPrivateKey && derivedPubPem !== undefined
    ? signDesktopFeed(unsignedFeed, rawPrivateKey, bundledPubPem !== undefined ? [derivedPubPem, bundledPubPem] : [derivedPubPem])
    : unsignedFeed;
  const feedPath = join(dir, rt.feedFileName(options.channel));
  await writeFile(feedPath, `${JSON.stringify(feed, null, 2)}\n`, "utf8");

  const archives: Record<string, HostReleaseFeedArchive> = {};
  for (const entry of hostPub) {
    const digest = digestByName.get(entry.fileName);
    if (digest === undefined) throw new Error(`Missing digest for host archive ${entry.fileName}`);
    archives[entry.hostKey] = { fileName: entry.fileName, url: `${dlBase}/${encodeURIComponent(entry.fileName)}`, sha256: digest.sha256, size: digest.size };
  }
  const hostFeed: HostReleaseFeed = { schemaVersion: 1, tag: options.tag, version, channel: options.channel, commit: sha, shortSha, sha256sumsUrl: `${dlBase}/SHA256SUMS`, archives };
  const hostFeedPath = join(dir, rt.hostFeedFileName(options.channel));
  await writeFile(hostFeedPath, `${JSON.stringify(hostFeed, null, 2)}\n`, "utf8");

  const latestPath = join(dir, "latest");
  await writeFile(latestPath, `${options.tag}\n`, "utf8");

  if (options.deltaBaseDir !== undefined && derivedPubPem !== undefined && rawPrivateKey !== undefined) {
    await writeReleaseDeltas({ dir, baseDir: resolve(options.deltaBaseDir), channel: options.channel, version, shortSha, releaseTag: parsedTag.releaseTag, downloadBase: dlBase, builtAt, ed25519PrivateKeyPem: rawPrivateKey, ed25519PublicKeysPem: bundledPubPem !== undefined ? [derivedPubPem, bundledPubPem] : [derivedPubPem], mldsa65: mldsaSigning });
  }
  const { sha256SumsPath, sha256SumsContent } = await writeReleaseChecksums(dir, derivedPubPem);

  const sha256SumsSigPath = join(dir, "SHA256SUMS.sig");
  if (hasPrivateKey && derivedPubPem !== undefined) {
    const sumsBytes = Buffer.from(sha256SumsContent, "utf8");
    const sigBase64 = rt.signEd25519Base64(sumsBytes, rawPrivateKey);
    await writeFile(sha256SumsSigPath, `${sigBase64}\n`, "utf8");
    const sigReadBack = (await readFile(sha256SumsSigPath, "utf8")).trim();
    if (!rt.verifyEd25519Base64(sumsBytes, sigReadBack, derivedPubPem)) throw new Error("Ed25519 signature self-verification failed for SHA256SUMS.sig.");
    if (bundledPubPem !== undefined && !rt.verifyEd25519Base64(sumsBytes, sigReadBack, bundledPubPem)) throw new Error("Ed25519 signature verification against bundled public key failed for SHA256SUMS.sig.");
  } else { await rm(sha256SumsSigPath, { force: true }); }
  const sha256SumsMldsa65SigPath = await writeMldsa65SumsSignature(dir, sha256SumsContent, mldsaSigning);

  return {
    manifestPath, feedPath, hostFeedPath, latestPath, sha256SumsPath,
    ...(hasPrivateKey ? { sha256SumsSigPath } : {}),
    ...(sha256SumsMldsa65SigPath !== undefined ? { sha256SumsMldsa65SigPath } : {}),
    signedFeed: hasPrivateKey, manifest, feed, hostFeed,
  };
}

export type ParsedVerifyCommand =
  | { readonly subcommand: "mac"; readonly options: VerifyMacOptions }
  | { readonly subcommand: "platform"; readonly options: VerifyPlatformOptions }
  | { readonly subcommand: "assemble"; readonly options: AssembleReleaseOptions };

function readRequiredArg(argv: readonly string[], index: number, flag: string): string {
  const value = argv[index];
  if (value === undefined || value.startsWith("--")) throw new Error(`${flag} requires a value.`);
  return value;
}

export function parseVerifyArgs(argv: readonly string[]): ParsedVerifyCommand {
  const subcommand = argv[0];
  if (subcommand !== "mac" && subcommand !== "platform" && subcommand !== "assemble") {
    throw new Error(`Expected subcommand 'mac', 'platform', or 'assemble', got: ${String(subcommand ?? "")}`);
  }
  const values: Record<string, string> = {};
  const flags = new Set<string>();
  const valueFlags = new Set([
    "--dir", "--reports", "--version", "--channel", "--sha", "--team", "--platform", "--arch",
    "--report", "--tag", "--repo", "--signing-key-env", "--public-key-file", "--promoted-from-tag",
    "--expect-public-key-file", "--expect-host-version", "--staged-app-dir", "--mldsa65-public-key-file",
    "--expect-authenticode", "--authenticode-scopes", "--stage", "--delta-base-dir",
  ]);
  const boolFlags = new Set(["--require-signing", "--require-feed-signature", "--allow-partial-platforms", "--host-only"]);
  for (let i = 1; i < argv.length; i += 1) {
    const arg = argv[i] ?? "";
    if (valueFlags.has(arg)) values[arg] = readRequiredArg(argv, ++i, arg);
    else if (boolFlags.has(arg)) flags.add(arg);
    else throw new Error(`Unknown option: ${arg}`);
  }

  const req = (flag: string): string => { const val = values[flag]; if (!val) throw new Error(`Missing required flag: ${flag}`); return val; };
  const dir = req("--dir");
  const version = req("--version");
  const rawCh = req("--channel");
  if (rawCh !== "nightly" && rawCh !== "stable") throw new Error(`--channel must be nightly or stable, got: ${rawCh}`);
  const channel: ReleaseChannel = rawCh;
  const sha = req("--sha");

  const expectPublicKeyFile = values["--expect-public-key-file"];
  const expectHostVersion = values["--expect-host-version"];
  if (subcommand === "mac") {
    return {
      subcommand: "mac",
      options: {
        dir, version, channel, sha, team: values["--team"] ?? rt.GOAT2_APPLE_TEAM_ID,
        requireSigning: flags.has("--require-signing"), reportPath: req("--report"),
        ...(expectPublicKeyFile !== undefined ? { expectPublicKeyFile } : {}),
        ...(expectHostVersion !== undefined ? { expectHostVersion } : {}),
      },
    };
  }
  if (subcommand === "platform") {
    const stagedAppDir = values["--staged-app-dir"];
    const rawTrust = values["--expect-authenticode"];
    const rawScopes = values["--authenticode-scopes"];
    if ((rawTrust === undefined) !== (rawScopes === undefined)) {
      throw new Error("--expect-authenticode and --authenticode-scopes go together");
    }
    const scopes = rawScopes === undefined ? [] : parseAuthenticodeScopes(rawScopes);
    return {
      subcommand: "platform",
      options: {
        platform: rt.validateCrossPlatform(req("--platform")), arch: rt.validateCrossArch(req("--arch")),
        dir, version, channel, sha, reportPath: req("--report"),
        ...(expectPublicKeyFile !== undefined ? { expectPublicKeyFile } : {}),
        ...(expectHostVersion !== undefined ? { expectHostVersion } : {}),
        ...(stagedAppDir !== undefined ? { stagedAppDir } : {}),
        ...(flags.has("--host-only") ? { hostOnly: true } : {}),
        ...(rawTrust !== undefined && scopes.length > 0 ? { authenticode: { trust: parseTrust(rawTrust), scopes } } : {}),
      },
    };
  }
  const publicKeyFile = values["--public-key-file"];
  const promotedFromTag = values["--promoted-from-tag"];
  const rawStage = values["--stage"];
  if (rawStage !== undefined && rawStage !== "rc" && rawStage !== "stable") throw new Error(`--stage must be stable or rc, got: ${rawStage}`);
  return {
    subcommand: "assemble",
    options: {
      dir, reportsDir: req("--reports"), version, channel, sha, tag: req("--tag"),
      ...(rawStage !== undefined ? { stage: rawStage } : {}),
      repo: values["--repo"] ?? rt.GOAT2_RELEASES_REPO,
      signingKeyEnv: values["--signing-key-env"] ?? rt.DEFAULT_ED25519_SIGNING_KEY_ENV,
      ...(publicKeyFile !== undefined ? { publicKeyFile } : {}),
      ...(flags.has("--require-feed-signature") ? { requireFeedSignature: true } : {}),
      ...(values["--mldsa65-public-key-file"] !== undefined ? { mldsa65PublicKeyFile: values["--mldsa65-public-key-file"] } : {}),
      ...(values["--delta-base-dir"] !== undefined ? { deltaBaseDir: values["--delta-base-dir"] } : {}),
      ...(promotedFromTag !== undefined ? { promotedFromTag } : {}),
      ...(flags.has("--allow-partial-platforms") ? { allowPartialPlatforms: true } : {}),
    },
  };
}

if (rt.isMainModule(import.meta.url)) {
  try {
    const parsed = parseVerifyArgs(process.argv.slice(2));
    if (parsed.subcommand === "mac") {
      const report = await verifyMacArtifacts(parsed.options);
      process.stdout.write(`Verified Mac artifacts (${report.shortSha}): ${report.checks.length} checks passed.\n`);
    } else if (parsed.subcommand === "platform") {
      const report = await verifyPlatformArtifacts(parsed.options);
      process.stdout.write(`Verified ${report.key} artifacts (${report.shortSha}): ${report.checks.length} checks passed.\n`);
    } else {
      const assembled = await assembleReleaseArtifacts(parsed.options);
      process.stdout.write(
        `Assembled release (${assembled.manifest.shortSha}, signedFeed=${assembled.signedFeed}):\n` +
          `  Manifest:   ${assembled.manifestPath}\n  Feed:       ${assembled.feedPath}\n` +
          `  Host feed:  ${assembled.hostFeedPath}\n  Latest:     ${assembled.latestPath}\n  SHA256SUMS: ${assembled.sha256SumsPath}\n` +
          (assembled.sha256SumsSigPath ? `  SHA256SUMS.sig: ${assembled.sha256SumsSigPath}\n` : ""),
      );
    }
  } catch (error) {
    process.stderr.write(`verify-release-artifacts: ${error instanceof Error ? error.message : String(error)}\n`);
    process.exit(1);
  }
}
