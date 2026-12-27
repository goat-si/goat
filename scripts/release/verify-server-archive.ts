// Server core archive checks for verify-release-artifacts.ts (mac, linux, windows): the pieces a headless host
// needs beside goat2-host (rt.releaseServerArchiveEntries: rt.requiredServerArchiveEntries, the Rust Pen 2 node
// and, on Linux and macOS, the sandbox launcher).
import { lstat, readFile } from "node:fs/promises";
import { join } from "node:path";
import * as rt from "./release-types.ts";
import type { CommandRunner, CrossArch, ReleasePlatform } from "./release-types.ts";
import { WINDOWS_ORT_FORBIDDEN_HARD_IMPORTS, WINDOWS_RUST_FORBIDDEN_HARD_IMPORTS, auditWindowsPeForbiddenImports } from "./verify-abi-floor.ts";
import { inspectElfArch, inspectMachOArch, inspectPeMachine, readBundledPublicKeySha256 } from "./verify-binary-format.ts";

/**
 * The server pieces of an extracted host archive (rt.releaseServerArchiveEntries): hc (+ conpty on Windows),
 * the Pen 2 nodes goat2-pen and goat2-pen-rust, ONNX Runtime (Linux/Windows), and
 * release-public-key.pem must be present as regular files or real directories, built for the target, runnable
 * (hc --version, goat2-pen version and goat2-pen-rust version printing this release's version), and
 * key-matched. The stand-ins older updaters require (rt.legacyUpdateCompatEntries) must be there too, and the retired
 * Node's must be this archive's goat2-screen-cell byte for byte and answer --version with exit code 0. Fail-closed.
 */
