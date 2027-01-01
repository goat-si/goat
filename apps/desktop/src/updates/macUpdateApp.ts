// macOS half of the in-place update: finds the installed app, takes the new one out of its DMG or ZIP, and checks its
// identity, version and code signature against the installed app.
import { basename, dirname, join } from "node:path";
import type { ExecFileResult, InPlaceUpdateDeps, InPlaceUpdateRequest } from "./prepareInPlaceUpdate.ts";
import { rawFs } from "./rawFs.ts";
import { UpdateDiagnostic } from "./UpdateDiagnostic.ts";
import { isMacAppTranslocatedPath } from "./updateInstallation.ts";
import { parsePlist } from "./updateLeftovers.ts";
import { assertTreeContained, assertUpdateWritable, fail, findSingleTopLevel } from "./updateTree.ts";

// Real files only: the Electron ASAR hook would turn app.asar into a folder (rawFs.ts).
const { lstat, mkdir, realpath } = rawFs;

async function readBundleId(deps: InPlaceUpdateDeps, appPath: string): Promise<string> {
  let out: ExecFileResult;
  try {
    out = await deps.execFile("plutil", ["-extract", "CFBundleIdentifier", "raw", "-o", "-", join(appPath, "Contents", "Info.plist")]);
  } catch {
    return fail("could not read the bundle identifier of " + basename(appPath));
  }
  const id = out.stdout.trim();
  if (id.length === 0) fail("the bundle identifier of " + basename(appPath) + " is empty");
  return id;
}

async function readShortVersion(deps: InPlaceUpdateDeps, appPath: string): Promise<string> {
  let out: ExecFileResult;
  try {
    out = await deps.execFile("plutil", ["-extract", "CFBundleShortVersionString", "raw", "-o", "-", join(appPath, "Contents", "Info.plist")]);
  } catch {
    return fail("could not read the version of " + basename(appPath));
  }
  return out.stdout.trim();
}

interface MacCodesignInfo {
  readonly teamId: string | null;
  readonly requirement: string | null;
  readonly cdHash: string | null;
}

/** M2: Reads TeamIdentifier, designated requirement, and CDHash in ONE codesign -d -r- --verbose=2 call. */
async function readMacCodesignInfo(deps: InPlaceUpdateDeps, appPath: string): Promise<MacCodesignInfo> {
  try {
    const out = await deps.execFile("codesign", ["-d", "-r-", "--verbose=2", appPath]);
    const text = out.stderr + "\n" + out.stdout;
    const teamRaw = /^TeamIdentifier=(.+)$/mu.exec(text)?.[1]?.trim();
    const teamId = teamRaw === undefined || teamRaw.length === 0 || teamRaw === "not set" ? null : teamRaw;
    const reqRaw = /^designated => (.+)$/mu.exec(text)?.[1]?.trim();
    const requirement = reqRaw === undefined || reqRaw.length === 0 ? null : reqRaw;
    const cdHashRaw = /^CDHash=([0-9a-f]+)$/imu.exec(text)?.[1]?.trim();
    const cdHash = cdHashRaw === undefined || cdHashRaw.length === 0 ? null : cdHashRaw;
    return { teamId, requirement, cdHash };
  } catch {
    return { teamId: null, requirement: null, cdHash: null };
  }
}

export async function resolveMacTarget(bundlePath: string | null | undefined): Promise<string> {
  if (typeof bundlePath !== "string" || !bundlePath.endsWith(".app")) {
    fail("GOAT is not running from an .app bundle, so it cannot replace itself");
  }
  if (isMacAppTranslocatedPath(bundlePath)) throw new UpdateDiagnostic("updateInstallTranslocated");
  let info: Awaited<ReturnType<typeof lstat>>;
  try {
    info = await lstat(bundlePath);
  } catch {
    return fail("the installed app was not found");
  }
  if (info.isSymbolicLink() || !info.isDirectory()) fail("the installed app is a symlink or not a folder");
  const target = await realpath(bundlePath);
  if (!target.endsWith(".app")) fail("the installed app resolves outside an .app bundle");
  await assertUpdateWritable(dirname(target));
  await assertUpdateWritable(target);
  const contentsPath = join(target, "Contents");
  const contentsStat = await lstat(contentsPath).catch((err) => {
    if ((err as NodeJS.ErrnoException)?.code === "ENOENT") return null;
    throw err;
  });
  if (contentsStat !== null) {
    await assertUpdateWritable(contentsPath);
  }
  return target;
}

