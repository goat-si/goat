import { join } from "node:path";

export interface NativeAddonDeps {
  readonly isPackaged: boolean;
  readonly resourcesPath: string;
  readonly load?: (path: string) => unknown;
}

function open(path: string): unknown {
  const target: { exports: unknown } = { exports: {} };
  process.dlopen(target, path);
  return target.exports;
}

/** An add-on that scripts/build-dev-app.sh compiles into the macOS app. A run without the packaged app has none. */
export const nativeAddon = (d: NativeAddonDeps, name: string): unknown =>
  d.isPackaged ? (d.load ?? open)(join(d.resourcesPath, "bin", "goat2-" + name + ".node")) : undefined;
