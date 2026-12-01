// Adapted from GOAT 1 apps/desktop/src/permissions/MacPermissions.ts:24-50 and ipc/methods/cua.ts:54-55 @ 916b5ccc1b2.
import { realpathSync, statSync } from "node:fs";
import { join, sep } from "node:path";
import type { BrowserWindow } from "electron";
import type { MacPermissionTarget } from "./MacPermissionHelper.ts";

type Permission = "accessibility" | "screen-recording";
type Options = { target?: MacPermissionTarget; isGranted?: () => Promise<boolean> | boolean; owner?: BrowserWindow | null; expired?: () => boolean };
type Result = { shown: true } | { already_granted: true } | { refused: true; reason: "unsupported" | "not_authorized" | "unavailable" | "expired" };
type Helper = { close(): void; show(permission: Permission, preload: string, owner: BrowserWindow | null, icons: readonly string[], granted: () => boolean | Promise<boolean>, target?: MacPermissionTarget, expired?: () => boolean): Promise<boolean> };
export const ownGuideBundle = (executable: string): string | undefined => /^(.+\.app)\/Contents\/MacOS\/[^/]+$/.exec(executable)?.[1];
export const packagedGuideAvailable = (platform: string, packaged: boolean): boolean => platform === "darwin" && packaged;
// Resolve both paths before checking containment so symlinks cannot escape the app.
export function resolveTrustedGuideTarget(bundlePath: string, source: "host" | "local", executable = process.execPath): string | null {
  const own = ownGuideBundle(executable);
  if (!own || !bundlePath.endsWith(".app")) return null;
  try {
    const realOwn = realpathSync(own);
    const realTarget = realpathSync(bundlePath);
    if (!realTarget.endsWith(".app") || !statSync(realTarget).isDirectory()) return null;
    return ((source === "local" && realTarget === realOwn) || realTarget.startsWith(join(realOwn, "Contents", "Helpers") + sep)) ? realTarget : null;
  } catch { return null; }
}
export function isTrustedGuideTarget(bundlePath: string, source: "host" | "local", executable = process.execPath): boolean {
  return resolveTrustedGuideTarget(bundlePath, source, executable) !== null;
}
export function createGuideController(deps: { helper: Helper; platform: string; packaged: boolean; executable: string; preload: string; icons: readonly string[]; granted(permission: Permission): boolean | Promise<boolean>; openSettings?(permission: Permission): Promise<void>; resolveTarget?(path: string, source: "host" | "local"): string | null; targetAvailable?(path: string): boolean }) {
  let current: { id: string; generation: number } | undefined;
  let generation = 0;
  function closePermissionGuide(id: string) {
    if (current?.id !== id) return;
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
    current = { id, generation: mine };
    const own = !opts.target || (source === "local" && resolved === resolve(bundle, "local"));
    // Host-target grants are polled by the host, which closes the guide (v1 cua.ts:42-68).
    const granted = own ? (opts.isGranted ?? (() => deps.granted(permission))) : () => false;
    const isGranted = await granted();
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
      shown = await deps.helper.show(permission, deps.preload, opts.owner ?? null, deps.icons, granted, opts.target && { ...opts.target, bundlePath: resolved }, opts.expired);
    } catch (error) {
      console.error("Failed to show permission guide:", error);
      return { refused: true, reason: "unavailable" };
    }
    if (!shown && opts.expired?.()) return { refused: true, reason: "expired" };
    if (!shown) return { refused: true, reason: "unavailable" };
    if (source === "host") {
      // The hidden helper waits for Settings (v1 MacPermissionHelper.ts:216-218).
      // Once created, opening Settings is the final action: never report a refusal after it.
      try { await deps.openSettings?.(permission); }
      catch (error) { console.error("Failed to open permission settings:", error); }
    } else if (current?.generation !== mine) return { refused: true, reason: "unavailable" };
    return { shown: true };
  }
  return { showPermissionGuide, closePermissionGuide };
}
