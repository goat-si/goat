// Pure Node binary-format, NSIS installer, desktop entry, and bundled-key inspection helpers
// for GOAT 2 release packaging and verification (zero external dependencies).
import { windowsCliLaunchers } from "./windows-cli-launcher.ts";
import { createHash } from "node:crypto";
import { lstat, open, readdir, readFile } from "node:fs/promises";
import { basename, join } from "node:path";
import { APPLE_EVENTS_ENTITLEMENT_KEY, CAMERA_ENTITLEMENT_KEY, misplacedMainOnlyKeys } from "../lib/mac-main-only-entitlements.ts";
import * as rt from "./release-types.ts";
import type { CommandRunner, CrossArch, CrossPlatform, MacVerifyInput, MacVerifyReport, PlatformVerifyReport, ReleaseChannel } from "./release-types.ts";
import {
  WINDOWS_ORT_FORBIDDEN_HARD_IMPORTS, WINDOWS_RUST_FORBIDDEN_HARD_IMPORTS,
  auditLinuxTreeElfFloors, auditWindowsPeForbiddenImports,
  buildSyntheticMachOWithBuildVersion, buildSyntheticPeWithImports,
} from "./verify-abi-floor.ts";

export type ElfArch = "x64" | "arm64";
export type PeMachine = "x86" | "x64" | "arm64";

export type ElfArchResult =
  | { readonly ok: true; readonly arch: ElfArch }
  | { readonly ok: false; readonly error: string };

export type PeMachineResult =
  | { readonly ok: true; readonly machine: PeMachine }
  | { readonly ok: false; readonly error: string };

export type NsisInspectResult =
  | { readonly ok: true; readonly machine: PeMachine; readonly size: number }
  | { readonly ok: false; readonly error: string };

export type MachOArchResult =
  | { readonly ok: true; readonly format: "macho64" | "fat" }
  | { readonly ok: false; readonly error: string };

export type BundledPublicKeyResult =
  | { readonly present: false }
  | { readonly present: true; readonly pem: string; readonly sha256: string };

const NSIS_MAGIC = Buffer.concat([
  Buffer.from([0xef, 0xbe, 0xad, 0xde]),
  Buffer.from("NullsoftInst", "ascii"),
]);
const MACHO_CPU_TYPE_ARM64 = 0x0100000c;
const MACHO_CPU_TYPE_X86_64 = 0x01000007;

async function statRegularNonSymlink(
  filePath: string,
): Promise<{ readonly ok: true; readonly size: number } | { readonly ok: false; readonly error: string }> {
  try {
    const st = await lstat(filePath);
    if (st.isSymbolicLink() || !st.isFile()) {
      return { ok: false, error: "expected regular non-symlink file" };
    }
    return { ok: true, size: st.size };
  } catch {
    return { ok: false, error: "file missing or unreadable" };
  }
}

export async function inspectElfArch(filePath: string): Promise<ElfArchResult> {
  const st = await statRegularNonSymlink(filePath);
  if (!st.ok) return st;
  if (st.size < 20) return { ok: false, error: `file too small for ELF header (${st.size} bytes)` };
  const handle = await open(filePath, "r");
  try {
    const buf = Buffer.alloc(64);
    const { bytesRead } = await handle.read(buf, 0, Math.min(64, st.size), 0);
    if (bytesRead < 20) return { ok: false, error: "truncated ELF header" };
    if (buf[0] !== 0x7f || buf[1] !== 0x45 || buf[2] !== 0x4c || buf[3] !== 0x46) {
      return { ok: false, error: "missing ELF magic (\\x7fELF)" };
    }
    if (buf[4] !== 2) return { ok: false, error: `unsupported ELF class ${String(buf[4])} (expected 64-bit class 2)` };
    if (buf[5] !== 1) return { ok: false, error: `unsupported ELF endianness ${String(buf[5])} (expected little-endian 1)` };
    const machine = buf.readUInt16LE(18);
    if (machine === 0x3e) return { ok: true, arch: "x64" };
    if (machine === 0xb7) return { ok: true, arch: "arm64" };
    return { ok: false, error: `unsupported ELF e_machine 0x${machine.toString(16)}` };
  } finally {
    await handle.close();
  }
}

export async function inspectPeMachine(filePath: string): Promise<PeMachineResult> {
  const st = await statRegularNonSymlink(filePath);
  if (!st.ok) return st;
  if (st.size < 64) return { ok: false, error: `file too small for PE DOS header (${st.size} bytes)` };
  const handle = await open(filePath, "r");
  try {
    const dos = Buffer.alloc(64);
    const dosRead = await handle.read(dos, 0, 64, 0);
    if (dosRead.bytesRead < 64) return { ok: false, error: "truncated PE DOS header" };
    if (dos[0] !== 0x4d || dos[1] !== 0x5a) {
      return { ok: false, error: "missing DOS MZ header (0x4d 0x5a)" };
    }
    const eLfanew = dos.readUInt32LE(60);
    if (eLfanew < 64 || eLfanew + 24 > st.size) {
      return { ok: false, error: `invalid PE e_lfanew offset ${eLfanew} for file size ${st.size}` };
    }
    const pe = Buffer.alloc(6);
    const peRead = await handle.read(pe, 0, 6, eLfanew);
    if (peRead.bytesRead < 6) return { ok: false, error: "truncated PE COFF header" };
    if (pe[0] !== 0x50 || pe[1] !== 0x45 || pe[2] !== 0x00 || pe[3] !== 0x00) {
      return { ok: false, error: "missing PE\\0\\0 signature at e_lfanew" };
    }
    const machine = pe.readUInt16LE(4);
    if (machine === 0x014c) return { ok: true, machine: "x86" };
    if (machine === 0x8664) return { ok: true, machine: "x64" };
    if (machine === 0xaa64) return { ok: true, machine: "arm64" };
    return { ok: false, error: `unsupported PE COFF Machine 0x${machine.toString(16)}` };
  } finally {
    await handle.close();
  }
}

