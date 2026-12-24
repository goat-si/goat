// Windows ASAR integrity (Electron 30+). With the EnableEmbeddedAsarIntegrityValidation fuse on, Electron looks up
// the Integrity/ElectronAsar resource of its own exe and exits at launch when the entry for resources\app.asar is
// missing or its hash differs from the archive header. macOS keeps the same data in Info.plist
// (pack-app-asar.ts stampAsarIntegrityPlist); Linux has no ASAR integrity check (the fuse is inert there).
// Resource layout as @electron/packager writes it (src/resedit.ts): type INTEGRITY, name ELECTRONASAR,
// UTF-8 JSON [{ file, alg, value }] in the language of the exe's version info.
import { readFile, writeFile } from "node:fs/promises";
import { NtExecutable, NtExecutableResource, Resource } from "resedit";
import { ASAR_INTEGRITY_ALGORITHM } from "./pack-app-asar.ts";

type ResourceEntry = Resource.ResourceEntry;

export const WINDOWS_ASAR_INTEGRITY_TYPE = "INTEGRITY";
export const WINDOWS_ASAR_INTEGRITY_NAME = "ELECTRONASAR";
/** Electron matches the archive path relative to the exe folder, with Windows separators. */
export const WINDOWS_APP_ASAR_KEY = "resources\\app.asar";

export interface WindowsAsarIntegrityEntry {
  readonly file: string;
  readonly alg: string;
  readonly value: string;
}

export interface WindowsAsarIntegrityRead {
  readonly entries?: readonly WindowsAsarIntegrityEntry[];
  readonly error?: string;
}

function isIntegrityResource(entry: ResourceEntry): boolean {
  return (
    typeof entry.type === "string" &&
    entry.type.toUpperCase() === WINDOWS_ASAR_INTEGRITY_TYPE &&
    typeof entry.id === "string" &&
    entry.id.toUpperCase() === WINDOWS_ASAR_INTEGRITY_NAME
  );
}

export function loadWindowsResources(bytes: Buffer): { readonly exe: NtExecutable; readonly res: NtExecutableResource } {
  // ignoreCert: the stock Electron exe carries Electron's Authenticode signature, which any edit (fuses included)
  // invalidates; release signing happens after packaging.
  const exe = NtExecutable.from(bytes, { ignoreCert: true });
  return { exe, res: NtExecutableResource.from(exe) };
}

/** Writes (or replaces) the resources\app.asar integrity entry in a Windows Electron exe. */
export async function writeWindowsAsarIntegrity(exePath: string, headerHash: string): Promise<void> {
  if (!/^[0-9a-f]{64}$/u.test(headerHash)) throw new Error(`Invalid SHA-256 ASAR header hash: ${headerHash}`);
  const { exe, res } = loadWindowsResources(await readFile(exePath));
  const language = Resource.VersionInfo.fromEntries(res.entries)[0]?.getAllLanguagesForStringValues()[0];
  for (let i = res.entries.length - 1; i >= 0; i -= 1) {
    const entry = res.entries[i];
    if (entry !== undefined && isIntegrityResource(entry)) res.entries.splice(i, 1);
  }
  const payload: WindowsAsarIntegrityEntry[] = [{ file: WINDOWS_APP_ASAR_KEY, alg: ASAR_INTEGRITY_ALGORITHM, value: headerHash }];
  res.entries.push({
    type: WINDOWS_ASAR_INTEGRITY_TYPE,
    id: WINDOWS_ASAR_INTEGRITY_NAME,
    lang: language?.lang ?? 1033,
    codepage: language?.codepage ?? 1200,
    bin: Uint8Array.from(Buffer.from(JSON.stringify(payload), "utf8")).buffer,
  });
  res.outputResource(exe);
  await writeFile(exePath, Buffer.from(exe.generate()));
}

/** Reads the Integrity/ElectronAsar resource back; error names what is missing or malformed. */
export async function readWindowsAsarIntegrity(exePath: string): Promise<WindowsAsarIntegrityRead> {
  let res: NtExecutableResource;
  try {
    res = loadWindowsResources(await readFile(exePath)).res;
  } catch (error) {
    return { error: `cannot read Windows resources: ${error instanceof Error ? error.message : String(error)}` };
  }
  const found = res.entries.filter(isIntegrityResource);
  if (found.length === 0) return { error: "no Integrity/ElectronAsar resource" };
  if (found.length > 1) return { error: `${found.length} Integrity/ElectronAsar resources (expected one)` };
  let parsed: unknown;
  try {
    parsed = JSON.parse(Buffer.from(found[0]?.bin ?? new ArrayBuffer(0)).toString("utf8"));
  } catch {
    return { error: "Integrity/ElectronAsar resource is not JSON" };
  }
  if (!Array.isArray(parsed)) return { error: "Integrity/ElectronAsar resource is not a JSON array" };
  const entries: WindowsAsarIntegrityEntry[] = [];
  for (const item of parsed as unknown[]) {
    const record = item as Partial<Record<keyof WindowsAsarIntegrityEntry, unknown>> | null;
    if (record === null || typeof record !== "object" || typeof record.file !== "string" || typeof record.alg !== "string" || typeof record.value !== "string") {
      return { error: "Integrity/ElectronAsar resource has an entry without string file, alg and value" };
    }
    entries.push({ file: record.file, alg: record.alg, value: record.value });
  }
  return { entries };
}
