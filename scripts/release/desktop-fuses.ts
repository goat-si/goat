// Electron security fuses for the Linux and Windows desktop packages: the same policy macOS applies in
// scripts/build-dev-app.sh (apps/desktop/scripts/set-electron-fuses.ts, then scripts/verify-electron-fuses.ts),
// from the one source apps/desktop/scripts/electron-fuses-config.ts. Release builds never take the
// GOAT2_DEV_INSPECT / GOAT2_ELECTRON_RUN_AS_NODE overrides: Node inspector and RunAsNode are off.
// Every bundled Node helper starts on the Node shipped in resources/node (verifyHelperRuntimes).
//
// EnableEmbeddedAsarIntegrityValidation: on Windows Electron checks resources\app.asar against the exe's
// Integrity/ElectronAsar resource, so fuseDesktopExecutable writes that resource first. Linux Electron has no ASAR
// integrity check; the fuse is set anyway so every platform ships one wire, and the audit names that exception
// (audit-electron-fuses.ts LINUX_ASAR_INTEGRITY_EXCEPTION).
//
// The wire is read by audit-electron-fuses.ts: every wire in the binary (both slices of a universal macOS framework),
// its version and length, all 7 managed fuses, and with requireSigned the code signature of the file it was read from,
// so a release check on the signed artifact is a post-sign readout.
import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { basename, join } from "node:path";
import { fileURLToPath } from "node:url";
import { applyElectronFuses } from "../../apps/desktop/scripts/set-electron-fuses.ts";
import {
  ELECTRON_FUSE_SENTINEL,
  expectedElectronFuseStates,
  FuseState,
  FuseV1Options,
  resolveElectronFusePolicy,
  type ResolvedElectronFusePolicy,
} from "../../apps/desktop/scripts/electron-fuses-config.ts";
import { ASAR_INTEGRITY_ALGORITHM, packDirectoryToAsar, readAsarHeader } from "../../apps/desktop/scripts/pack-app-asar.ts";
import {
  WINDOWS_APP_ASAR_KEY,
  readWindowsAsarIntegrity,
  writeWindowsAsarIntegrity,
} from "../../apps/desktop/scripts/windows-asar-integrity.ts";
import { stampWindowsExeIdentity } from "../../apps/desktop/scripts/windows-exe-identity.ts";
import { asarIntegrityFromInfoPlist, verifyAsarBundleIntegrity, verifyHelperRuntimes } from "../verify-electron-fuses.ts";
import { auditElectronFuses, fuseAuditSummary, type FuseAuditPlatform } from "./audit-electron-fuses.ts";
import type { CommandRunner, CrossPlatform } from "./release-types.ts";
import type { SigningTrust } from "./windows-signing.ts";

export const RELEASE_ELECTRON_FUSE_POLICY: ResolvedElectronFusePolicy = resolveElectronFusePolicy({ allowDevInspect: false, runAsNode: false });

export interface DesktopFuseReport {
  readonly ok: boolean;
  readonly checks: readonly string[];
  readonly issues: readonly string[];
}

export interface DesktopFuseOptions {
  /** The fuse file must carry a valid signature over its bytes: the check runs on the signed release artifact (post-sign). */
  readonly requireSigned?: boolean;
  /** macOS: the Team ID the Electron Framework must be signed by. */
  readonly team?: string;
  /** Windows: the Authenticode trust the exe must meet. */
  readonly trust?: SigningTrust;
  readonly runner?: CommandRunner;
}

function appAsarPath(appDir: string): string {
  return join(appDir, "resources", "app.asar");
}

/** Flips the release fuse policy on a staged Linux or Windows Electron executable (Windows: integrity resource first). */
export async function fuseDesktopExecutable(platform: CrossPlatform, appDir: string, exePath: string): Promise<void> {
  if (platform === "windows") {
    await writeWindowsAsarIntegrity(exePath, readAsarHeader(appAsarPath(appDir)).headerHash);
  }
  await applyElectronFuses(exePath, RELEASE_ELECTRON_FUSE_POLICY);
}