export async function inspectNsisInstaller(filePath: string): Promise<NsisInspectResult> {
  const st = await statRegularNonSymlink(filePath);
  if (!st.ok) return st;
  if (st.size <= 64) return { ok: false, error: `NSIS installer too small (${st.size} bytes)` };
  const pe = await inspectPeMachine(filePath);
  if (!pe.ok) return pe;

  const chunkSize = 262_144;
  const overlap = NSIS_MAGIC.length - 1;
  const readBuf = Buffer.allocUnsafe(chunkSize);
  let carry = Buffer.alloc(0);
  const handle = await open(filePath, "r");
  try {
    for (;;) {
      const { bytesRead } = await handle.read(readBuf, 0, chunkSize, null);
      if (bytesRead === 0) break;
      const chunk = readBuf.subarray(0, bytesRead);
      const window = carry.length > 0 ? Buffer.concat([carry, chunk]) : chunk;
      if (window.indexOf(NSIS_MAGIC) !== -1) {
        return { ok: true, machine: pe.machine, size: st.size };
      }
      carry = window.length > overlap ? Buffer.from(window.subarray(window.length - overlap)) : Buffer.from(window);
    }
  } finally {
    await handle.close();
  }
  return { ok: false, error: "missing NSIS NullsoftInst magic bytes" };
}

export async function inspectMachOArch(filePath: string): Promise<MachOArchResult> {
  const st = await statRegularNonSymlink(filePath);
  if (!st.ok) return st;
  if (st.size < 8) return { ok: false, error: `file too small for Mach-O header (${st.size} bytes)` };
  const handle = await open(filePath, "r");
  try {
    const hdr = Buffer.alloc(8);
    const { bytesRead } = await handle.read(hdr, 0, 8, 0);
    if (bytesRead < 8) return { ok: false, error: "truncated Mach-O header" };
    const magicBe = hdr.readUInt32BE(0);
    const magicLe = hdr.readUInt32LE(0);

    if (magicLe === 0xfeedfacf || magicBe === 0xfeedfacf) {
      const cpuType = magicLe === 0xfeedfacf ? hdr.readUInt32LE(4) : hdr.readUInt32BE(4);
      if (cpuType === MACHO_CPU_TYPE_ARM64) return { ok: true, format: "macho64" };
      return {
        ok: false,
        error: `Mach-O 64-bit cputype 0x${cpuType.toString(16)} is not arm64 (0x0100000c)`,
      };
    }

    const isFatBe = magicBe === 0xcafebabe || magicBe === 0xcafebabf;
    const isFatLe = magicBe === 0xbebafeca || magicBe === 0xbfbafeca;
    if (isFatBe || isFatLe) {
      const isFat64 = magicBe === 0xcafebabf || magicBe === 0xbfbafeca;
      const entrySize = isFat64 ? 32 : 20;
      const nfat = isFatBe ? hdr.readUInt32BE(4) : hdr.readUInt32LE(4);
      if (nfat === 0 || nfat > 64) {
        return { ok: false, error: `invalid Mach-O fat slice count ${nfat}` };
      }
      const needed = nfat * entrySize;
      if (8 + needed > st.size) return { ok: false, error: "truncated Mach-O fat header" };
      const slices = Buffer.alloc(needed);
      const sliceRead = await handle.read(slices, 0, needed, 8);
      if (sliceRead.bytesRead < needed) return { ok: false, error: "truncated Mach-O fat slice table" };
      for (let i = 0; i < nfat; i += 1) {
        const offset = i * entrySize;
        const cpuType = isFatBe ? slices.readUInt32BE(offset) : slices.readUInt32LE(offset);
        if (cpuType === MACHO_CPU_TYPE_ARM64) return { ok: true, format: "fat" };
      }
      return { ok: false, error: "Mach-O fat universal binary does not contain an arm64 slice" };
    }

    return { ok: false, error: `unrecognized Mach-O magic 0x${magicBe.toString(16).padStart(8, "0")}` };
  } finally {
    await handle.close();
  }
}

export function publicKeyPemSha256(publicKeyRaw: string): string {
  const pem = rt.normalizeEd25519PublicKeyPem(publicKeyRaw);
  return createHash("sha256").update(pem, "utf8").digest("hex");
}

export async function readBundledPublicKeySha256(keyPath: string): Promise<BundledPublicKeyResult> {
  let st;
  try {
    st = await lstat(keyPath);
  } catch (error) {
    const err = error as NodeJS.ErrnoException;
    if (err.code === "ENOENT") return { present: false };
    throw error;
  }
  if (st.isSymbolicLink() || !st.isFile()) {
    throw new Error(`Bundled release public key must be a regular non-symlink file: ${keyPath}`);
  }
  const pem = rt.normalizeEd25519PublicKeyPem(await readFile(keyPath, "utf8"));
  const sha256 = createHash("sha256").update(pem, "utf8").digest("hex");
  return { present: true, pem, sha256 };
}

