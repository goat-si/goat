// Code signing and Info.plist checks for the macOS release verification (verify-release-artifacts.ts).
import { lstat, readdir } from "node:fs/promises";
import { basename, join, relative, sep } from "node:path";
import { MAC_PRIVACY_MISMATCH, macPrivacyRequirement } from "./mac-privacy-identity.ts";
import * as rt from "./release-types.ts";
import type { CommandRunner, ReleaseChannel } from "./release-types.ts";
import { checkNestedEntitlementsProblems, isPlainObject } from "./verify-binary-format.ts";

export interface SignedCtx {
  readonly channel: ReleaseChannel;
  readonly version: string;
  readonly sha: string;
  readonly team: string;
  readonly requireSigning: boolean;
  readonly runner: CommandRunner;
  readonly problems: string[];
  readonly checks: string[];
}

export async function readXmlDict(
  runner: CommandRunner,
  program: string,
  args: readonly string[],
): Promise<{ readonly ok: true; readonly dict: Record<string, unknown> } | { readonly ok: false; readonly error: string }> {
  const res = await runner(program, args);
  if (res.exitCode !== 0) return { ok: false, error: (res.stderr || res.stdout).trim() || `exit ${res.exitCode}` };
  try {
    const parsed = rt.parseXmlPlist(res.stdout);
    return isPlainObject(parsed) ? { ok: true, dict: parsed } : { ok: false, error: "plist root is not a dict" };
  } catch (error) {
    return { ok: false, error: error instanceof Error ? error.message : String(error) };
  }
}

export async function runSignedCheck(ctx: SignedCtx, program: string, args: readonly string[], label: string, validateOutput?: (combined: string) => string | null): Promise<boolean> {
  const res = await ctx.runner(program, args);
  const combined = `${res.stdout}\n${res.stderr}`.trim();
  const extra = res.exitCode === 0 && validateOutput ? validateOutput(combined) : null;
  if (res.exitCode === 0 && extra === null) { ctx.checks.push(label); return true; }
  const reason = extra ?? (combined || `exit ${res.exitCode}`);
  if (ctx.requireSigning) ctx.problems.push(`${label}: ${reason}`);
  else ctx.checks.push(`unsigned/unverified: ${label}`);
  return false;
}

/** Reads the entitlements of every Mach-O file inside the app but its main executable: none may claim a main-only key. */
export async function verifyNestedEntitlements(ctx: SignedCtx, appPath: string, info: Record<string, unknown> | null, label: string): Promise<void> {
  const { listNestedMachOFiles } = await import("../verify-electron-fuses.ts");
  const mainExecutable = info?.["CFBundleExecutable"];
  const files = listNestedMachOFiles(appPath, typeof mainExecutable === "string" ? mainExecutable : undefined);
  const before = ctx.problems.length;
  for (const file of files) {
    const name = `${label}: ${relative(appPath, file)}: entitlements`;
    const res = await ctx.runner("codesign", ["-d", "--entitlements", "-", "--xml", file]);
    if (res.exitCode !== 0) {
      if (ctx.requireSigning) ctx.problems.push(`${name} error: ${(res.stderr || res.stdout).trim() || `exit ${res.exitCode}`}`);
      continue;
    }
    if (res.stdout.trim() === "") continue; // Signed without any entitlement.
    try {
      const parsed = rt.parseXmlPlist(res.stdout);
      if (!isPlainObject(parsed)) throw new Error("plist root is not a dict");
      for (const issue of checkNestedEntitlementsProblems(parsed, relative(appPath, file).replaceAll(sep, "/"))) ctx.problems.push(`${name}: ${issue}`);
    } catch (error) {
      ctx.problems.push(`${name} error: ${error instanceof Error ? error.message : String(error)}`);
    }
  }
  if (ctx.problems.length === before) ctx.checks.push(`${label}: no camera or Apple Events entitlement where it does not belong (${files.length} files)`);
}

export async function verifyTeamCodeSign(ctx: SignedCtx, targetPath: string, deep: boolean, label: string): Promise<void> {
  await runSignedCheck(ctx, "codesign", deep ? ["--verify", "--deep", "--strict", targetPath] : ["--verify", "--strict", targetPath], `${label} codesign`);
  await runSignedCheck(ctx, "codesign", ["-dvvv", targetPath], `${label} team/authority`, (out) => {
    const found = rt.parseTeamIdentifier(out);
    if (found !== ctx.team) return `expected TeamIdentifier=${ctx.team}, got ${found ?? "none"}`;
    return ctx.requireSigning && !rt.hasDeveloperIdAuthority(out) ? "missing Authority=Developer ID Application:" : null;
  });
  const requirement = macPrivacyRequirement(basename(targetPath), ctx.team);
  if (requirement !== null) {
    await runSignedCheck(ctx, "codesign", ["--verify", "--strict", `-R=${requirement}`, targetPath], `${label} identity (${MAC_PRIVACY_MISMATCH})`);
  }
}

/**
 * The app starts goat2-host through Contents/Frameworks/<App> Host.app, a background-only launcher
 * (apps/desktop/src/backend/hostLaunch.ts). Without it, headless browsers below the host show the app's icon in
 * the Dock on macOS 27, so a release must carry it: team-signed, bundle id <app id>.host, LSBackgroundOnly.
 */
export async function verifyHostLauncherBundle(ctx: SignedCtx, appPath: string, label: string): Promise<void> {
  const hostAppName = `${basename(appPath, ".app")} Host.app`;
  const hostAppPath = join(appPath, "Contents", "Frameworks", hostAppName);
  const hostLabel = `${label}: Contents/Frameworks/${hostAppName}`;
  if (!(await lstat(hostAppPath).then((s) => s.isDirectory(), () => false))) {
    ctx.problems.push(`${hostLabel}: missing (the host launcher bundle)`);
    return;
  }
  await verifyTeamCodeSign(ctx, hostAppPath, false, hostLabel);
  const expectedHostId = `${rt.expectedDesktopBundleId(ctx.channel)}.host`;
  const info = await readXmlDict(ctx.runner, "plutil", ["-convert", "xml1", "-o", "-", join(hostAppPath, "Contents", "Info.plist")]);
  if (!info.ok) ctx.problems.push(`${hostLabel}: Info.plist error: ${info.error}`);
  else if (info.dict["CFBundleIdentifier"] !== expectedHostId) {
    ctx.problems.push(`${hostLabel}: CFBundleIdentifier mismatch (expected ${expectedHostId}, got ${String(info.dict["CFBundleIdentifier"])})`);
  } else if (info.dict["LSBackgroundOnly"] !== true) ctx.problems.push(`${hostLabel}: LSBackgroundOnly is not true`);
  else ctx.checks.push(`${hostLabel}: CFBundleIdentifier and LSBackgroundOnly`);
}

/** Recursively finds any AppleDouble `._*` entries inside a macOS bundle tree. */
export async function findAppleDoubleEntries(rootDir: string, prefix = ""): Promise<string[]> {
  const found: string[] = [];
  for (const entry of await readdir(rootDir, { withFileTypes: true })) {
    const rel = prefix ? `${prefix}/${entry.name}` : entry.name;
    if (entry.name.startsWith("._")) {
      found.push(rel);
      continue;
    }
    if (entry.isDirectory() && !entry.isSymbolicLink()) {
      found.push(...(await findAppleDoubleEntries(join(rootDir, entry.name), rel)));
    }
  }
  return found.sort();
}
