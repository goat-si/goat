import { execFile as nodeExecFile } from "node:child_process";
import { lstat, readdir, readFile, realpath, rename, rm } from "node:fs/promises";
import { basename, dirname, join, resolve, sep } from "node:path";
import type { InPlaceUpdateDeps } from "./applyVerifiedUpdate.ts";

/**
 * Cleanup of what earlier update attempts left behind on disk: disk images still attached from the update cache or
 * from a staging folder, and staging folders no helper owns. Every detach is limited to images that come from the
 * update cache or are mounted inside the updates folder; any other image on the machine (a person's own .dmg in
 * ~/Downloads) is never touched.
 *
 * Loaded lazily (desktopUpdateBackend sweepLeftovers, applyVerifiedUpdate), so app startup does not pay for it.
 */

export const STAGING_PREFIX = "staging-";
export const HELPER_PID_FILENAME = "helper.pid";
/** The swap helper's journal for its two-rename fallback: lines target, backup, new (applyVerifiedUpdate.ts). */
export const SWAP_JOURNAL_PREFIX = "swap-journal-";
/** A staging folder this old, with no live helper, belongs to an attempt that ended (install-time sweep). */
export const STALE_STAGING_MS = 60 * 60 * 1000;

export type LeftoverDeps = Pick<InPlaceUpdateDeps, "execFile">;

export interface AttachedImage {
  readonly imagePath: string;
  readonly devEntries: readonly string[];
  readonly mountPoints: readonly string[];
}

/** Staging folders this process is filling right now: no sweep detaches or removes anything inside them. */
const stagingInUse = new Set<string>();

/**
 * Marks a staging folder as in use before it exists, under every form of its path (as given and through the real
 * path of its parent: hdiutil reports /private/var where the app said /var); the returned function releases it.
 */
export async function claimStagingDir(dir: string): Promise<() => void> {
  const keys = [resolve(dir)];
  const realParent = await realpath(dirname(resolve(dir))).catch(() => null);
  if (realParent !== null) keys.push(join(realParent, basename(dir)));
  for (const key of keys) stagingInUse.add(key);
  return () => {
    for (const key of keys) stagingInUse.delete(key);
  };
}

async function stagingClaimed(dir: string): Promise<boolean> {
  return (await pathForms(dir)).some((form) => stagingInUse.has(form));
}

function isInside(child: string, root: string): boolean {
  const prefix = root.endsWith(sep) ? root : root + sep;
  return child === root || child.startsWith(prefix);
}

/** The folder as given and its real path (hdiutil reports the path it attached, /var and /private/var differ). */
async function pathForms(dir: string): Promise<readonly string[]> {
  const given = resolve(dir);
  const real = await realpath(given).catch(() => given);
  return real === given ? [given] : [given, real];
}

function insideAny(path: string, roots: readonly string[]): boolean {
  const full = resolve(path);
  return roots.some((root) => isInside(full, root));
}

type PlistValue = string | number | boolean | PlistValue[] | { [key: string]: PlistValue };

const XML_ENTITIES: Readonly<Record<string, string>> = { amp: "&", lt: "<", gt: ">", quot: '"', apos: "'" };

function decodeXmlText(text: string): string {
  return text.replace(/&(#x[0-9a-fA-F]+|#[0-9]+|[a-z]+);/gu, (whole, entity: string) => {
    if (entity.startsWith("#x")) return String.fromCodePoint(Number.parseInt(entity.slice(2), 16));
    if (entity.startsWith("#")) return String.fromCodePoint(Number.parseInt(entity.slice(1), 10));
    return XML_ENTITIES[entity] ?? whole;
  });
}

interface PlistToken {
  readonly kind: "open" | "close" | "empty" | "text";
  readonly value: string;
}

function tokenizePlist(xml: string): PlistToken[] {
  const body = xml.replace(/<\?[\s\S]*?\?>/gu, "").replace(/<!--[\s\S]*?-->/gu, "").replace(/<!DOCTYPE[^>]*>/gu, "");
  const tokens: PlistToken[] = [];
  for (const match of body.matchAll(/<(\/?)([A-Za-z]+)[^>]*?(\/?)>|([^<]+)/gu)) {
    if (match[4] !== undefined) {
      tokens.push({ kind: "text", value: match[4] });
    } else {
      const name = match[2] as string;
      tokens.push({ kind: match[1] === "/" ? "close" : match[3] === "/" ? "empty" : "open", value: name });
    }
  }
  return tokens;
}