export function validateLinuxDesktopEntryExec(
  desktopContent: string,
  channel?: ReleaseChannel,
): string | null {
  let execLine: string | undefined;
  for (const rawLine of desktopContent.split(/\r?\n/u)) {
    const trimmed = rawLine.trim();
    if (trimmed.startsWith("Exec=")) {
      execLine = trimmed.slice("Exec=".length).trim();
      break;
    }
  }
  if (execLine === undefined || execLine.length === 0) {
    return "missing Exec= entry in .desktop file";
  }
  const firstToken = (execLine.split(/\s+/u)[0] ?? "").replace(/^"+|"+$/gu, "");
  const cmdBase = basename(firstToken);
  const allowed =
    channel === "nightly"
      ? ["goat2-desktop-nightly.sh", "goat2-desktop-nightly"]
      : channel === "stable"
        ? ["goat2-desktop.sh", "goat2-desktop"]
        : ["goat2-desktop.sh", "goat2-desktop-nightly.sh", "goat2-desktop", "goat2-desktop-nightly"];
  if (!allowed.includes(cmdBase)) {
    return `invalid .desktop Exec= command ${JSON.stringify(firstToken)} (expected one of ${allowed.join(", ")})`;
  }
  return null;
}

export function validateHostVersionStdout(stdout: string, expectedVersion: string): string | null {
  let parsed: unknown;
  try {
    parsed = JSON.parse(stdout);
  } catch {
    return `invalid JSON from goat2-host version: ${JSON.stringify(stdout.trim())}`;
  }
  if (!isPlainObject(parsed) || typeof parsed["version"] !== "string") {
    return `goat2-host version output missing string version field: ${JSON.stringify(stdout.trim())}`;
  }
  if (parsed["version"] !== expectedVersion) {
    return `goat2-host version mismatch (expected ${expectedVersion}, got ${parsed["version"]})`;
  }
  return null;
}

export async function inspectLinuxDesktopTree(params: {
  readonly extractRoot: string;
  readonly appRoot: string;
  readonly label: string;
  readonly channel: ReleaseChannel;
  readonly arch: CrossArch;
  readonly problems: string[];
  readonly checks: string[];
}): Promise<{ readonly bundledPublicKeySha256: string | null; readonly smokeReady: boolean; readonly penOk: boolean; readonly penRustOk: boolean }> {
  const { extractRoot, appRoot, label, channel, arch, problems, checks } = params;
  const escapes = await rt.findSymlinkEscapes(extractRoot);
  if (escapes.length > 0) problems.push(`${label}: symlink escape detected: ${escapes.join(", ")}`);
  else checks.push(`${label}: zero symlink escapes`);
  const dsyms = await rt.findDsymEntries(extractRoot);
  if (dsyms.length > 0) problems.push(`${label}: contains forbidden .dSYM entries: ${dsyms.join(", ")}`);
  else checks.push(`${label}: zero .dSYM`);

  const expectedExe = channel === "nightly" ? "goat2-desktop-nightly" : "goat2-desktop";
  const exeElf = await inspectElfArch(join(appRoot, expectedExe));
  if (!exeElf.ok) problems.push(`${label}: ${expectedExe}: ${exeElf.error}`);
  else if (exeElf.arch !== arch) {
    problems.push(`${label}: ${expectedExe}: ELF arch mismatch (expected ${arch}, got ${exeElf.arch})`);
  } else checks.push(`${label}: ${expectedExe} ELF arch (${exeElf.arch})`);

  const asarSt = await statRegularNonSymlink(join(appRoot, "resources", "app.asar"));
  if (!asarSt.ok || asarSt.size === 0) problems.push(`${label}: missing or empty resources/app.asar`);
  else checks.push(`${label}: resources/app.asar`);

  let desktopFiles: string[] = [];
  try {
    desktopFiles = (await readdir(appRoot, { withFileTypes: true }))
      .filter((e) => e.name.endsWith(".desktop") && e.isFile() && !e.isSymbolicLink())
      .map((e) => e.name);
  } catch {
    problems.push(`${label}: missing extracted application root directory`);
  }
  const expectedWrapper = channel === "nightly" ? "goat2-desktop-nightly.sh" : "goat2-desktop.sh";
  const wrapperSt = await statRegularNonSymlink(join(appRoot, expectedWrapper));
  if (!wrapperSt.ok || wrapperSt.size === 0) problems.push(`${label}: missing or empty ${expectedWrapper}`);
  else checks.push(`${label}: ${expectedWrapper}`);

  if (desktopFiles.length === 0) {
    problems.push(`${label}: missing .desktop entry`);
  } else {
    for (const df of desktopFiles) {
      const err = validateLinuxDesktopEntryExec(await readFile(join(appRoot, df), "utf8"), channel);
      if (err !== null) problems.push(`${label}: ${df}: ${err}`);
      else checks.push(`${label}: ${df} Exec entry`);
    }
  }

  let hostOk = false;
  let cliOk = false;
  let penOk = false;
  let penRustOk = false;
  // The Pen 2 node under both its names, beside goat2-host where the host looks for goat2-pen-rust first.
  const penBins: readonly string[] = rt.GOAT2_PEN_BINARIES;
  for (const bin of [...rt.GOAT2_CLI_BINARIES, "hc", ...penBins, rt.GOAT2_SANDBOX_BINARY, rt.GOAT2_ASIDE_ACP_BINARY, "libonnxruntime.so"]) {
    const binPath = join(appRoot, "resources", "bin", bin);
    const elf = await inspectElfArch(binPath);
    if (!elf.ok) problems.push(`${label}: resources/bin/${bin}: ${elf.error}`);
    else if (elf.arch !== arch) {
      problems.push(`${label}: resources/bin/${bin}: ELF arch mismatch (expected ${arch}, got ${elf.arch})`);
    } else {
      let executable = true;
      if (bin === "hc" || bin === rt.GOAT2_SANDBOX_BINARY || bin === rt.GOAT2_ASIDE_ACP_BINARY || penBins.includes(bin)) {
        const st = await lstat(binPath);
        executable = (st.mode & 0o111) !== 0;
        if (!executable) problems.push(`${label}: resources/bin/${bin} is not executable`);
      }
      checks.push(`${label}: resources/bin/${bin} ELF arch (${elf.arch})`);
      if (bin === "goat2-host") hostOk = true;
      if (bin === "goat2") cliOk = true;
      if (bin === rt.GOAT2_PEN_BINARY && executable) penOk = true;
      if (bin === rt.GOAT2_PEN_RUST_BINARY && executable) penRustOk = true;
    }
  }
  if (penOk && penRustOk) await checkPenCopy(join(appRoot, "resources", "bin"), "linux", label, problems, checks);
  for (const rel of [`resources/${rt.THIRD_PARTY_NOTICES_FILE}`, "resources/herdr-core/LICENSE", "resources/herdr-core/THIRD-PARTY-NOTICES", ...rt.serverHelpersForTarget("linux", arch).flatMap((h) => [`resources/${h}/package.json`, `resources/${h}/dist/main.js`, `resources/${h}/node_modules/`]), ...rt.speechEngineEntries("linux", arch).map((e) => `resources/bin/${e}`)]) {
    const wantDir = rel.endsWith("/");
    const info = await lstat(join(appRoot, rel)).catch(() => null);
    if (info === null || info.isSymbolicLink() || (wantDir ? !info.isDirectory() : !info.isFile())) {
      problems.push(`${label}: missing desktop resource ${rel}`);
    } else checks.push(`${label}: ${rel}`);
  }
  await auditLinuxTreeElfFloors({ rootDir: appRoot, label, arch, problems, checks });

  let bundledPublicKeySha256: string | null = null;
  try {
    const keyRes = await readBundledPublicKeySha256(join(appRoot, "resources", "release-public-key.pem"));
    if (keyRes.present) {
      bundledPublicKeySha256 = keyRes.sha256;
      checks.push(`${label}: resources/release-public-key.pem valid`);
    }
  } catch (error) {
    problems.push(
      `${label}: invalid resources/release-public-key.pem: ${error instanceof Error ? error.message : String(error)}`,
    );
  }

  return { bundledPublicKeySha256, smokeReady: escapes.length === 0 && hostOk && cliOk, penOk, penRustOk };
}

