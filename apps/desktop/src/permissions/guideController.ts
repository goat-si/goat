// Resolves trusted macOS permission guide targets and coordinates guide lifecycle across host
// and local requests.
import { lstatSync, readdirSync, realpathSync, statSync } from "node:fs";
import { homedir } from "node:os";
import { basename, dirname, join, resolve, sep } from "node:path";
import type { BrowserWindow } from "electron";
import type { GrantReadLogger, MacPermissionTarget } from "./MacPermissionHelper.ts";

const MANAGED_HELPER_APP_NAME = "GOAT Computer Use.app";
const MAX_GUIDE_TARGET_PATH_LENGTH = 4096;
const MAX_GUIDE_TARGET_NAME_LENGTH = 128;
const CONTROL_CHARS = /[\u0000-\u001f\u007f-\u009f\u2028\u2029]/u;
const BUNDLED_HELPER_APP_PATTERN = /^GOAT 2 Computer Use.*\.app$/;

export interface TrustedGuideTargetOptions {
  readonly homeDir?: string;
  readonly dataDir?: string;
}

export type LocalGuideTargetResolution =
  | { readonly ok: true; readonly target?: MacPermissionTarget }
  | { readonly ok: false; readonly reason: "invalid_target" | "not_authorized" };

function trustedExternalHelperPaths(opts: TrustedGuideTargetOptions = {}): readonly string[] {
  const home = opts.homeDir ?? homedir();
  const dataDirs = new Set<string>([
    resolve(opts.dataDir ?? (process.env.GOAT2_DATA_DIR || process.env.GOAT2_HOME || join(home, ".goat2-dev"))),
    join(home, ".goat2-dev"),
    join(home, ".goat2-nightly"),
    join(home, ".goat2-release"),
    join(home, ".goat2"),
  ]);
  const paths: string[] = [];
  for (const dataDir of dataDirs) {
    paths.push(join(dataDir, "computer-use-helper", MANAGED_HELPER_APP_NAME));
  }
  // Shared read-only user-data helper locations (nightly then stable).
  paths.push(
    join(home, ".goat", "desktop-nightly", "userdata", "computer-use-helper", MANAGED_HELPER_APP_NAME),
    join(home, ".goat", "desktop", "userdata", "computer-use-helper", MANAGED_HELPER_APP_NAME),
  );
  return paths;
}

type Permission = "accessibility" | "screen-recording";
type Options = {
  target?: MacPermissionTarget;
  isGranted?: () => Promise<boolean> | boolean;
  owner?: BrowserWindow | null;
  expired?: () => boolean;
  onGrantRead?: GrantReadLogger;
  onGranted?: () => void;
};
type Result = { shown: true } | { already_granted: true } | { refused: true; reason: "unsupported" | "not_authorized" | "unavailable" | "expired" };
type Helper = {
  close(): void;
  isOpen?(): boolean;
  show(
    permission: Permission,
    preload: string,
    owner: BrowserWindow | null,
    icons: readonly string[],
    granted: () => boolean | Promise<boolean>,
    target?: MacPermissionTarget,
    expired?: () => boolean,
    onGrantRead?: GrantReadLogger,
  ): Promise<boolean>;
};
export const ownGuideBundle = (executable: string): string | undefined => /^(.+\.app)\/Contents\/MacOS\/[^/]+$/.exec(executable)?.[1];
export const packagedGuideAvailable = (platform: string, packaged: boolean): boolean => platform === "darwin" && packaged;

export function bundleDisplayName(bundlePath: string): string {
  const name = basename(bundlePath, ".app").trim();
  return name && name !== ".app" ? name : "GOAT";
}

export function sanitizeGuideTargetName(name: unknown): string | null {
  if (typeof name !== "string") return null;
  const trimmed = name.trim();
  if (trimmed.length === 0 || trimmed.length > MAX_GUIDE_TARGET_NAME_LENGTH || CONTROL_CHARS.test(trimmed)) {
    return null;
  }
  return trimmed;
}