/**
 * Audits the fuse wire at path (an exe, or a macOS .app whose wire is in its Electron Framework) against the release
 * policy. Returns the RunAsNode state every wire agrees on, or undefined when the wires could not be read or disagree.
 */
async function auditReleaseFuseWire(
  platform: FuseAuditPlatform, path: string, options: DesktopFuseOptions, checks: string[], issues: string[],
): Promise<number | undefined> {
  try {
    const report = await auditElectronFuses({
      platform, appPath: path, requireSigned: options.requireSigned === true,
      ...(options.team !== undefined ? { team: options.team } : {}),
      ...(options.trust !== undefined ? { trust: options.trust } : {}),
      ...(options.runner !== undefined ? { runner: options.runner } : {}),
    });
    issues.push(...report.issues.map((issue) => `Electron fuse ${issue}`));
    if (report.ok) {
      checks.push(fuseAuditSummary(report));
      if (report.signature.valid === true) checks.push(`Electron fuses read from validly signed bytes (${report.signature.kind})`);
      for (const exception of report.exceptions) checks.push(`Electron fuses: exception: ${exception}`);
    }
    const runAsNode = new Set(report.slices.map((slice) => slice.states[FuseV1Options.RunAsNode]));
    const [state] = [...runAsNode];
    return runAsNode.size === 1 && (state === FuseState.ENABLE || state === FuseState.DISABLE) ? state : undefined;
  } catch (error) {
    issues.push(`Electron fuse wire unreadable (sentinel ${ELECTRON_FUSE_SENTINEL}): ${error instanceof Error ? error.message : String(error)}`);
    return undefined;
  }
}

/**
 * Verifies a Linux or Windows desktop app folder: every managed fuse in its release state, the app loads only from
 * resources/app.asar (no unpacked resources/app, no default_app.asar) and, on Windows, the exe's integrity resource
 * matches the shipped app.asar header.
 */
export async function verifyDesktopFuses(platform: CrossPlatform, appDir: string, exePath: string, options: DesktopFuseOptions = {}): Promise<DesktopFuseReport> {
  const checks: string[] = [];
  const issues: string[] = [];
  const runAsNode = await auditReleaseFuseWire(platform, exePath, options, checks, issues);
  if (runAsNode !== undefined) {
    // RunAsNode off: every bundled Node helper must start on the Node shipped in resources/node.
    const runtimes = verifyHelperRuntimes(join(appDir, "resources"), runAsNode, platform === "windows" ? "win32" : "linux");
    issues.push(...runtimes.issues);
  }

  const asarPath = appAsarPath(appDir);
  if (existsSync(join(appDir, "resources", "app"))) issues.push("unpacked resources/app folder ships beside OnlyLoadAppFromAsar");
  if (existsSync(join(appDir, "resources", "default_app.asar"))) issues.push("Electron's default_app.asar still ships");
  let headerHash: string | undefined;
  try {
    headerHash = readAsarHeader(asarPath).headerHash;
  } catch (error) {
    issues.push(`resources/app.asar unreadable: ${error instanceof Error ? error.message : String(error)}`);
  }

  if (platform === "windows") {
    const integrity = await readWindowsAsarIntegrity(exePath);
    if (integrity.error !== undefined) {
      issues.push(`ASAR integrity: ${integrity.error}`);
    } else {
      const entries = integrity.entries ?? [];
      const appEntry = entries.find((entry) => entry.file.toLowerCase() === WINDOWS_APP_ASAR_KEY);
      if (appEntry === undefined) {
        issues.push(`ASAR integrity: no entry for ${WINDOWS_APP_ASAR_KEY} (entries: ${entries.map((e) => e.file).join(", ") || "none"})`);
      } else if (appEntry.alg !== ASAR_INTEGRITY_ALGORITHM) {
        issues.push(`ASAR integrity: ${WINDOWS_APP_ASAR_KEY} uses ${appEntry.alg}, expected ${ASAR_INTEGRITY_ALGORITHM}`);
      } else if (headerHash !== undefined && appEntry.value !== headerHash) {
        issues.push(`ASAR integrity: exe has ${appEntry.value} for ${WINDOWS_APP_ASAR_KEY}, app.asar header is ${headerHash}`);
      } else if (headerHash !== undefined) {
        checks.push(`ASAR integrity: ${WINDOWS_APP_ASAR_KEY} ${ASAR_INTEGRITY_ALGORITHM}=${headerHash}`);
      }
    }
  }
  return { ok: issues.length === 0, checks, issues };
}