/** A small XML property list reader for hdiutil info -plist (dict, array, key, string, integer, real, true, false). */
export function parsePlist(xml: string): PlistValue | undefined {
  const tokens = tokenizePlist(xml).filter((token) => token.kind !== "text" || token.value.trim().length > 0);
  let index = 0;
  const textUntilClose = (name: string): string => {
    let out = "";
    while (index < tokens.length) {
      const token = tokens[index++] as PlistToken;
      if (token.kind === "close" && token.value === name) return decodeXmlText(out);
      if (token.kind === "text") out += token.value;
    }
    return decodeXmlText(out);
  };
  const readValue = (): PlistValue | undefined => {
    const token = tokens[index++];
    if (token === undefined) return undefined;
    if (token.kind === "empty") {
      if (token.value === "true") return true;
      if (token.value === "false") return false;
      if (token.value === "array") return [];
      if (token.value === "dict") return {};
      return "";
    }
    if (token.kind !== "open") return readValue();
    switch (token.value) {
      case "plist":
        return readValue();
      case "dict": {
        const dict: { [key: string]: PlistValue } = {};
        while (index < tokens.length) {
          const next = tokens[index] as PlistToken;
          if (next.kind === "close" && next.value === "dict") {
            index++;
            break;
          }
          if (next.kind === "open" && next.value === "key") {
            index++;
            const key = textUntilClose("key");
            const value = readValue();
            if (value !== undefined) dict[key] = value;
          } else {
            index++;
          }
        }
        return dict;
      }
      case "array": {
        const list: PlistValue[] = [];
        while (index < tokens.length) {
          const next = tokens[index] as PlistToken;
          if (next.kind === "close" && next.value === "array") {
            index++;
            break;
          }
          const value = readValue();
          if (value !== undefined) list.push(value);
        }
        return list;
      }
      case "integer":
      case "real":
        return Number(textUntilClose(token.value).trim());
      default:
        // string, data, date and anything newer: their text.
        return textUntilClose(token.value);
    }
  };
  return readValue();
}

function asRecord(value: PlistValue | undefined): { readonly [key: string]: PlistValue } | null {
  return typeof value === "object" && value !== null && !Array.isArray(value) ? value : null;
}

/** The images hdiutil info -plist lists, with their device entries and mount points. */
export function attachedImagesFromPlist(xml: string): AttachedImage[] {
  const root = asRecord(parsePlist(xml));
  const images = root?.["images"];
  if (!Array.isArray(images)) return [];
  const out: AttachedImage[] = [];
  for (const raw of images) {
    const image = asRecord(raw);
    const imagePath = image?.["image-path"];
    if (image === null || typeof imagePath !== "string" || imagePath.length === 0) continue;
    const devEntries: string[] = [];
    const mountPoints: string[] = [];
    const entities = image["system-entities"];
    for (const rawEntity of Array.isArray(entities) ? entities : []) {
      const entity = asRecord(rawEntity);
      const dev = entity?.["dev-entry"];
      const mount = entity?.["mount-point"];
      if (typeof dev === "string" && dev.length > 0) devEntries.push(dev);
      if (typeof mount === "string" && mount.length > 0) mountPoints.push(mount);
    }
    out.push({ imagePath, devEntries, mountPoints });
  }
  return out;
}

/** Every attached disk image, or null when hdiutil cannot say (then nothing may be assumed unmounted). */
export async function listAttachedImages(deps: LeftoverDeps): Promise<AttachedImage[] | null> {
  try {
    const out = await deps.execFile("hdiutil", ["info", "-plist"]);
    return attachedImagesFromPlist(out.stdout);
  } catch {
    return null;
  }
}

/** The whole disk of the image (/dev/diskN): detaching it ejects every volume of the image, APFS containers too. */
function detachTarget(image: AttachedImage): string | null {
  return image.devEntries.find((dev) => /^\/dev\/disk\d+$/u.test(dev)) ?? image.mountPoints[0] ?? null;
}

/** Detaches one image, forcing it when a plain detach fails. */
export async function detachImage(deps: LeftoverDeps, image: AttachedImage): Promise<boolean> {
  const target = detachTarget(image);
  if (target === null) return false;
  try {
    await deps.execFile("hdiutil", ["detach", target]);
    return true;
  } catch {
    return deps.execFile("hdiutil", ["detach", "-force", target]).then(
      () => true,
      () => false,
    );
  }
}

async function mountedInUseStaging(image: AttachedImage): Promise<boolean> {
  for (const mount of image.mountPoints) {
    const forms = await pathForms(mount);
    if (forms.some((form) => [...stagingInUse].some((dir) => isInside(form, dir)))) return true;
  }
  return false;
}

