// CI "Linux release artifacts" (ci.yml lane=full): the Linux release binaries, staged the way the server archive
// lays them out, must all be present and every ELF in the tree must pass the glibc floor (verify-abi-floor.ts) and
// the target arch. A release-only link failure (gettid, release run 47367001889) or a missing goat2-pen shows up in
// full CI before a tag instead of in the release run.
//   node scripts/release/verify-linux-floor.ts --dir <staged tree> --arch <x64|arm64>
import { lstat } from "node:fs/promises";
import { join } from "node:path";
import { auditLinuxTreeElfFloors } from "./verify-abi-floor.ts";
import * as rt from "./release-types.ts";

/** The ELF files the Linux server archive ships (requiredServerArchiveEntries' binaries), relative to its root. */
export function linuxReleaseElfPaths(): string[] {
  const ort = rt.serverOrtRelPath("linux");
  return [...rt.GOAT2_CLI_BINARIES, rt.GOAT2_PEN_BINARY, rt.serverHcRelPath("linux"), ...(ort !== null ? [ort] : []), rt.serverNodeRelPath("linux")];
}

export async function verifyLinuxFloor(dir: string, arch: rt.CrossArch): Promise<{ readonly checks: string[]; readonly problems: string[] }> {
  const checks: string[] = [];
  const problems: string[] = [];
  for (const rel of linuxReleaseElfPaths()) {
    const st = await lstat(join(dir, rel)).catch(() => null);
    if (st === null || !st.isFile()) problems.push(`missing release binary ${rel}`);
    else if ((st.mode & 0o111) === 0) problems.push(`release binary ${rel} is not executable`);
  }
  await auditLinuxTreeElfFloors({ rootDir: dir, label: `linux-${arch}`, arch, problems, checks });
  return { checks, problems };
}

if (import.meta.main) {
  const args = process.argv.slice(2);
  const value = (flag: string): string => {
    const i = args.indexOf(flag);
    const v = i >= 0 ? args[i + 1] : undefined;
    if (v === undefined) throw new Error(`usage: verify-linux-floor.ts --dir <staged tree> --arch <x64|arm64> (missing ${flag})`);
    return v;
  };
  const { checks, problems } = await verifyLinuxFloor(value("--dir"), rt.validateCrossArch(value("--arch")));
  for (const c of checks) console.log(`ok   ${c}`);
  for (const p of problems) console.log(`FAIL ${p}`);
  console.log(`verify-linux-floor: ${checks.length} ELF checks passed, ${problems.length} problems`);
  if (problems.length > 0) process.exit(1);
}
