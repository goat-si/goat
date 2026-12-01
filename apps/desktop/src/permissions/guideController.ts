// Adapted from GOAT 1 apps/desktop/src/permissions/MacPermissions.ts:24-50 @ 916b5ccc1b2.
import { realpathSync, statSync } from "node:fs";
import { join, sep } from "node:path";
import type { BrowserWindow } from "electron";
import type { MacPermissionTarget } from "./MacPermissionHelper.ts";

type Permission = "accessibility" | "screen-recording";
type Options = { target?: MacPermissionTarget; isGranted?: () => Promise<boolean> | boolean; owner?: BrowserWindow | null };
type Result = { shown: true } | { already_granted: true } | { refused: true; reason: "unsupported" | "not_authorized" | "unavailable" };
type Helper = { close(): void; show(permission: Permission, preload: string, owner: BrowserWindow | null, icons: readonly string[], granted: () => boolean | Promise<boolean>, target?: MacPermissionTarget): Promise<boolean> };
export const ownGuideBundle = (executable: string): string | undefined => /^(.+\.app)\/Contents\/MacOS\/[^/]+$/.exec(executable)?.[1];
// Resolve both paths before checking containment so symlinks cannot escape the app.
export function isTrustedGuideTarget(bundlePath: string, source: "host" | "local", executable = process.execPath): boolean {
  const own = ownGuideBundle(executable);
  if (!own || !bundlePath.endsWith(".app")) return false;
  try {
    const realOwn = realpathSync(own);
    const realTarget = realpathSync(bundlePath);
    if (!realTarget.endsWith(".app") || !statSync(realTarget).isDirectory()) return false;
    return (source === "local" && realTarget === realOwn) || realTarget.startsWith(join(realOwn, "Contents", "Helpers") + sep);
  } catch { return false; }
}
export function createGuideController(deps: { helper: Helper; platform: string; packaged: boolean; executable: string; preload: string; icons: readonly string[]; granted(permission: Permission): boolean | Promise<boolean>; trusted?(path: string, source: "host" | "local"): boolean }) {
  let current: { id: string; generation: number } | undefined;
  let generation = 0;
  function closePermissionGuide(id: string) {
    if (current?.id !== id) return;
    current = undefined;
    generation++;
    deps.helper.close();
  }
  async function showPermissionGuide(id: string, permission: Permission, source: "host" | "local", opts: Options = {}): Promise<Result> {
    deps.helper.close();
    const mine = ++generation;
    current = { id, generation: mine };
    const bundle = ownGuideBundle(deps.executable);
    if (deps.platform !== "darwin" || (!deps.packaged && !opts.target) || !bundle) return { refused: true, reason: "unsupported" };
    if (!(deps.trusted ?? ((path, from) => isTrustedGuideTarget(path, from, deps.executable)))(opts.target?.bundlePath ?? bundle, source)) return { refused: true, reason: "not_authorized" };
    // The future helper has its own TCC identity; only GOAT's bundle is checked here.
    // Local Settings should select the helper once P3-U exposes the grantee.
    const own = !opts.target || opts.target.bundlePath === bundle || realpathSync(opts.target.bundlePath) === realpathSync(bundle);
    const granted = own ? (opts.isGranted ?? (() => deps.granted(permission))) : () => false;
    if (await granted()) return current?.generation === mine ? { already_granted: true } : { refused: true, reason: "unavailable" };
    if (current?.generation !== mine) return { refused: true, reason: "unavailable" };
    const shown = await deps.helper.show(permission, deps.preload, opts.owner ?? null, deps.icons, granted, opts.target);
    if (!shown || current?.generation !== mine) return { refused: true, reason: "unavailable" };
    return { shown: true };
  }
  return { showPermissionGuide, closePermissionGuide };
}