/** goat2-pen in a desktop bundle's bin folder must be the bytes of goat2-pen-rust (GOAT2_PEN_BINARY). */
async function checkPenCopy(binDir: string, platform: ReleasePlatform, label: string, problems: string[], checks: string[]): Promise<void> {
  const [copy, node] = [rt.serverPenRelPath(platform), rt.serverPenRustRelPath(platform)];
  if ((await readFile(join(binDir, copy))).equals(await readFile(join(binDir, node)))) checks.push(`${label}: resources/bin/${copy} is a copy of ${node}`);
  else problems.push(`${label}: resources/bin/${copy} is not a copy of ${node}`);
}

/**
 * Runs a desktop bundle's Pen 2 node (resources/bin/goat2-pen, or `binary`: goat2-pen-rust) with `version`.
 * build-pen-rust.sh stamps GOAT2_PEN_VERSION with the release version, so anything but
 * `pen <version>` (`pen dev` is an unstamped build) is refused.
 */
export async function checkBundledPenVersion(params: {
  readonly runner: CommandRunner;
  readonly penPath: string;
  /** The file name under resources/bin (default goat2-pen). */
  readonly binary?: string;
  readonly version: string;
  readonly label: string;
  readonly problems: string[];
  readonly checks: string[];
}): Promise<void> {
  const res = await params.runner(params.penPath, ["version"]);
  const want = `pen ${params.version}`;
  const got = res.stdout.trim();
  const rel = `resources/bin/${params.binary ?? rt.GOAT2_PEN_BINARY}`;
  if (res.exitCode !== 0) params.problems.push(`${params.label}: ${rel} version failed (exit ${res.exitCode})`);
  else if (got !== want) params.problems.push(`${params.label}: ${rel} version printed ${JSON.stringify(got)}, expected ${JSON.stringify(want)}`);
  else params.checks.push(`${params.label}: ${rel} version (${want})`);
}

