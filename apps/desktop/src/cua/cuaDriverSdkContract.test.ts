// @effect-diagnostics nodeBuiltinImport:off -- Reads the installed SDK package.json this app resolves.
import { CUA_DRIVER_VERSION } from "@goat/shared/cuaDriverRelease";
import * as NodeModule from "node:module";
import * as NodeURL from "node:url";
import { describe, expect, it } from "vite-plus/test";

/** `0.73.1-goat.2` -> `0.73.1`. The npm SDK has no goat suffix. */
function majorMinorPatch(version: string): string {
  const base = version.split("-", 1)[0] ?? version;
  const match = /^(\d+\.\d+\.\d+)$/.exec(base);
  if (match?.[1] === undefined) {
    throw new Error(`expected a major.minor.patch version, got ${version}`);
  }
  return match[1];
}

/**
 * The SDK publishes only an `import` export, so a CJS resolve of the package entry fails.
 * Resolve it as this desktop module does, then read that copy's package.json.
 */
function installedSdkVersion(): { readonly version: string; readonly packageJsonPath: string } {
  const entryPath = NodeURL.fileURLToPath(import.meta.resolve("@trycua/cua-driver"));
  const requireFromSdk = NodeModule.createRequire(entryPath);
  const packageJsonPath = requireFromSdk.resolve("../package.json");
  const manifest = requireFromSdk(packageJsonPath) as {
    readonly name?: string;
    readonly version?: string;
  };
  if (manifest.name !== "@trycua/cua-driver" || manifest.version === undefined) {
    throw new Error(`resolved package.json is not @trycua/cua-driver: ${packageJsonPath}`);
  }
  return { version: manifest.version, packageJsonPath };
}

describe("Cua Driver SDK contract pin (#4090)", () => {
  it("matches the installed @trycua/cua-driver major.minor.patch to the pinned driver", () => {
    const installed = installedSdkVersion();
    const installedBase = majorMinorPatch(installed.version);
    const pinnedBase = majorMinorPatch(CUA_DRIVER_VERSION);
    expect(
      installedBase,
      `The @trycua/cua-driver SDK contract must match the pinned driver (issue #4090). Installed ${installed.version} at ${installed.packageJsonPath} is not the upstream base of CUA_DRIVER_VERSION ${CUA_DRIVER_VERSION}.`,
    ).toBe(pinnedBase);
  });
});