export async function checkServerPieces(params: {
  readonly rootDir: string; readonly cliName: string; readonly platform: ReleasePlatform; readonly arch: CrossArch;
  readonly runPrograms: boolean; readonly runner: CommandRunner; readonly problems: string[]; readonly checks: string[];
  /** The release version the Pen 2 node must report (`pen <version>`, build-pen-rust.sh --version). */
  readonly version: string;
  /** sha256 of each key the server key must equal, with where it came from. */
  readonly expectedKeys: ReadonlyArray<{ readonly sha256: string; readonly source: string }>;
}): Promise<void> {
  const { rootDir, cliName, platform, arch, problems, checks } = params;
  const already = new Set(["LICENSE", "NOTICE", "runtime-manifest.json", ...rt.GOAT2_CLI_BINARIES.flatMap((b) => [b, `${b}.exe`])]);
  const present = new Set<string>();
  for (const rel of [...rt.releaseServerArchiveEntries(platform, arch), ...rt.legacyUpdateCompatEntries(platform, arch)]) {
    if (already.has(rel)) continue;
    const wantDir = rel.endsWith("/");
    let info;
    try {
      info = await lstat(join(rootDir, rel));
    } catch {
      problems.push(`${cliName}: missing server piece ${rel}`);
      continue;
    }
    if (info.isSymbolicLink() || (wantDir ? !info.isDirectory() : !info.isFile())) {
      problems.push(`${cliName}: server piece ${rel} is not a ${wantDir ? "directory" : "regular file"}`);
      continue;
    }
    present.add(rel);
    checks.push(`${cliName}: ${rel}`);
  }
  const nodeStandInRel = rt.legacyNodeStandInRelPath(platform);
  const hcRel = rt.serverHcRelPath(platform);
  const penRels = rt.serverPenRelPaths(platform);
  const ortRel = rt.serverOrtRelPath(platform);
  let nodeStandInOk = false;
  let hcArchOk = false;
  const penArchOk = new Map<string, boolean>();

  const checkBin = async (rel: string, expectedArch: CrossArch, requireExecUnix: boolean): Promise<boolean> => {
    if (!present.has(rel)) return false;
    const binPath = join(rootDir, rel);
    if (requireExecUnix && platform !== "windows") {
      const st = await lstat(binPath);
      if ((st.mode & 0o111) === 0) { problems.push(`${cliName}: ${rel} is not executable`); return false; }
    }
    if (platform === "linux") {
      const elf = await inspectElfArch(binPath);
      if (!elf.ok) { problems.push(`${cliName}: ${rel}: ${elf.error}`); return false; }
      if (elf.arch !== expectedArch) { problems.push(`${cliName}: ${rel}: ELF arch mismatch (expected ${expectedArch}, got ${elf.arch})`); return false; }
      return true;
    }
    if (platform === "darwin") {
      const mach = await inspectMachOArch(binPath);
      if (!mach.ok) { problems.push(`${cliName}: ${rel}: ${mach.error}`); return false; }
      return true;
    }
    const pe = await inspectPeMachine(binPath);
    if (!pe.ok) { problems.push(`${cliName}: ${rel}: ${pe.error}`); return false; }
    if (pe.machine !== expectedArch) { problems.push(`${cliName}: ${rel}: PE arch mismatch (expected ${expectedArch}, got ${pe.machine})`); return false; }
    return true;
  };

  nodeStandInOk = await checkBin(nodeStandInRel, arch, true);
  if (nodeStandInOk) {
    const source = rt.legacyNodeStandInSource(platform);
    const sourceBytes = await readFile(join(rootDir, source)).catch(() => null);
    if (sourceBytes === null || !sourceBytes.equals(await readFile(join(rootDir, nodeStandInRel)))) {
      problems.push(`${cliName}: ${nodeStandInRel} is not a copy of ${source}: server archives ship no Node runtime, only the stand-in older updaters require`);
      nodeStandInOk = false;
    } else checks.push(`${cliName}: ${nodeStandInRel} is a copy of ${source}`);
  }
  // Windows herdr-core 0.1.22 ships x64 only (native on x64, Windows 11 ARM64 emulation on arm64).
  hcArchOk = await checkBin(hcRel, platform === "windows" ? "x64" : arch, true);
  for (const penRel of penRels) penArchOk.set(penRel, await checkBin(penRel, arch, true));
  for (const rel of rt.serverSandboxRelPaths(platform)) await checkBin(rel, arch, true);
  const asideAcpRel = rt.serverAsideAcpRelPath(platform);
  const asideAcpOk = await checkBin(asideAcpRel, arch, true);
  // goat2-pen-rust.exe and aside-acp.exe are Rust binaries like goat2-host.exe: static CRT, the same forbidden hard imports.
  const penRustRel = rt.serverPenRustRelPath(platform);
  const penRel = rt.serverPenRelPath(platform);
  if (penArchOk.get(penRel) === true && penArchOk.get(penRustRel) === true) {
    if ((await readFile(join(rootDir, penRel))).equals(await readFile(join(rootDir, penRustRel)))) checks.push(`${cliName}: ${penRel} is a copy of ${penRustRel}`);
    else problems.push(`${cliName}: ${penRel} is not a copy of ${penRustRel}`);
  }
  if (platform === "windows" && penArchOk.get(penRustRel) === true) {
    await auditWindowsPeForbiddenImports({
      filePath: join(rootDir, penRustRel), relLabel: `${cliName}: ${penRustRel}`, expectedMachine: arch,
      forbiddenDlls: WINDOWS_RUST_FORBIDDEN_HARD_IMPORTS, problems, checks,
    });
  }
  if (platform === "windows" && asideAcpOk) {
    await auditWindowsPeForbiddenImports({
      filePath: join(rootDir, asideAcpRel), relLabel: `${cliName}: ${asideAcpRel}`, expectedMachine: arch,
      forbiddenDlls: WINDOWS_RUST_FORBIDDEN_HARD_IMPORTS, problems, checks,
    });
  }
  if (ortRel !== null && present.has(ortRel)) {
    const ortOk = await checkBin(ortRel, arch, false);
    if (ortOk && platform === "windows") {
      await auditWindowsPeForbiddenImports({
        filePath: join(rootDir, ortRel), relLabel: `${cliName}: ${ortRel}`, expectedMachine: arch,
        forbiddenDlls: WINDOWS_ORT_FORBIDDEN_HARD_IMPORTS, problems, checks,
      });
    }
  }

  if (params.runPrograms && nodeStandInOk) {
    // What every updater up to 0.1.0-nightly.20261226.4 runs before it accepts the archive.
    const res = await params.runner(join(rootDir, nodeStandInRel), ["--version"]);
    if (res.exitCode !== 0) problems.push(`${cliName}: ${nodeStandInRel} --version failed (exit ${res.exitCode}); older hosts would refuse this update`);
    else checks.push(`${cliName}: ${nodeStandInRel} --version (${res.stdout.trim() || "ok"})`);
  }
  if (params.runPrograms && hcArchOk) {
    const res = await params.runner(join(rootDir, hcRel), ["--version"]);
    if (res.exitCode !== 0) problems.push(`${cliName}: ${hcRel} --version failed (exit ${res.exitCode})`);
    else checks.push(`${cliName}: ${hcRel} --version (${res.stdout.trim() || "ok"})`);
  }
  for (const penRel of penRels) {
    if (!params.runPrograms || penArchOk.get(penRel) !== true) continue;
    const want = `pen ${params.version}`;
    const res = await params.runner(join(rootDir, penRel), ["version"]);
    const got = res.stdout.trim();
    if (res.exitCode !== 0) problems.push(`${cliName}: ${penRel} version failed (exit ${res.exitCode})`);
    else if (got !== want) problems.push(`${cliName}: ${penRel} version printed ${JSON.stringify(got)}, expected ${JSON.stringify(want)}`);
    else checks.push(`${cliName}: ${penRel} version (${want})`);
  }
  if (present.has("release-public-key.pem")) {
    let keySha256: string | null = null;
    try {
      const res = await readBundledPublicKeySha256(join(rootDir, "release-public-key.pem"));
      keySha256 = res.present ? res.sha256 : null;
    } catch (error) {
      problems.push(`${cliName}: release-public-key.pem is not a valid Ed25519 public key: ${error instanceof Error ? error.message : String(error)}`);
    }
    if (keySha256 !== null) {
      const mismatched = params.expectedKeys.filter((key) => key.sha256 !== keySha256);
      for (const key of mismatched) problems.push(`${cliName}: release-public-key.pem differs from ${key.source}`);
      if (mismatched.length === 0) {
        const sources = params.expectedKeys.map((key) => key.source);
        checks.push(`${cliName}: release-public-key.pem${sources.length > 0 ? ` (= ${sources.join(", ")})` : ""}`);
      }
    }
  }
}