export async function inspectWindowsStagedAppDir(params: {
  readonly stagedAppDir: string;
  readonly channel: ReleaseChannel;
  readonly arch: CrossArch;
  readonly problems: string[];
  readonly checks: string[];
}): Promise<string | null> {
  const label = "staged-app-dir";
  const escapes = await rt.findSymlinkEscapes(params.stagedAppDir);
  if (escapes.length > 0) params.problems.push(`${label}: symlink escape detected: ${escapes.join(", ")}`);
  const dsyms = await rt.findDsymEntries(params.stagedAppDir);
  if (dsyms.length > 0) params.problems.push(`${label}: contains forbidden .dSYM entries: ${dsyms.join(", ")}`);

  const appName = params.channel === "nightly" ? "GOAT 2 (Nightly)" : "GOAT 2";
  const exeName = `${appName}.exe`;
  const appPe = await inspectPeMachine(join(params.stagedAppDir, exeName));
  if (!appPe.ok) params.problems.push(`${label}: ${exeName}: ${appPe.error}`);
  else if (appPe.machine !== params.arch) {
    params.problems.push(`${label}: ${exeName}: PE arch mismatch (expected ${params.arch}, got ${appPe.machine})`);
  } else params.checks.push(`${label}: ${exeName} PE arch (${appPe.machine})`);
  // #7235: Electron writes a Start Menu shortcut named after this ProductName, so "Electron" must never ship.
  // Loaded here because it needs the resedit package, and the assemble job imports this file without node_modules.
  const { windowsExeIdentityIssues } = await import("../../apps/desktop/scripts/windows-exe-identity.ts");
  const identityIssues = appPe.ok ? await windowsExeIdentityIssues(join(params.stagedAppDir, exeName), { displayName: appName }) : [];
  params.problems.push(...identityIssues.map((issue) => `${label}: ${issue}`));
  if (appPe.ok && identityIssues.length === 0) params.checks.push(`${label}: ${exeName} ProductName (${appName})`);

  const asarPath = join(params.stagedAppDir, "resources", "app.asar");
  const asarSt = await statRegularNonSymlink(asarPath);
  if (!asarSt.ok || asarSt.size === 0) params.problems.push(`${label}: missing or empty resources/app.asar`);
  else params.checks.push(`${label}: resources/app.asar`);

  for (const bin of [...rt.GOAT2_CLI_BINARIES, rt.GOAT2_ASIDE_ACP_BINARY]) {
    const exe = `${bin}.exe`;
    const exePath = join(params.stagedAppDir, "resources", "bin", exe);
    const pe = await inspectPeMachine(exePath);
    if (!pe.ok) params.problems.push(`${label}: resources/bin/${exe}: ${pe.error}`);
    else if (pe.machine !== params.arch) {
      params.problems.push(`${label}: resources/bin/${exe}: PE arch mismatch (expected ${params.arch}, got ${pe.machine})`);
    } else {
      params.checks.push(`${label}: resources/bin/${exe} PE arch (${pe.machine})`);
      await auditWindowsPeForbiddenImports({
        filePath: exePath, relLabel: `${label}: resources/bin/${exe}`, expectedMachine: params.arch,
        forbiddenDlls: WINDOWS_RUST_FORBIDDEN_HARD_IMPORTS, problems: params.problems, checks: params.checks,
      });
    }
  }
  const ortPath = join(params.stagedAppDir, "resources", "bin", "onnxruntime.dll");
  await auditWindowsPeForbiddenImports({
    filePath: ortPath, relLabel: `${label}: resources/bin/onnxruntime.dll`, expectedMachine: params.arch,
    forbiddenDlls: WINDOWS_ORT_FORBIDDEN_HARD_IMPORTS, problems: params.problems, checks: params.checks,
  });
  const hcPe = await inspectPeMachine(join(params.stagedAppDir, "resources", "bin", "hc.exe"));
  if (!hcPe.ok) params.problems.push(`${label}: resources/bin/hc.exe: ${hcPe.error}`);
  else if (hcPe.machine !== "x64") params.problems.push(`${label}: resources/bin/hc.exe: PE arch mismatch (expected x64, got ${hcPe.machine})`);
  else params.checks.push(`${label}: resources/bin/hc.exe PE arch (${hcPe.machine})`);
  // The Pen 2 node under both its names, beside goat2-host.exe where the host looks for goat2-pen-rust.exe first; built for
  // the app's arch, static CRT like goat2-host.exe.
  let pens = 0;
  for (const penExe of rt.serverPenRelPaths("windows")) {
    const penPath = join(params.stagedAppDir, "resources", "bin", penExe);
    const penPe = await inspectPeMachine(penPath);
    if (!penPe.ok) params.problems.push(`${label}: resources/bin/${penExe}: ${penPe.error}`);
    else if (penPe.machine !== params.arch) params.problems.push(`${label}: resources/bin/${penExe}: PE arch mismatch (expected ${params.arch}, got ${penPe.machine})`);
    else {
      pens += 1;
      params.checks.push(`${label}: resources/bin/${penExe} PE arch (${penPe.machine})`);
      if (penExe === rt.serverPenRustRelPath("windows")) {
        await auditWindowsPeForbiddenImports({
          filePath: penPath, relLabel: `${label}: resources/bin/${penExe}`, expectedMachine: params.arch,
          forbiddenDlls: WINDOWS_RUST_FORBIDDEN_HARD_IMPORTS, problems: params.problems, checks: params.checks,
        });
      }
    }
  }
  if (pens === 2) await checkPenCopy(join(params.stagedAppDir, "resources", "bin"), "windows", label, params.problems, params.checks);
  for (const rel of [
    // What setup puts on the user PATH.
    ...windowsCliLaunchers().map((launcher) => launcher.rel.replaceAll("\\", "/")),
    "resources/bin/conpty/conpty.dll", "resources/bin/conpty/x64/OpenConsole.exe",
    `resources/${rt.THIRD_PARTY_NOTICES_FILE}`, "resources/herdr-core/LICENSE", "resources/herdr-core/THIRD-PARTY-NOTICES/",
    ...rt.serverHelpersForTarget("windows", params.arch).flatMap((h) => [`resources/${h}/package.json`, `resources/${h}/dist/main.js`, `resources/${h}/node_modules/`]),
    ...rt.speechEngineEntries("windows", params.arch).map((e) => `resources/bin/${e}`),
  ]) {
    const wantDir = rel.endsWith("/");
    const info = await lstat(join(params.stagedAppDir, rel)).catch(() => null);
    if (info === null || info.isSymbolicLink() || (wantDir ? !info.isDirectory() : !info.isFile())) {
      params.problems.push(`${label}: missing desktop resource ${rel}`);
    } else params.checks.push(`${label}: ${rel}`);
  }

  try {
    const keyRes = await readBundledPublicKeySha256(join(params.stagedAppDir, "resources", "release-public-key.pem"));
    if (keyRes.present) {
      params.checks.push(`${label}: resources/release-public-key.pem valid`);
      return keyRes.sha256;
    }
    return null;
  } catch (error) {
    params.problems.push(
      `${label}: invalid resources/release-public-key.pem: ${error instanceof Error ? error.message : String(error)}`,
    );
    return null;
  }
}