// Resolve both paths before checking containment so symlinks cannot escape the app or trusted helper roots.
export function resolveTrustedGuideTarget(
  bundlePath: string,
  source: "host" | "local",
  executable = process.execPath,
  opts: TrustedGuideTargetOptions = {},
): string | null {
  if (
    !bundlePath.startsWith("/") ||
    bundlePath.length > MAX_GUIDE_TARGET_PATH_LENGTH ||
    CONTROL_CHARS.test(bundlePath) ||
    !bundlePath.endsWith(".app")
  ) {
    return null;
  }
  const own = ownGuideBundle(executable);
  if (!own) return null;
  try {
    if (source === "local" && lstatSync(bundlePath).isSymbolicLink()) return null;
    const realOwn = realpathSync(own);
    const realTarget = realpathSync(bundlePath);
    if (!realTarget.endsWith(".app") || !statSync(realTarget).isDirectory()) return null;
    if ((source === "local" && realTarget === realOwn) || realTarget.startsWith(join(realOwn, "Contents", "Helpers") + sep)) {
      return realTarget;
    }
    // Also allow the exact canonical managed and shared user-data helper paths (never symlinks).
    for (const candidate of trustedExternalHelperPaths(opts)) {
      try {
        if (!lstatSync(dirname(candidate)).isDirectory() || !lstatSync(candidate).isDirectory()) continue;
        if (realpathSync(candidate) === realTarget) return realTarget;
      } catch {
        // Candidate absent; try next.
      }
    }
    return null;
  } catch { return null; }
}
export function isTrustedGuideTarget(
  bundlePath: string,
  source: "host" | "local",
  executable = process.execPath,
  opts: TrustedGuideTargetOptions = {},
): boolean {
  return resolveTrustedGuideTarget(bundlePath, source, executable, opts) !== null;
}

export function resolveDefaultHelperGuideTarget(
  executable = process.execPath,
  opts: TrustedGuideTargetOptions = {},
): MacPermissionTarget | null {
  const home = opts.homeDir ?? homedir();
  const activeDataDir = resolve(opts.dataDir ?? (process.env.GOAT2_DATA_DIR || process.env.GOAT2_HOME || join(home, ".goat2-dev")));
  const externalCandidates = [
    join(activeDataDir, "computer-use-helper", MANAGED_HELPER_APP_NAME),
    join(home, ".goat", "desktop-nightly", "userdata", "computer-use-helper", MANAGED_HELPER_APP_NAME),
    join(home, ".goat", "desktop", "userdata", "computer-use-helper", MANAGED_HELPER_APP_NAME),
  ];
  for (const candidate of externalCandidates) {
    const resolved = resolveTrustedGuideTarget(candidate, "local", executable, opts);
    if (resolved) return { bundlePath: resolved, name: bundleDisplayName(resolved) };
  }
  const own = ownGuideBundle(executable);
  if (own) {
    const helpersDir = join(own, "Contents", "Helpers");
    try {
      if (lstatSync(helpersDir).isDirectory()) {
        const entries = readdirSync(helpersDir).sort();
        for (const entry of entries) {
          if (!BUNDLED_HELPER_APP_PATTERN.test(entry)) continue;
          const entryPath = join(helpersDir, entry);
          try {
            if (!lstatSync(entryPath).isDirectory()) continue;
          } catch {
            continue;
          }
          const resolved = resolveTrustedGuideTarget(entryPath, "local", executable, opts);
          if (resolved) return { bundlePath: resolved, name: bundleDisplayName(resolved) };
        }
      }
    } catch {
      // Helpers directory absent or unreadable.
    }
  }
  return null;
}

export function resolveLocalGuideTarget(
  rawTarget: unknown,
  executable = process.execPath,
  opts: TrustedGuideTargetOptions = {},
): LocalGuideTargetResolution {
  if (rawTarget === undefined || rawTarget === null) {
    const fallback = resolveDefaultHelperGuideTarget(executable, opts);
    return fallback ? { ok: true, target: fallback } : { ok: true };
  }
  if (typeof rawTarget !== "object" || Array.isArray(rawTarget)) {
    return { ok: false, reason: "invalid_target" };
  }
  const record = rawTarget as Record<string, unknown>;
  for (const key of Object.keys(record)) {
    if (key !== "bundlePath" && key !== "name" && key !== "self") {
      return { ok: false, reason: "invalid_target" };
    }
  }
  const rawBundlePath = Object.hasOwn(record, "bundlePath") ? record["bundlePath"] : undefined;
  const rawName = Object.hasOwn(record, "name") ? record["name"] : undefined;
  const rawSelf = Object.hasOwn(record, "self") ? record["self"] : undefined;
  if (rawBundlePath !== undefined && typeof rawBundlePath !== "string") {
    return { ok: false, reason: "invalid_target" };
  }
  if (rawName !== undefined && typeof rawName !== "string") {
    return { ok: false, reason: "invalid_target" };
  }
  if (rawSelf !== undefined) {
    // { self: true } names the running app (a TCC grantee such as SnapShot's screencapture), never a helper.
    if (rawSelf !== true || rawBundlePath !== undefined) return { ok: false, reason: "invalid_target" };
    const own = ownGuideBundle(executable);
    if (!own) return { ok: true };
    const resolved = resolveTrustedGuideTarget(own, "local", executable, opts);
    if (!resolved) return { ok: false, reason: "not_authorized" };
    return { ok: true, target: { bundlePath: resolved, name: sanitizeGuideTargetName(rawName) ?? bundleDisplayName(resolved) } };
  }
  if (rawBundlePath !== undefined) {
    const resolved = resolveTrustedGuideTarget(rawBundlePath, "local", executable, opts);
    if (!resolved) return { ok: false, reason: "not_authorized" };
    const name = sanitizeGuideTargetName(rawName) ?? bundleDisplayName(resolved);
    return { ok: true, target: { bundlePath: resolved, name } };
  }
  const fallback = resolveDefaultHelperGuideTarget(executable, opts);
  if (fallback) {
    return {
      ok: true,
      target: {
        bundlePath: fallback.bundlePath,
        name: sanitizeGuideTargetName(rawName) ?? fallback.name,
      },
    };
  }
  return { ok: true };
}

