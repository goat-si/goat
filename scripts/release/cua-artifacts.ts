// Release artifact checks for the pinned cua-driver files (Linux: cua-driver, cua-cursor-theme and the GNOME Wayland
// helper; Windows: cua-driver.exe, cua-cursor-theme.exe, cua-driver-uia.exe) shipped beside goat2-host.
import { lstat } from "node:fs/promises";
import { join } from "node:path";
import * as rt from "./release-types.ts";
import type { CrossArch, CrossPlatform } from "./release-types.ts";
import { inspectElfArch, inspectPeMachine } from "./verify-binary-format.ts";

export async function checkRegularFile(filePath: string, label: string, item: string, problems: string[]): Promise<boolean> {
  try {
    const st = await lstat(filePath);
    if (!st.isFile() || st.isSymbolicLink()) {
      problems.push(`${label}: ${item} is not a regular file`);
      return false;
    }
    return true;
  } catch {
    problems.push(`${label}: missing ${item}`);
    return false;
  }
}

export async function verifyCuaDriverFiles(params: {
  readonly binDir: string;
  readonly label: string;
  readonly prefix: string;
  readonly platform: CrossPlatform;
  readonly arch: CrossArch;
  readonly problems: string[];
  readonly checks: string[];
  readonly includeLinuxCua?: boolean;
}): Promise<boolean> {
  const { binDir, label, prefix, platform, arch, problems, checks } = params;
  const cuaOptions = { includeLinuxCua: params.includeLinuxCua ?? rt.parseIncludeLinuxCuaEnv() };
  const binaries = new Set(rt.serverCuaDriverBinaries(platform, cuaOptions));
  let driverBinOk = false;
  for (const rel of rt.serverCuaDriverEntries(platform, cuaOptions)) {
    const full = join(binDir, rel);
    const display = prefix ? `${prefix}/${rel}` : rel;
    if (!(await checkRegularFile(full, label, display, problems))) continue;
    if (binaries.has(rel)) {
      if (platform === "linux") {
        const st = await lstat(full);
        if ((st.mode & 0o111) === 0) {
          problems.push(`${label}: ${display} is not executable`);
          continue;
        }
        const elf = await inspectElfArch(full);
        if (!elf.ok) { problems.push(`${label}: ${display}: ${elf.error}`); continue; }
        if (elf.arch !== arch) { problems.push(`${label}: ${display}: ELF arch mismatch (expected ${arch}, got ${elf.arch})`); continue; }
        checks.push(`${label}: ${display} ELF arch (${elf.arch})`);
        if (rel === "cua-driver") driverBinOk = true;
      } else {
        const pe = await inspectPeMachine(full);
        if (!pe.ok) { problems.push(`${label}: ${display}: ${pe.error}`); continue; }
        if (pe.machine !== arch) { problems.push(`${label}: ${display}: PE arch mismatch (expected ${arch}, got ${pe.machine})`); continue; }
        checks.push(`${label}: ${display} PE arch (${pe.machine})`);
        if (rel === "cua-driver.exe") driverBinOk = true;
      }
    } else {
      if (platform === "linux" && rel === "wayland-helper/install.sh") {
        const st = await lstat(full);
        if ((st.mode & 0o111) === 0) {
          problems.push(`${label}: ${display} is not executable`);
          continue;
        }
      }
      checks.push(`${label}: ${display}`);
    }
  }
  return driverBinOk;
}
