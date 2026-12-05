// Electron security fuses for the Linux and Windows desktop packages: the same policy macOS applies in
// scripts/build-dev-app.sh (apps/desktop/scripts/set-electron-fuses.ts, then scripts/verify-electron-fuses.ts),
// from the one source apps/desktop/scripts/electron-fuses-config.ts. Release builds never take the
// GOAT2_DEV_INSPECT / GOAT2_ELECTRON_RUN_AS_NODE overrides: Node inspector off, RunAsNode on (Decision B1: the app
// runs its engine, forge and browser helpers with its own exe under ELECTRON_RUN_AS_NODE).
//
// EnableEmbeddedAsarIntegrityValidation: on Windows Electron checks resources\app.asar against the exe's
// Integrity/ElectronAsar resource, so fuseDesktopExecutable writes that resource first. Linux Electron has no ASAR
// integrity check; the fuse is set anyway so every platform ships one wire.
import { existsSync } from "node:fs";
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { applyElectronFuses } from "../../apps/desktop/scripts/set-electron-fuses.ts";
import {
  ELECTRON_FUSE_SENTINEL,
  readElectronFuseWire,
  resolveElectronFusePolicy,
  type ResolvedElectronFusePolicy,
} from "../../apps/desktop/scripts/electron-fuses-config.ts";
import { ASAR_INTEGRITY_ALGORITHM, packDirectoryToAsar, readAsarHeader } from "../../apps/desktop/scripts/pack-app-asar.ts";
import {
  WINDOWS_APP_ASAR_KEY,
  readWindowsAsarIntegrity,
  writeWindowsAsarIntegrity,
} from "../../apps/desktop/scripts/windows-asar-integrity.ts";
import { verifyFuseWireStates } from "../verify-electron-fuses.ts";
import type { CrossPlatform } from "./release-types.ts";

export const RELEASE_ELECTRON_FUSE_POLICY: ResolvedElectronFusePolicy = resolveElectronFusePolicy({ allowDevInspect: false, runAsNode: true });

export interface DesktopFuseReport {
  readonly ok: boolean;
  readonly checks: readonly string[];
  readonly issues: readonly string[];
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
 * Verifies a Linux or Windows desktop app folder: every managed fuse in its release state, the app loads only from
 * resources/app.asar (no unpacked resources/app, no default_app.asar) and, on Windows, the exe's integrity resource
 * matches the shipped app.asar header.
 */
export async function verifyDesktopFuses(platform: CrossPlatform, appDir: string, exePath: string): Promise<DesktopFuseReport> {
  const checks: string[] = [];
  const issues: string[] = [];
  try {
    const wire = await readElectronFuseWire(exePath);
    const audit = verifyFuseWireStates(wire, { allowDevInspect: false, expectRunAsNode: "enabled" });
    issues.push(...audit.issues.map((issue) => `Electron fuse ${issue}`));
    if (audit.ok) checks.push(`Electron fuses: ${audit.checks.map((c) => `${c.name}=${c.actual}`).join(", ")}`);
  } catch (error) {
    issues.push(`Electron fuse wire unreadable (sentinel ${ELECTRON_FUSE_SENTINEL}): ${error instanceof Error ? error.message : String(error)}`);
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
  params: { readonly platform: CrossPlatform; readonly appDir: string; readonly exeName: string; readonly label: string; readonly problems: string[]; readonly checks: string[] },
): Promise<void> {
  const report = await verifyDesktopFuses(params.platform, params.appDir, join(params.appDir, params.exeName));
  for (const issue of report.issues) params.problems.push(`${params.label}: ${issue}`);
  for (const check of report.checks) params.checks.push(`${params.label}: ${check}`);
}

/** Electron 45's V1 fuse wire as shipped, before any flip (one byte per FuseV1Options index, "1" on, "0" off). */
export const STOCK_ELECTRON_FUSE_WIRE = "101100011";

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

/** Test fixture: a desktop app folder as packaging leaves it, with a real resources/app.asar and the exe fused unless fused is false. */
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
  if (fused) await fuseDesktopExecutable(platform, appDir, join(appDir, exeName));
}