export function isPlainObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

const AUDIO_INPUT_ENT = "com.apple.security.device.audio-input";
const DISABLE_LIB_VAL_ENT = "com.apple.security.cs.disable-library-validation";

export function checkInfoPlistProblems(
  info: Record<string, unknown>,
  expected: { readonly version: string; readonly sha: string; readonly bundleId?: string },
): string[] {
  const problems: string[] = [];
  if (expected.bundleId !== undefined && info["CFBundleIdentifier"] !== expected.bundleId) {
    problems.push(`CFBundleIdentifier mismatch (expected ${expected.bundleId}, got ${String(info["CFBundleIdentifier"])})`);
  }
  if (info["LSMinimumSystemVersion"] !== rt.MACOS_MAX_MINOS_VERSION_STRING) {
    problems.push(`LSMinimumSystemVersion must be ${rt.MACOS_MAX_MINOS_VERSION_STRING} (got ${String(info["LSMinimumSystemVersion"])})`);
  }
  if (info["CFBundleShortVersionString"] !== expected.version) {
    problems.push(`CFBundleShortVersionString mismatch (expected ${expected.version}, got ${String(info["CFBundleShortVersionString"])})`);
  }
  if (info["GOAT2Commit"] !== expected.sha) {
    problems.push(`GOAT2Commit mismatch (expected ${expected.sha}, got ${String(info["GOAT2Commit"])})`);
  }
  if (info["GOAT2Dirty"] !== false) problems.push(`GOAT2Dirty must be false (got ${String(info["GOAT2Dirty"])})`);
  const mic = info["NSMicrophoneUsageDescription"];
  if (typeof mic !== "string" || mic.trim().length === 0) problems.push("missing NSMicrophoneUsageDescription");
  const camera = info["NSCameraUsageDescription"];
  if (typeof camera !== "string" || !/iPhone or iPad/u.test(camera)) {
    problems.push("NSCameraUsageDescription must say the camera is for the screen of an iPhone or iPad");
  }
  const appleEvents = info["NSAppleEventsUsageDescription"];
  if (typeof appleEvents !== "string" || !/control other apps/u.test(appleEvents)) {
    problems.push("NSAppleEventsUsageDescription must say commands may control other apps");
  }
  return problems;
}

/** The main app executable's entitlements. Every other file in the bundle goes through checkNestedEntitlementsProblems. */
export function checkEntitlementsProblems(entitlements: Record<string, unknown>): string[] {
  const problems: string[] = [];
  if (entitlements[AUDIO_INPUT_ENT] !== true) problems.push(`missing or false ${AUDIO_INPUT_ENT}`);
  for (const key of [CAMERA_ENTITLEMENT_KEY, APPLE_EVENTS_ENTITLEMENT_KEY]) {
    if (entitlements[key] !== true) problems.push(`missing or false ${key}`);
  }
  if (DISABLE_LIB_VAL_ENT in entitlements) problems.push(`claims forbidden ${DISABLE_LIB_VAL_ENT}`);
  return problems;
}

/** Any signed file inside the app other than its main executable (file: its path in the .app): see misplacedMainOnlyKeys. */
export function checkNestedEntitlementsProblems(entitlements: Record<string, unknown>, file = ""): string[] {
  const forbidden = [...misplacedMainOnlyKeys(Object.keys(entitlements), file)];
  if (DISABLE_LIB_VAL_ENT in entitlements) forbidden.push(DISABLE_LIB_VAL_ENT);
  return forbidden.map((key) => `claims forbidden ${key}`);
}

export function validateMacZipListingEntries(
  entries: readonly string[],
  zipName: string,
  problems: string[],
): boolean {
  let hasUnsafe = entries.length === 0;
  if (entries.length === 0) problems.push(`${zipName}: archive is empty`);
  if (!entries.some((e) => /^[^/]+\.app\/Contents\/Info\.plist$/u.test(e))) {
    problems.push(`${zipName}: does not contain a top-level .app bundle`);
  }
  for (const entry of entries) {
    if (rt.isUnsafeArchiveEntryPath(entry)) { problems.push(`${zipName}: unsafe path traversal entry: ${entry}`); hasUnsafe = true; }
    if (rt.hasAppleDoubleSegment(entry)) problems.push(`${zipName}: contains AppleDouble entry: ${entry}`);
    if (rt.hasDsymPathSegment(entry)) problems.push(`${zipName}: contains forbidden .dSYM entry: ${entry}`);
  }
  return !hasUnsafe;
}