async function helperStillWaiting(stagingDir: string): Promise<boolean> {
  const pid = Number.parseInt(await readFile(join(stagingDir, HELPER_PID_FILENAME), "utf8").catch(() => ""), 10);
  if (!Number.isInteger(pid) || pid <= 0) return false;
  try {
    process.kill(pid, 0);
    return true;
  } catch (error) {
    return (error as NodeJS.ErrnoException).code === "EPERM";
  }
}

export interface StagingSweepOptions {
  readonly platform: NodeJS.Platform;
  /** Folders younger than this stay (default STALE_STAGING_MS); the startup sweep passes 0. */
  readonly minAgeMs?: number;
  readonly now?: () => number;
}

/**
 * Removes staging folders no attempt owns: not in use by this process, no live helper waiting in them, old enough.
 * On macOS a disk image still mounted inside such a folder (an attempt that ended between hdiutil attach and its
 * detach) is detached first; a folder whose image cannot be detached, or whose mounts hdiutil cannot list, stays,
 * because a recursive delete would walk into the mounted volume.
 */
export async function sweepStaleStaging(updatesDir: string, deps: LeftoverDeps, options: StagingSweepOptions): Promise<string[]> {
  let names: string[];
  try {
    names = await readdir(updatesDir);
  } catch {
    return [];
  }
  const minAgeMs = options.minAgeMs ?? STALE_STAGING_MS;
  const now = (options.now ?? Date.now)();
  let images: AttachedImage[] | null | undefined;
  const removed: string[] = [];
  for (const name of names) {
    if (!name.startsWith(STAGING_PREFIX)) continue;
    const full = join(updatesDir, name);
    try {
      if (await stagingClaimed(full)) continue;
      // A helper still waiting for its app to quit owns this folder, however old it is.
      if (await helperStillWaiting(full)) continue;
      const info = await lstat(full);
      if (!info.isDirectory() || info.isSymbolicLink()) continue;
      // mtimeMs has sub-millisecond precision and can lie just past Date.now(): no age test when none is asked for.
      if (minAgeMs > 0 && now - info.mtimeMs < minAgeMs) continue;
      if (options.platform === "darwin") {
        images ??= await listAttachedImages(deps);
        if (images === null) continue;
        const roots = await pathForms(full);
        const mounted = images.filter((image) => image.mountPoints.some((mount) => insideAny(mount, roots)));
        let allDetached = true;
        for (const image of mounted) {
          if (!(await detachImage(deps, image))) allDetached = false;
        }
        if (mounted.length > 0) images = undefined;
        if (!allDetached) continue;
      }
      if (await stagingClaimed(full)) continue;
      await rm(full, { recursive: true, force: true });
      removed.push(name);
    } catch {
      // A folder another attempt removed meanwhile.
    }
  }
  return removed;
}

/** Remove only updater-owned swap paths, and defer while any staging attempt may still own them. */
export async function sweepSwapSiblings(targetPath: string, updatesDir: string): Promise<string[]> {
  const stages = await readdir(updatesDir).catch(() => null);
  if (stages === null) return [];
  for (const name of stages) {
    if (!name.startsWith(STAGING_PREFIX)) continue;
    const dir = join(updatesDir, name);
    // A helper can exist before its pid marker is written; any remaining stage may own a swap.
    if (await stagingClaimed(dir) || await helperStillWaiting(dir)) return [];
    return [];
  }
  // A claim can exist before its staging directory is created.
  const updateRoots = await pathForms(updatesDir);
  if ([...stagingInUse].some((dir) => updateRoots.some((root) => isInside(dir, root)))) return [];
  const parent = dirname(targetPath);
  const prefix = "." + basename(targetPath) + ".goat2-update-";
  const names = await readdir(parent).catch(() => []);
  const removed: string[] = [];
  for (const name of names) {
    if (!name.startsWith(prefix) || !/^(?:new|old)-[a-f0-9]+$/u.test(name.slice(prefix.length))) continue;
    const path = join(parent, name);
    try {
      const info = await lstat(path);
      if (info.isSymbolicLink() || Date.now() - info.mtimeMs < STALE_STAGING_MS) continue;
      await rm(path, { recursive: true, force: true });
      removed.push(name);
    } catch {
      // Another attempt may have removed it already.
    }
  }
  return removed;
}

export interface LeftoverSweepReport {
  /** Image paths detached because they came from the update cache or were mounted inside the updates folder. */
  readonly ejected: readonly string[];
  /** Image paths that would not detach, even forced. */
  readonly stuck: readonly string[];
  /** Staging folders removed. */
  readonly removedStaging: readonly string[];
  /** Swap journals settled: the previous app put back, or the finished swap's leftovers removed. */
  readonly recoveredSwaps: readonly string[];
}