/** Throws with every issue when verifyDesktopFuses does not pass. */
export async function assertDesktopFuses(platform: CrossPlatform, appDir: string, exePath: string, label: string): Promise<DesktopFuseReport> {
  const report = await verifyDesktopFuses(platform, appDir, exePath);
  if (!report.ok) throw new Error(`${label}: Electron fuse verification failed:\n  ${report.issues.join("\n  ")}`);
  return report;
}

/** verify-release-artifacts: runs verifyDesktopFuses and adds its issues and checks under label. */
export async function checkDesktopFuses(
  params: {
    readonly platform: CrossPlatform; readonly appDir: string; readonly exeName: string; readonly label: string;
    readonly problems: string[]; readonly checks: string[]; readonly signing?: DesktopFuseOptions;
  },
): Promise<void> {
  const report = await verifyDesktopFuses(params.platform, params.appDir, join(params.appDir, params.exeName), params.signing ?? {});
  for (const issue of report.issues) params.problems.push(`${params.label}: ${issue}`);
  for (const check of report.checks) params.checks.push(`${params.label}: ${check}`);
}

/**
 * macOS: verifies a shipped .app (from the DMG or the ZIP) the way verifyDesktopFuses checks Linux and Windows: every
 * managed fuse in its release state (Electron keeps the wire in Contents/Frameworks/Electron Framework.framework), the
 * app loads only from Contents/Resources/app.asar (no unpacked Resources/app, no default_app.asar) and Info.plist
 * ElectronAsarIntegrity names that archive's SHA-256 header hash. infoPlist: the bundle's parsed Info.plist, or null
 * when it could not be read (already reported by the caller). requireSigned: the Electron Framework the wire is read from
 * must carry LC_CODE_SIGNATURE in every slice (the readout is of the signed bundle).
 */
export async function verifyMacDesktopFuses(
  appPath: string, infoPlist: Readonly<Record<string, unknown>> | null, options: DesktopFuseOptions = {},
): Promise<DesktopFuseReport> {
  const checks: string[] = [];
  const issues: string[] = [];
  const runAsNode = await auditReleaseFuseWire("mac", appPath, options, checks, issues);
  if (runAsNode !== undefined) {
    issues.push(...verifyHelperRuntimes(join(appPath, "Contents", "Resources"), runAsNode, "darwin").issues);
  }
  const integrity = infoPlist === null ? { error: "Info.plist unreadable" } : asarIntegrityFromInfoPlist(infoPlist, "Resources/app.asar");
  const asar = verifyAsarBundleIntegrity(appPath, integrity);
  if (asar.ok) checks.push(`ASAR integrity: Resources/app.asar ${ASAR_INTEGRITY_ALGORITHM}=${asar.actualHeaderHash ?? "none"}`);
  else issues.push(...asar.issues.map((issue) => `ASAR integrity: ${issue}`));
  return { ok: issues.length === 0, checks, issues };
}

/** verify-release-artifacts (macOS): runs verifyMacDesktopFuses and adds its issues and checks under label. */
export async function checkMacDesktopFuses(
  params: {
    readonly appPath: string; readonly infoPlist: Readonly<Record<string, unknown>> | null; readonly label: string;
    readonly problems: string[]; readonly checks: string[]; readonly signing?: DesktopFuseOptions;
  },
): Promise<void> {
  const report = await verifyMacDesktopFuses(params.appPath, params.infoPlist, params.signing ?? {});
  for (const issue of report.issues) params.problems.push(`${params.label}: ${issue}`);
  for (const check of report.checks) params.checks.push(`${params.label}: ${check}`);
}

/** Electron 45's V1 fuse wire as shipped, before any flip (one byte per FuseV1Options index, "1" on, "0" off). */
export const STOCK_ELECTRON_FUSE_WIRE = "101100011";