export function checkExpectedBundledKey(
  bundledPublicKeySha256: string | null,
  expectedPubSha256: string | undefined,
  problems: string[],
  checks: string[],
): void {
  if (expectedPubSha256 === undefined) return;
  if (bundledPublicKeySha256 !== expectedPubSha256) {
    problems.push(
      `bundled release-public-key.pem mismatch (expected ${expectedPubSha256}, got ${bundledPublicKeySha256 ?? "absent"})`,
    );
  } else {
    checks.push("bundled release-public-key.pem matches --expect-public-key-file");
  }
}

export function validateWindowsZipListingLines(
  lines: readonly string[],
  cliName: string,
  cliStem: string,
  problems: string[],
): boolean {
  let zipOk = lines.length > 0;
  if (lines.length === 0) problems.push(`${cliName}: zip archive is empty`);
  for (const line of lines) {
    const tab = line.indexOf("\t");
    const kind = tab > 0 ? line.slice(0, tab) : "";
    const entry = (tab > 0 ? line.slice(tab + 1) : line).replaceAll("\\", "/");
    if (kind !== "F" && kind !== "D") { problems.push(`${cliName}: contains symlink or special entry: ${entry}`); zipOk = false; }
    if (rt.isUnsafeArchiveEntryPath(entry) || /^[A-Za-z]:/u.test(entry)) { problems.push(`${cliName}: unsafe zip entry path: ${entry}`); zipOk = false; }
    if (rt.hasAppleDoubleSegment(entry)) { problems.push(`${cliName}: contains AppleDouble entry: ${entry}`); zipOk = false; }
    if (rt.hasDsymPathSegment(entry)) { problems.push(`${cliName}: contains forbidden .dSYM entry: ${entry}`); zipOk = false; }
    if (entry !== cliStem && entry !== `${cliStem}/` && !entry.startsWith(`${cliStem}/`)) {
      problems.push(`${cliName}: entry outside expected root ${cliStem}/: ${entry}`);
      zipOk = false;
    }
  }
  return zipOk;
}

export function validateLinuxDesktopTarEntries(
  entries: readonly string[],
  desktopName: string,
  desktopStem: string,
  problems: string[],
): boolean {
  let hasUnsafe = entries.length === 0;
  if (entries.length === 0) problems.push(`${desktopName}: tar archive is empty`);
  for (const entry of entries) {
    if (rt.isUnsafeArchiveEntryPath(entry)) { problems.push(`${desktopName}: unsafe archive path: ${entry}`); hasUnsafe = true; }
    if (rt.hasAppleDoubleSegment(entry)) problems.push(`${desktopName}: contains AppleDouble entry: ${entry}`);
    if (rt.hasDsymPathSegment(entry)) problems.push(`${desktopName}: contains forbidden .dSYM entry: ${entry}`);
    if (entry !== desktopStem && entry !== `${desktopStem}/` && !entry.startsWith(`${desktopStem}/`)) {
      problems.push(`${desktopName}: entry outside expected root ${desktopStem}/: ${entry}`);
      hasUnsafe = true;
    }
  }
  return !hasUnsafe;
}

export async function inspectHostBinariesArch(params: {
  readonly rootDir: string;
  readonly cliName: string;
  readonly platform: CrossPlatform;
  readonly arch: CrossArch;
  readonly binaries: readonly string[];
  readonly problems: string[];
  readonly checks: string[];
}): Promise<boolean> {
  const { rootDir, cliName, platform, arch, binaries, problems, checks } = params;
  let allOk = true;
  for (const b of binaries) {
    const binPath = join(rootDir, b);
    const st = await statRegularNonSymlink(binPath);
    if (!st.ok) { problems.push(`${cliName}: ${b}: ${st.error}`); allOk = false; continue; }
    if (platform === "linux") {
      const elf = await inspectElfArch(binPath);
      if (!elf.ok) { problems.push(`${cliName}: ${b}: ${elf.error}`); allOk = false; }
      else if (elf.arch !== arch) { problems.push(`${cliName}: ${b}: ELF arch mismatch (expected ${arch}, got ${elf.arch})`); allOk = false; }
      else checks.push(`${cliName}: ${b} ELF arch (${elf.arch})`);
    } else {
      const pe = await inspectPeMachine(binPath);
      if (!pe.ok) { problems.push(`${cliName}: ${b}: ${pe.error}`); allOk = false; }
      else if (pe.machine !== arch) { problems.push(`${cliName}: ${b}: PE arch mismatch (expected ${arch}, got ${pe.machine})`); allOk = false; }
      else {
        checks.push(`${cliName}: ${b} PE arch (${pe.machine})`);
        const impOk = await auditWindowsPeForbiddenImports({
          filePath: binPath, relLabel: `${cliName}: ${b}`, expectedMachine: arch,
          forbiddenDlls: WINDOWS_RUST_FORBIDDEN_HARD_IMPORTS, problems, checks,
        });
        if (!impOk) allOk = false;
      }
    }
  }
  return allOk;
}

