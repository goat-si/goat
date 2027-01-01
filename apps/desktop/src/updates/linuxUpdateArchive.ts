// Linux half of the in-place update: finds the installed AppImage or release folder, and checks an archive's entries and
// the new executable's architecture.
import { basename, dirname, isAbsolute } from "node:path";
import type { InPlaceUpdateDeps } from "./prepareInPlaceUpdate.ts";
import { rawFs } from "./rawFs.ts";
import { assertUpdateWritable, fail } from "./updateTree.ts";

// Real files only: the Electron ASAR hook would turn app.asar into a folder (rawFs.ts).
const { lstat, open, realpath } = rawFs;

export async function validateLinuxArchive(deps: InPlaceUpdateDeps, archive: string): Promise<void> {
  const options = ["-P", "--quoting-style=escape"];
  const names = (await deps.execFile("tar", ["-tzf", archive, ...options])).stdout.trimEnd().split("\n");
  const kinds = (await deps.execFile("tar", ["-tvzf", archive, ...options])).stdout.trimEnd().split("\n");
  const safe = (name: string) =>
    name.length > 0 && !name.startsWith("/") && !name.includes("\\") && !name.split("/").includes("..");
  if (names.length !== kinds.length || names.some((name) => !safe(name))) fail("unsafe update archive entry");
  for (const [i, line] of kinds.entries()) {
    if (line.startsWith("-") || line.startsWith("d")) continue;
    const marker = `${names[i]} -> `;
    const index = line.indexOf(marker);
    if (!line.startsWith("l") || index < 0 || line.indexOf(marker, index + 1) !== -1 || !safe(line.slice(index + marker.length))) {
      fail("unsafe update archive entry");
    }
  }
}

/** L1: Verify ELF e_machine matches target architecture when the executable is an ELF binary. */
export async function assertLinuxElfArch(exePath: string, expectedArch: string): Promise<void> {
  const handle = await open(exePath, "r");
  const header = Buffer.alloc(20);
  try {
    const { bytesRead } = await handle.read(header, 0, 20, 0);
    if (bytesRead < 20) return;
  } finally {
    await handle.close();
  }
  // Not an ELF binary (e.g., shell wrapper or plain-text test stub).
  if (header[0] !== 0x7f || header[1] !== 0x45 || header[2] !== 0x4c || header[3] !== 0x46) return;
  const littleEndian = header[5] !== 2;
  const eMachine = littleEndian ? header.readUInt16LE(18) : header.readUInt16BE(18);
  const expectedMachine = expectedArch === "x64" ? 0x3e : expectedArch === "arm64" ? 0xb7 : null;
  if (expectedMachine !== null && eMachine !== expectedMachine) {
    fail(`the update executable architecture (ELF e_machine=0x${eMachine.toString(16)}) does not match ${expectedArch}`);
  }
}

export async function resolveLinuxTarballTarget(execPath: string): Promise<{ readonly targetDir: string; readonly exeName: string }> {
  let info: Awaited<ReturnType<typeof lstat>>;
  try {
    info = await lstat(execPath);
  } catch {
    return fail("the running executable was not found");
  }
  if (info.isSymbolicLink() || !info.isFile()) fail("the running executable is a symlink or not a file");
  const real = await realpath(execPath);
  const exeName = basename(real);
  if (exeName !== "goat2-desktop" && exeName !== "goat2-desktop-nightly") {
    fail("GOAT is not running from an unpacked release folder, so it cannot replace itself");
  }
  const targetDir = dirname(real);
  const dirInfo = await lstat(targetDir);
  if (dirInfo.isSymbolicLink() || !dirInfo.isDirectory()) fail("the app folder is a symlink");
  // L2: Reject mount-point targetDir (cannot exchange across mounts).
  const parentInfo = await lstat(dirname(targetDir));
  if (dirInfo.dev !== parentInfo.dev) {
    fail("the app folder is a mount point and cannot be replaced atomically");
  }
  await assertUpdateWritable(dirname(targetDir));
  await assertUpdateWritable(targetDir);
  return { targetDir, exeName };
}

export async function resolveAppImageTarget(appImage: string | undefined, appDir?: string): Promise<string> {
  if (typeof appImage !== "string" || !isAbsolute(appImage)) {
    fail("GOAT is not running as an AppImage, so it cannot replace itself");
  }
  if (typeof appDir === "string" && appDir.length > 0 && !isAbsolute(appDir)) {
    fail("invalid AppImage mount directory");
  }
  let info: Awaited<ReturnType<typeof lstat>>;
  try {
    info = await lstat(appImage);
  } catch {
    return fail("the running AppImage was not found");
  }
  if (info.isSymbolicLink() || !info.isFile()) fail("the running AppImage is a symlink or not a file");
  await assertUpdateWritable(dirname(appImage));
  await assertUpdateWritable(appImage);
  return appImage;
}