function extractMountPointFromAttachPlist(xml: string): string | null {
  const root = parsePlist(xml);
  if (typeof root !== "object" || root === null || Array.isArray(root)) return null;
  const entities = (root as Record<string, unknown>)["system-entities"];
  if (!Array.isArray(entities)) return null;
  for (const entity of entities) {
    if (typeof entity !== "object" || entity === null || Array.isArray(entity)) continue;
    const mp = (entity as Record<string, unknown>)["mount-point"];
    if (typeof mp === "string" && mp.length > 0) return mp;
  }
  return null;
}

export async function stageMacApp(
  request: InPlaceUpdateRequest,
  deps: InPlaceUpdateDeps,
  stagingDir: string,
  method: "mac-dmg" | "mac-zip",
): Promise<string> {
  const isAppName = (name: string) => name.endsWith(".app") && !name.startsWith(".");
  if (method === "mac-zip") {
    request.onStagingPhase?.("extracting");
    const extractDir = join(stagingDir, "x");
    await mkdir(extractDir, { mode: 0o700 });
    try {
      await deps.execFile("ditto", ["-xk", request.downloadedFile, extractDir]);
    } catch {
      fail("could not unpack the update archive");
    }
    return findSingleTopLevel(extractDir, isAppName, ".app bundle");
  }
  request.onStagingPhase?.("mounting");
  const mountRoot = join(stagingDir, "mnt");
  const copyDir = join(stagingDir, "x");
  await mkdir(mountRoot, { mode: 0o700 });
  await mkdir(copyDir, { mode: 0o700 });
  let mountDir = mountRoot;
  try {
    const attachOut = await deps.execFile("hdiutil", [
      "attach",
      "-nobrowse",
      "-readonly",
      "-noautoopen",
      "-noverify",
      "-mountrandom",
      mountRoot,
      "-plist",
      request.downloadedFile,
    ]);
    const parsedMount = extractMountPointFromAttachPlist(attachOut.stdout);
    if (parsedMount !== null) mountDir = parsedMount;
  } catch {
    fail("could not open the update disk image");
  }
  try {
    request.onStagingPhase?.("extracting");
    const mountedApp = await findSingleTopLevel(mountDir, isAppName, ".app bundle");
    const staged = join(copyDir, basename(mountedApp));
    try {
      await deps.execFile("ditto", [mountedApp, staged]);
    } catch {
      fail("could not copy the app out of the update disk image");
    }
    return staged;
  } finally {
    let detached = true;
    try {
      await deps.execFile("hdiutil", ["detach", mountDir]);
    } catch {
      detached = await deps.execFile("hdiutil", ["detach", "-force", mountDir]).then(() => true, () => false);
    }
    if (!detached) fail("could not eject the update disk image");
  }
}

/**
 * M2: Single-pass `codesign --verify --deep --strict -R=<req>` (eliminating the duplicate full walk).
 * Enforces Team ID match (plus strict expectedTeamId pin when provided) and designated requirement.
 */
export async function verifyMacApp(
  request: InPlaceUpdateRequest,
  deps: InPlaceUpdateDeps,
  targetPath: string,
  stagedApp: string,
): Promise<{ readonly cdHash?: string }> {
  request.onStagingPhase?.("verifying_signature");
  await assertTreeContained(stagedApp);
  const stagedId = await readBundleId(deps, stagedApp);
  const currentId = await readBundleId(deps, targetPath);
  if (stagedId !== currentId || (request.expectedBundleId !== undefined && stagedId !== request.expectedBundleId)) {
    fail("the update is for " + stagedId + ", but this app is " + currentId);
  }
  if (request.expectedVersion !== undefined) {
    const stagedVersion = await readShortVersion(deps, stagedApp);
    if (stagedVersion !== request.expectedVersion) {
      fail("the update reports version " + stagedVersion + ", but " + request.expectedVersion + " was offered");
    }
  }
  if (!request.isPackaged) return {};
  const currentSig = await readMacCodesignInfo(deps, targetPath);
  if (currentSig.teamId === null) {
    fail("this app has no signing team, so an update cannot be checked against it");
  }
  if (request.expectedTeamId !== undefined && currentSig.teamId !== request.expectedTeamId) {
    fail("this app's signing team does not match the expected release team");
  }
  if (currentSig.requirement === null) {
    fail("could not read the designated requirement of this app");
  }
  const stagedSig = await readMacCodesignInfo(deps, stagedApp);
  if (stagedSig.teamId !== currentSig.teamId) {
    fail("the update is signed by a different developer than this app");
  }
  // Single deep+strict codesign verify that validates signature integrity AND designated requirement together.
  try {
    await deps.execFile("codesign", ["--verify", "--deep", "--strict", "-R=" + currentSig.requirement, stagedApp]);
  } catch {
    fail("the update code signature is invalid or does not meet the designated requirement of this app");
  }
  return stagedSig.cdHash ? { cdHash: stagedSig.cdHash } : {};
}