export function validateReportInputsExact(
  reportName: string,
  inputs: readonly unknown[],
  expectedNames: readonly string[],
): MacVerifyInput[] {
  const validated: MacVerifyInput[] = [];
  const seen = new Set<string>();
  const expectedSet = new Set(expectedNames);
  for (const raw of inputs) {
    if (!isPlainObject(raw) || typeof raw["name"] !== "string" || typeof raw["size"] !== "number" || typeof raw["sha256"] !== "string") {
      throw new Error(`${reportName}: invalid input entry.`);
    }
    const name = rt.validateSafeAssetFileName(raw["name"]);
    const sha256 = rt.validateSha256Hex(raw["sha256"]);
    if (!Number.isSafeInteger(raw["size"]) || raw["size"] <= 0) throw new Error(`${reportName}: invalid size for ${name}.`);
    if (!expectedSet.has(name)) throw new Error(`${reportName}: unexpected extra input ${name}.`);
    if (seen.has(name)) throw new Error(`${reportName}: duplicate input ${name}.`);
    seen.add(name);
    validated.push({ name, size: raw["size"], sha256 });
  }
  for (const expected of expectedNames) {
    if (!seen.has(expected)) throw new Error(`${reportName}: missing expected input ${expected}.`);
  }
  return validated;
}

export function parseVerifyReport<T extends MacVerifyReport | PlatformVerifyReport>(
  raw: string,
  fileName: string,
  expectedMode: "mac" | "platform",
): T {
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    throw new Error(`${fileName} is not valid JSON.`);
  }
  if (!isPlainObject(parsed) || parsed["schemaVersion"] !== 1 || parsed["mode"] !== expectedMode) {
    throw new Error(`${fileName} has unexpected schemaVersion or mode.`);
  }
  if (typeof parsed["ok"] !== "boolean" || !Array.isArray(parsed["inputs"]) || !Array.isArray(parsed["problems"])) {
    throw new Error(`${fileName} is missing required fields.`);
  }
  return parsed as unknown as T;
}

export function assertCommonReportMatch(
  report: { readonly ok: boolean; readonly problems: readonly string[]; readonly version: string; readonly channel: ReleaseChannel; readonly sha: string; readonly shortSha: string },
  fileName: string,
  expected: { readonly version: string; readonly channel: ReleaseChannel; readonly sha: string; readonly shortSha: string },
): void {
  if (!report.ok || report.problems.length > 0) throw new Error(`${fileName} did not pass (ok !== true).`);
  if (report.version !== expected.version || report.channel !== expected.channel) {
    throw new Error(`${fileName} version/channel does not match assembly arguments.`);
  }
  if (report.sha !== expected.sha || report.shortSha !== expected.shortSha) {
    throw new Error(`${fileName} commit SHA does not match assembly arguments.`);
  }
}

export function extractReportBundledKeySha(
  report: { readonly bundledPublicKeySha256?: string | null },
  fileName: string,
): string | null {
  const val = report.bundledPublicKeySha256;
  if (val === undefined || val === null) return null;
  if (typeof val !== "string") throw new Error(`${fileName}: invalid bundledPublicKeySha256 field.`);
  return rt.validateSha256Hex(val);
}

export function verifyBundledKeysMatchSigningPolicy(params: {
  readonly loadedKeyReports: ReadonlyArray<{ readonly fileName: string; readonly bundledPublicKeySha256: string | null }>;
  readonly requireFeedSignature: boolean;
  readonly derivedPubSha256: string | undefined;
  readonly signingKeyEnv: string;
}): void {
  for (const rep of params.loadedKeyReports) {
    if (params.requireFeedSignature) {
      if (rep.bundledPublicKeySha256 !== params.derivedPubSha256) {
        throw new Error(
          `${rep.fileName}: bundledPublicKeySha256 (${rep.bundledPublicKeySha256 ?? "absent"}) does not match Ed25519 signing key (${String(params.derivedPubSha256)}).`,
        );
      }
    } else if (rep.bundledPublicKeySha256 !== null) {
      if (params.derivedPubSha256 === undefined) {
        throw new Error(
          `${rep.fileName}: bundles release public key (${rep.bundledPublicKeySha256}), but Ed25519 signing private key is missing in ${params.signingKeyEnv}.`,
        );
      }
      if (rep.bundledPublicKeySha256 !== params.derivedPubSha256) {
        throw new Error(
          `${rep.fileName}: bundledPublicKeySha256 (${rep.bundledPublicKeySha256}) does not match Ed25519 signing key (${params.derivedPubSha256}).`,
        );
      }
    }
  }
}

export function buildMinimalElfBuffer(arch: ElfArch): Buffer {
  const buf = Buffer.alloc(64);
  buf[0] = 0x7f;
  buf[1] = 0x45;
  buf[2] = 0x4c;
  buf[3] = 0x46;
  buf[4] = 2; // ELFCLASS64
  buf[5] = 1; // ELFDATA2LSB
  buf[6] = 1; // EV_CURRENT
  buf.writeUInt16LE(2, 16); // ET_EXEC
  buf.writeUInt16LE(arch === "x64" ? 0x3e : 0xb7, 18);
  return buf;
}

export function buildMinimalPeBuffer(arch: PeMachine): Buffer {
  return buildSyntheticPeWithImports({ machine: arch, dlls: ["KERNEL32.dll"] });
}

export function buildMinimalNsisPeBuffer(arch: PeMachine = "x86"): Buffer {
  const pe = buildMinimalPeBuffer(arch);
  const pad = Buffer.alloc(360);
  const trailer = Buffer.alloc(64);
  return Buffer.concat([pe, pad, NSIS_MAGIC, trailer]);
}

export function buildMinimalMachOBuffer(arch: "arm64" | "x64" | "universal"): Buffer {
  return buildSyntheticMachOWithBuildVersion({ arch, minos: [11, 0], dylibs: ["/usr/lib/libSystem.B.dylib"] });
}