export function createGuideController(deps: { helper: Helper; platform: string; packaged: boolean; executable: string; preload: string; icons: readonly string[]; granted(permission: Permission): boolean | Promise<boolean>; grantedTarget?(permission: Permission, bundlePath: string): boolean | Promise<boolean>; resolveTarget?(path: string, source: "host" | "local"): string | null; targetAvailable?(path: string): boolean }) {
  let current: { id: string; source: "host" | "local"; generation: number } | undefined;
  let generation = 0;
  function closePermissionGuide(id: string) {
    if (current?.id !== id) return;
    current = undefined;
    generation++;
    deps.helper.close();
  }
  function closeLocalPermissionGuide() {
    if (current?.source !== "local") return;
    current = undefined;
    generation++;
    deps.helper.close();
  }
  async function showPermissionGuide(id: string, permission: Permission, source: "host" | "local", opts: Options = {}): Promise<Result> {
    const bundle = ownGuideBundle(deps.executable);
    if (deps.platform !== "darwin" || (!deps.packaged && !opts.target) || !bundle) return { refused: true, reason: "unsupported" };
    const resolve = deps.resolveTarget ?? ((path, from) => resolveTrustedGuideTarget(path, from, deps.executable));
    const resolved = resolve(opts.target?.bundlePath ?? bundle, source);
    if (!resolved) return { refused: true, reason: "not_authorized" };
    deps.helper.close();
    const mine = ++generation;
    current = { id, source, generation: mine };
    const own = !opts.target || (source === "local" && resolved === resolve(bundle, "local"));
    const grantedTarget = deps.grantedTarget;
    // Host-target grants are polled by the host, which closes the guide automatically on grant.
    // Local Settings guides with a helper target never fall back to GOAT's own systemPreferences.
    const baseGranted = own
      ? (opts.isGranted ?? (() => deps.granted(permission)))
      : source === "local"
        ? (opts.isGranted ??
          (grantedTarget
            ? () => grantedTarget(permission, resolved)
            : () => false))
        : (opts.isGranted ?? (() => false));
    const granted = opts.onGranted
      ? async () => {
          const ok = await baseGranted();
          if (ok) opts.onGranted?.();
          return ok;
        }
      : baseGranted;
    let isGranted = false;
    try {
      isGranted = await granted();
    } catch {
      // Unanswered helper read is not a granted state: open the guide so MacPermissionHelper
      // can report the unanswered status during polling.
      isGranted = false;
    }
    if (opts.expired?.()) return { refused: true, reason: "expired" };
    if (isGranted) return current?.generation === mine ? { already_granted: true } : { refused: true, reason: "unavailable" };
    if (current?.generation !== mine) return { refused: true, reason: "unavailable" };
    if (opts.target) {
      try {
        if (!(deps.targetAvailable ?? (path => statSync(path).isDirectory()))(resolved)) return { refused: true, reason: "unavailable" };
      } catch { return { refused: true, reason: "unavailable" }; }
    }
    let shown: boolean;
    try {
      shown = await deps.helper.show(
        permission,
        deps.preload,
        opts.owner ?? null,
        deps.icons,
        granted,
        opts.target && { ...opts.target, bundlePath: resolved },
        opts.expired,
        opts.onGrantRead,
      );
    } catch (error) {
      console.error("Failed to show permission guide:", error);
      return { refused: true, reason: "unavailable" };
    }
    if (!shown && opts.expired?.()) return { refused: true, reason: "expired" };
    if (!shown || current?.generation !== mine) return { refused: true, reason: "unavailable" };
    return { shown: true };
  }
  const isPermissionGuideOpen = () => deps.helper.isOpen?.() === true;
  return { showPermissionGuide, closePermissionGuide, closeLocalPermissionGuide, isPermissionGuideOpen };
}
