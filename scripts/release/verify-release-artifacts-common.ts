/** Shared pure verification helpers used by the release artifact checks. */
import { lstat, mkdir, readdir, writeFile } from "node:fs/promises";
import { dirname, join, resolve } from "node:path";
import * as rt from "./release-types.ts";
import type { MacVerifyInput } from "./release-types.ts";
import {
  checkEntitlementsProblems,
  checkInfoPlistProblems,
  inspectMachOArch,
  readBundledPublicKeySha256,
} from "./verify-binary-format.ts";
import { auditMacTreeMachOFloors } from "./verify-abi-floor.ts";
import { type SignedCtx, findAppleDoubleEntries, readXmlDict, runSignedCheck, verifyHostLauncherBundle, verifyNestedEntitlements, verifyTeamCodeSign } from "./verify-mac-signing.ts";

export async function collectExpectedArtifacts(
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

export async function writeReportAndThrowIfFailed<T extends { readonly problems: readonly string[] }>(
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

export async function verifyAppBundle(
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
  const { checkMacDesktopFuses } = await import("./desktop-fuses.ts");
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
    for (const reqBin of [...rt.GOAT2_CLI_BINARIES, "hc", ...rt.GOAT2_PEN_BINARIES, rt.GOAT2_SANDBOX_BINARY, rt.GOAT2_ASIDE_ACP_BINARY]) {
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
      else if (hInfo.dict["CFBundleIdentifier"] !== expectedHelperId) ctx.problems.push(`${helperLabel}: CFBundleIdentifier mismatch (expected ${expectedHelperId}, got ${String(hInfo.dict["CFBundleIdentifier"])})`);
      else ctx.checks.push(`${helperLabel}: CFBundleIdentifier`);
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
