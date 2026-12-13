// Verifies that the pinned Linux agent-iphone sidecar can load on GOAT's Linux floor (#5820).
//
// The desktop downloads the sidecar lazily from goat-si/agent-iphone-releases, so the release
// artifact audit never sees it. v0.1.0-alpha.14 needs GLIBC_2.39 and cannot start on Ubuntu
// 22.04 (glibc 2.35); this check catches such a pin before it ships.
//
// Usage: node scripts/release/verify-phone-sidecar-abi.ts [--pin <pin.rs>] [--assets-dir <dir>]
//   --pin         pin file to read (default crates/goat2-phone/src/pin.rs)
//   --assets-dir  folder that already holds the pinned archives; without it each archive is
//                 downloaded over HTTPS from the pinned release
// Exit 0: every pinned Linux sidecar matches its SHA-256 and meets the glibc floor. Exit 1: not.
import { createHash } from "node:crypto";
import { execFileSync } from "node:child_process";
import { lstat, mkdtemp, readdir, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { LINUX_MAX_GLIBC_VERSION, LINUX_MAX_GLIBC_VERSION_STRING, type ElfArch, checkElfAbiFloor } from "./verify-abi-floor.ts";

export interface SidecarLinuxPin { readonly constName: string; readonly name: string; readonly sha256: string; readonly arch: ElfArch; }
export interface SidecarPins { readonly downloadBase: string; readonly tag: string; readonly linux: readonly SidecarLinuxPin[]; }
export type SidecarAbiResult = { readonly ok: true; readonly maxGlibc: string | null } | { readonly ok: false; readonly error: string };

const LINUX_CONSTS: readonly { readonly constName: string; readonly arch: ElfArch }[] = [
  { constName: "LINUX_X86_64", arch: "x64" },
  { constName: "LINUX_ARM64", arch: "arm64" },
];

function stringConst(source: string, name: string): string {
  const match = new RegExp("pub const " + name + ': &str =\\s*"([^"]+)";', "u").exec(source);
  if (match?.[1] === undefined) throw new Error(`pin.rs: missing ${name}`);
  return match[1];
}

/** Reads the release tag, download base and Linux archive descriptors from pin.rs (fails closed). */
export function parseSidecarPins(source: string): SidecarPins {
  const linux = LINUX_CONSTS.map(({ constName, arch }) => {
    const block = new RegExp("pub const " + constName + ": ArchiveDescriptor = ArchiveDescriptor \\{([^}]*)\\};", "u").exec(source)?.[1];
    if (block === undefined) throw new Error(`pin.rs: missing ${constName}`);
    const name = /name:\s*"([^"]+)"/u.exec(block)?.[1];
    const sha256 = /sha256:\s*Some\(\s*"([0-9a-f]{64})"\s*\)/u.exec(block)?.[1];
    if (name === undefined || sha256 === undefined) throw new Error(`pin.rs: ${constName} needs a name and a pinned sha256`);
    return { constName, name, sha256, arch };
  });
  return { downloadBase: stringConst(source, "RELEASE_DOWNLOAD_BASE_URL"), tag: stringConst(source, "RELEASE_TAG"), linux };
}

async function findFile(dir: string, fileName: string): Promise<string | null> {
  for (const entry of await readdir(dir, { withFileTypes: true })) {
    const full = join(dir, entry.name);
    if (entry.isDirectory()) {
      const nested = await findFile(full, fileName);
      if (nested !== null) return nested;
    } else if (entry.isFile() && entry.name === fileName) {
      return full;
    }
  }
  return null;
}

/** Checks one downloaded archive: pinned SHA-256, then the extracted agent-iphone ELF against the glibc floor. */
export async function verifySidecarArchive(archivePath: string, pin: SidecarLinuxPin, maxGlibc: readonly number[] = LINUX_MAX_GLIBC_VERSION): Promise<SidecarAbiResult> {
  const actual = createHash("sha256").update(await readFile(archivePath)).digest("hex");
  if (actual !== pin.sha256) return { ok: false, error: `SHA-256 mismatch (pinned ${pin.sha256}, got ${actual})` };
  const extractDir = await mkdtemp(join(tmpdir(), "goat2-sidecar-abi-"));
  try {
    execFileSync("tar", ["-xzf", archivePath, "-C", extractDir], { stdio: ["ignore", "ignore", "pipe"] });
    const exe = await findFile(extractDir, "agent-iphone");
    if (exe === null) return { ok: false, error: "archive holds no agent-iphone executable" };
    if ((await lstat(exe)).isSymbolicLink()) return { ok: false, error: "agent-iphone is a symlink" };
    const result = await checkElfAbiFloor(exe, pin.arch, { maxGlibc });
    return result.ok ? { ok: true, maxGlibc: result.maxGlibc } : { ok: false, error: result.error };
  } finally {
    await rm(extractDir, { recursive: true, force: true });
  }
}

async function download(url: string, dest: string): Promise<void> {
  if (!url.startsWith("https://")) throw new Error(`refusing non-HTTPS URL ${url}`);
  const response = await fetch(url, { redirect: "follow", signal: AbortSignal.timeout(120_000) });
  if (!response.ok) throw new Error(`GET ${url}: HTTP ${response.status}`);
  await writeFile(dest, Buffer.from(await response.arrayBuffer()));
}

async function main(argv: readonly string[]): Promise<number> {
  const arg = (flag: string): string | undefined => {
    const i = argv.indexOf(flag);
    if (i < 0) return undefined;
    const value = argv[i + 1];
    if (value === undefined || value.startsWith("--")) throw new Error(`${flag} needs a value`);
    return value;
  };
  const repoRoot = fileURLToPath(new URL("../../", import.meta.url));
  const pins = parseSidecarPins(await readFile(arg("--pin") ?? join(repoRoot, "crates/goat2-phone/src/pin.rs"), "utf8"));
  const assetsDir = arg("--assets-dir");
  const downloadDir = assetsDir ?? (await mkdtemp(join(tmpdir(), "goat2-sidecar-dl-")));
  let failed = false;
  try {
    for (const pin of pins.linux) {
      const archive = join(downloadDir, pin.name);
      if (assetsDir === undefined) await download(`${pins.downloadBase}/${pins.tag}/${pin.name}`, archive);
      const result = await verifySidecarArchive(archive, pin);
      if (result.ok) {
        console.log(`ok   ${pin.name}: max GLIBC ${result.maxGlibc ?? "none"} <= ${LINUX_MAX_GLIBC_VERSION_STRING}`);
      } else {
        failed = true;
        console.error(`FAIL ${pin.name}: ${result.error}`);
      }
    }
  } finally {
    if (assetsDir === undefined) await rm(downloadDir, { recursive: true, force: true });
  }
  if (failed) {
    console.error(`The pinned agent-iphone ${pins.tag} Linux sidecar cannot load on glibc ${LINUX_MAX_GLIBC_VERSION_STRING}. Rebuild it on the floor (for example a manylinux_2_28 / AlmaLinux 8 builder), publish a new immutable agent-iphone-releases tag and repin crates/goat2-phone/src/pin.rs.`);
  }
  return failed ? 1 : 0;
}

if (process.argv[1] !== undefined && fileURLToPath(import.meta.url) === resolve(process.argv[1])) {
  process.exitCode = await main(process.argv.slice(2));
}
