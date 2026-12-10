import { readFileSync } from "node:fs";
import { release } from "node:os";
import { UpdateDiagnostic } from "./UpdateDiagnostic.ts";

const OS_VERSION_RE = /^\d+(?:\.\d+){1,3}$/u;
const MACOS_PLIST_VERSION_RE = /<key>ProductVersion<\/key>\s*<string>([^<]+)<\/string>/u;

/** Parses an optional dotted numeric minimum OS version (e.g. "13.5", "13.5.0", "10.0.19041"). */
export function parseManifestMinOs(raw: unknown): string | null {
  if (raw === undefined) return null;
  if (typeof raw !== "string") {
    throw new UpdateDiagnostic("updateDiagnostic09");
  }
  const trimmed = raw.trim();
  if (!OS_VERSION_RE.test(trimmed)) {
    throw new UpdateDiagnostic("updateDiagnostic09");
  }
  return trimmed;
}

/**
 * Resolves the effective minimum OS version for a selected update artifact.
 * Artifact-level `minOs` / `minimumSystemVersion` takes precedence over manifest-level fields;
 * every present field is validated fail-closed so malformed constraints are never ignored.
 */
export function resolveOfferMinOs(
  manifest: Record<string, unknown>,
  artifact: Record<string, unknown>,
): string | null {
  const artifactMinOs = parseManifestMinOs(artifact["minOs"]);
  const artifactMinSys = parseManifestMinOs(artifact["minimumSystemVersion"]);
  const manifestMinOs = parseManifestMinOs(manifest["minOs"]);
  const manifestMinSys = parseManifestMinOs(manifest["minimumSystemVersion"]);
  return artifactMinOs ?? artifactMinSys ?? manifestMinOs ?? manifestMinSys;
}

function parseVersionTuple(version: string): number[] | null {
  const trimmed = version.trim();
  if (!OS_VERSION_RE.test(trimmed)) return null;
  const parts = trimmed.split(".").map((part) => Number.parseInt(part, 10));
  if (parts.some((n) => !Number.isSafeInteger(n) || n < 0)) return null;
  return parts;
}

/** Compares two dotted numeric OS versions, treating omitted trailing components as 0. */
export function compareOsVersions(a: string, b: string): number {
  const pa = parseVersionTuple(a);
  const pb = parseVersionTuple(b);
  if (pa === null || pb === null) {
    throw new UpdateDiagnostic("updateDiagnostic09");
  }
  const len = Math.max(pa.length, pb.length);
  for (let i = 0; i < len; i += 1) {
    const av = pa[i] ?? 0;
    const bv = pb[i] ?? 0;
    if (av !== bv) return av < bv ? -1 : 1;
  }
  return 0;
}

/**
 * Returns true when the running OS meets `minOs` (or when `minOs` is null).
 * Fails safe (returns false) if `minOs` is required but the running OS version cannot be parsed.
 */
export function isOsVersionCompatible(
  currentOsVersion: string | null | undefined,
  minOs: string | null,
): boolean {
  if (minOs === null) return true;
  if (typeof currentOsVersion !== "string") return false;
  const currentTuple = parseVersionTuple(currentOsVersion);
  const minTuple = parseVersionTuple(minOs);
  if (currentTuple === null || minTuple === null) return false;
  return compareOsVersions(currentOsVersion, minOs) >= 0;
}

/**
 * Detects the running OS product version without spawning child processes.
 * Uses Electron's `process.getSystemVersion()` when present; on macOS outside Electron reads
 * `/System/Library/CoreServices/SystemVersion.plist` so Darwin kernel versions (e.g. 22.5.0)
 * are never confused with macOS product versions (e.g. 13.4).
 */
export function detectCurrentOsVersion(platform: NodeJS.Platform = process.platform): string | null {
  const proc = process as NodeJS.Process & { getSystemVersion?: () => string };
  if (typeof proc.getSystemVersion === "function") {
    try {
      const electronOs = proc.getSystemVersion().trim();
      if (OS_VERSION_RE.test(electronOs)) return electronOs;
    } catch {
      // Fall through to OS-specific detection.
    }
  }
  if (platform === "darwin") {
    try {
      const plist = readFileSync("/System/Library/CoreServices/SystemVersion.plist", "utf8");
      const match = MACOS_PLIST_VERSION_RE.exec(plist);
      const version = match?.[1]?.trim();
      if (version !== undefined && OS_VERSION_RE.test(version)) return version;
    } catch {
      return null;
    }
    return null;
  }
  const raw = release().split("-")[0]?.trim() ?? "";
  return OS_VERSION_RE.test(raw) ? raw : null;
}