/** Test fixture: the stock wire with every managed fuse in its release state. */
export function releaseElectronFuseWire(): string {
  const wire = STOCK_ELECTRON_FUSE_WIRE.split("");
  for (const item of expectedElectronFuseStates(RELEASE_ELECTRON_FUSE_POLICY)) wire[item.spec.option] = item.expectedBoolean ? "1" : "0";
  return wire.join("");
}

/**
 * Test fixture: the Electron pieces of a macOS .app as build-dev-app.sh leaves them: an Electron Framework binary
 * carrying a fuse wire (the release one unless wire is given) and a real Contents/Resources/app.asar. Returns the
 * archive's header hash for Info.plist ElectronAsarIntegrity (macAsarIntegrityPlistEntry).
 */
export function stageMacAppFuseFixture(appDir: string, binary: Buffer, wire: string = releaseElectronFuseWire()): string {
  const framework = join(appDir, "Contents", "Frameworks", "Electron Framework.framework");
  mkdirSync(framework, { recursive: true });
  writeFileSync(join(framework, "Electron Framework"), withElectronFuseWire(binary, "linux", wire));
  const resources = join(appDir, "Contents", "Resources");
  mkdirSync(resources, { recursive: true });
  const src = mkdtempSync(join(tmpdir(), "goat2-mac-asar-src-"));
  try {
    writeFileSync(join(src, "package.json"), JSON.stringify({ name: "goat2-stable", main: "dist/main.js" }));
    return packDirectoryToAsar(src, join(resources, "app.asar")).headerHash;
  } finally {
    rmSync(src, { recursive: true, force: true });
  }
}

/** Test fixture: the Info.plist XML entry stageMacAppFuseFixture's archive needs. */
export function macAsarIntegrityPlistEntry(headerHash: string): string {
  return `<key>ElectronAsarIntegrity</key><dict><key>Resources/app.asar</key><dict><key>algorithm</key><string>${ASAR_INTEGRITY_ALGORITHM}</string><key>hash</key><string>${headerHash}</string></dict></dict>`;
}

/**
 * Test fixture: puts an Electron fuse wire into a minimal binary from verify-binary-format.ts. ELF: appended. PE
 * (buildMinimalPeBuffer): written into the unused tail of its one .rdata section, where resedit keeps it when it
 * rewrites the exe, as the real wire sits in Electron's .rdata.
 */
export function withElectronFuseWire(binary: Buffer, platform: CrossPlatform, wire: string = STOCK_ELECTRON_FUSE_WIRE): Buffer {
  const bytes = Buffer.concat([Buffer.from(ELECTRON_FUSE_SENTINEL, "ascii"), Buffer.from([1, wire.length]), Buffer.from(wire, "ascii")]);
  if (platform === "linux") return Buffer.concat([binary, bytes]);
  const out = Buffer.from(binary);
  const rdataTail = 0x300;
  if (out.length < rdataTail + bytes.length) throw new Error("PE fixture too small for a fuse wire");
  bytes.copy(out, rdataTail);
  return out;
}

/** Test fixture: a desktop app folder as packaging leaves it, with a real resources/app.asar, a Windows exe carrying its own name, and the exe fused unless fused is false. */
export async function stageDesktopAppFixture(appDir: string, platform: CrossPlatform, exeName: string, binary: Buffer, fused = true): Promise<void> {
  const src = await mkdtemp(join(tmpdir(), "goat2-desktop-asar-src-"));
  try {
    await writeFile(join(src, "package.json"), JSON.stringify({ name: "goat2-stable", main: "dist/main.js" }));
    await mkdir(join(appDir, "resources"), { recursive: true });
    packDirectoryToAsar(src, join(appDir, "resources", "app.asar"));
  } finally {
    await rm(src, { recursive: true, force: true });
  }
  await writeFile(join(appDir, exeName), withElectronFuseWire(binary, platform));
  if (platform === "windows") {
    const iconPath = fileURLToPath(new URL("../../assets/goat2/goat2-windows.ico", import.meta.url));
    await stampWindowsExeIdentity(join(appDir, exeName), { displayName: basename(exeName, ".exe"), version: "0.0.0", iconPath });
  }
  if (fused) await fuseDesktopExecutable(platform, appDir, join(appDir, exeName));
}
