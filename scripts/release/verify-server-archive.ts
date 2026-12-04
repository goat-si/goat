// Server core archive checks for verify-release-artifacts.ts (platform verification): the pieces a headless host
// needs beside goat2-host (rt.requiredServerArchiveEntries).
import { lstat } from "node:fs/promises";
import { join } from "node:path";
import * as rt from "./release-types.ts";
import type { CommandRunner, CrossArch, CrossPlatform } from "./release-types.ts";
import { inspectElfArch, inspectPeMachine } from "./verify-binary-format.ts";

/**
 * The server pieces of an extracted host archive (rt.requiredServerArchiveEntries): every helper tree, the bundled Node
 * and hc must be present as regular files or real directories, Node and hc must be built for the target, and the
 * bundled Node must be the pinned version. A missing piece is a problem, never a skip.
 */
export async function checkServerPieces(params: {
  readonly rootDir: string; readonly cliName: string; readonly platform: CrossPlatform; readonly arch: CrossArch;
  readonly runNode: boolean; readonly runner: CommandRunner; readonly problems: string[]; readonly checks: string[];
}): Promise<void> {
  const { rootDir, cliName, platform, arch, problems, checks } = params;
  const already = new Set(["LICENSE", "NOTICE", "runtime-manifest.json", ...rt.GOAT2_CLI_BINARIES.flatMap((b) => [b, `${b}.exe`])]);
  const present = new Set<string>();
  for (const rel of rt.requiredServerArchiveEntries(platform, arch)) {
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
  const nodeRel = rt.serverNodeRelPath(platform);
  const executables = [nodeRel, ...(present.has("hc") ? ["hc"] : [])].filter((rel) => present.has(rel));
  let archOk = true;
  for (const rel of executables) {
    const path = join(rootDir, rel);
    if (platform === "linux") {
      const elf = await inspectElfArch(path);
      if (!elf.ok) { problems.push(`${cliName}: ${rel}: ${elf.error}`); archOk = false; }
      else if (elf.arch !== arch) { problems.push(`${cliName}: ${rel}: ELF arch mismatch (expected ${arch}, got ${elf.arch})`); archOk = false; }
    } else {
      const pe = await inspectPeMachine(path);
      if (!pe.ok) { problems.push(`${cliName}: ${rel}: ${pe.error}`); archOk = false; }
      else if (pe.machine !== arch) { problems.push(`${cliName}: ${rel}: PE arch mismatch (expected ${arch}, got ${pe.machine})`); archOk = false; }
    }
  }
  if (params.runNode && archOk && present.has(nodeRel)) {
    const want = `v${rt.GOAT2_SERVER_NODE_VERSION}`;
    const res = await params.runner(join(rootDir, nodeRel), ["--version"]);
    const got = res.stdout.trim();
    if (res.exitCode !== 0) problems.push(`${cliName}: ${nodeRel} --version failed (exit ${res.exitCode})`);
    else if (got !== want) problems.push(`${cliName}: ${nodeRel} --version printed ${got}, expected ${want}`);
    else checks.push(`${cliName}: ${nodeRel} --version (${want})`);
  }
}