/**
 * Settles swaps a helper could not finish (killed between its two fallback renames, a logout or a shutdown): an
 * installed app that is missing comes back from the journal's backup (or, failing that, the new app); one that is
 * there keeps itself and loses the swap's hidden leftovers. A journal whose paths are not this updater's siblings of
 * one app is dropped untouched. Nothing runs while any helper may still be swapping.
 */
export async function recoverSwapJournals(updatesDir: string): Promise<string[]> {
  const names = await readdir(updatesDir).catch(() => [] as string[]);
  if (!names.some((name) => name.startsWith(SWAP_JOURNAL_PREFIX))) return [];
  for (const name of names) {
    if (!name.startsWith(STAGING_PREFIX)) continue;
    const dir = join(updatesDir, name);
    if ((await stagingClaimed(dir)) || (await helperStillWaiting(dir))) return [];
  }
  const present = (path: string) => lstat(path).then(() => true, () => false);
  const recovered: string[] = [];
  for (const name of names) {
    if (!name.startsWith(SWAP_JOURNAL_PREFIX)) continue;
    const journal = join(updatesDir, name);
    try {
      const lines = (await readFile(journal, "utf8")).split("\n").filter((line) => line.length > 0);
      const [target, backup, fresh] = lines;
      if (lines.length === 3 && target !== undefined && backup !== undefined && fresh !== undefined) {
        const parent = dirname(target);
        const app = basename(target);
        const hidden = "." + app + ".goat2-update-";
        const ownBackup = basename(backup).startsWith(hidden + "old-");
        const siblings = dirname(backup) === parent && dirname(fresh) === parent &&
          basename(fresh).startsWith(hidden + "new-") && (ownBackup || basename(backup).startsWith(app + ".previous-"));
        if (siblings) {
          if (!(await present(target))) {
            if (await present(backup)) await rename(backup, target);
            else if (await present(fresh)) await rename(fresh, target);
          } else {
            await rm(fresh, { recursive: true, force: true });
            if (ownBackup) await rm(backup, { recursive: true, force: true });
          }
        }
      }
      await rm(journal, { force: true });
      recovered.push(name);
    } catch {
      // Left for the next start.
    }
  }
  return recovered;
}

/**
 * Startup cleanup. macOS: detaches every image whose file is in the update cache (builds before the in-place updater
 * opened the .dmg with Finder, which mounted it in /Volumes on every install attempt and never ejected it) or that
 * is mounted inside the updates folder, except in a staging folder this process is filling. Then removes every
 * staging folder no helper owns: at startup no earlier attempt can still be running (one app per data folder).
 */
export async function sweepUpdateLeftovers(input: {
  readonly platform: NodeJS.Platform;
  readonly updatesDir: string;
  readonly cacheDir: string;
  readonly deps: LeftoverDeps;
}): Promise<LeftoverSweepReport> {
  const ejected: string[] = [];
  const stuck: string[] = [];
  if (input.platform === "darwin") {
    const images = await listAttachedImages(input.deps);
    if (images !== null) {
      const cacheRoots = await pathForms(input.cacheDir);
      const updatesRoots = await pathForms(input.updatesDir);
      for (const image of images) {
        const fromCache = insideAny(image.imagePath, cacheRoots);
        const mountedInUpdates = image.mountPoints.some((mount) => insideAny(mount, updatesRoots));
        if ((!fromCache && !mountedInUpdates) || (await mountedInUseStaging(image))) continue;
        if (await detachImage(input.deps, image)) ejected.push(image.imagePath);
        else stuck.push(image.imagePath);
      }
    }
  }
  const recoveredSwaps = await recoverSwapJournals(input.updatesDir);
  const removedStaging = await sweepStaleStaging(input.updatesDir, input.deps, { platform: input.platform, minAgeMs: 0 });
  return { ejected, stuck, removedStaging, recoveredSwaps };
}

/** Production dependency: argv-only execFile with a short deadline (hdiutil info and detach). */
export function createNodeLeftoverDeps(): LeftoverDeps {
  return {
    execFile: (file, args) =>
      new Promise((resolvePromise, reject) => {
        nodeExecFile(file, [...args], { maxBuffer: 4 * 1024 * 1024, timeout: 60_000, windowsHide: true }, (error, stdout, stderr) => {
          if (error) reject(error);
          else resolvePromise({ stdout: String(stdout), stderr: String(stderr) });
        });
      }),
  };
}
