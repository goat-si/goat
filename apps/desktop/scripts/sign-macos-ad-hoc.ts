// macOS signing with 4-plist minimal entitlements (Wave 7-2, zero disable-library-validation).
// Lifted from GOAT v1 scripts/sign-macos-ad-hoc.ts (adapted): GOAT 2 has no electron-builder, so
// it calls @electron/osx-sign directly on the assembled .app with per-helper minimal entitlements:
//   - Main app + default helper: entitlements.mac.plist (allow-jit + audio-input only)
//   - GPU Helper:                entitlements.mac.gpu.plist (allow-jit only)
//   - Renderer Helper:           entitlements.mac.renderer.plist (allow-jit only)
//   - Plugin Helper:             entitlements.mac.plugin.plist (empty <dict/>)
//
// Hardened Runtime note: macOS kernel library validation enforces matching non-empty Team IDs
// between the executable and non-Apple frameworks (Electron Framework.framework). Ad-hoc
// signatures ("-") carry no Team ID, so enabling hardenedRuntime on ad-hoc builds without
// disable-library-validation causes dyld to abort at launch. Therefore:
//   - Ad-hoc signing (identity === "-"): hardenedRuntime is false; all 4 plists remain free of
//     com.apple.security.cs.disable-library-validation.
//   - Certificate signing (Developer ID / Apple Development via GOAT2_MAC_SIGN_IDENTITY):
//     hardenedRuntime is true; main binary and frameworks share the same Team ID so macOS library
//     validation succeeds with 0% disable-library-validation.
//
// Usage: node apps/desktop/scripts/sign-macos-ad-hoc.ts "<path to .app>"
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { sign as signApplication } from "@electron/osx-sign";

export const MAC_ENTITLEMENT_FILENAMES = {
  main: "entitlements.mac.plist",
  gpu: "entitlements.mac.gpu.plist",
  renderer: "entitlements.mac.renderer.plist",
  plugin: "entitlements.mac.plugin.plist",
} as const;

export type MacEntitlementRole = keyof typeof MAC_ENTITLEMENT_FILENAMES;

export const DEFAULT_RESOURCES_DIR = fileURLToPath(new URL("../resources", import.meta.url));

/** Maps a bundle file path to its minimal macOS entitlement role. */
export function classifyMacEntitlementRole(filePath: string): MacEntitlementRole {
  if (filePath.includes("(Plugin).app")) return "plugin";
  if (filePath.includes("(GPU).app")) return "gpu";
  if (filePath.includes("(Renderer).app")) return "renderer";
  return "main";
}

/** Resolves the minimal entitlement plist path for a file inside a macOS Electron .app bundle. */
export function selectMacEntitlementsPath(
  filePath: string,
  resourcesDir: string = DEFAULT_RESOURCES_DIR,
): string {
  const role = classifyMacEntitlementRole(filePath);
  return join(resourcesDir, MAC_ENTITLEMENT_FILENAMES[role]);
}

export interface MacSigningOptions {
  readonly identity?: string;
  readonly resourcesDir?: string;
}

/** Builds per-file @electron/osx-sign options using the 4-plist minimal entitlements. */
export function resolveMacSigningOptions(
  filePath: string,
  options: MacSigningOptions = {},
): { readonly entitlements: string; readonly hardenedRuntime: boolean } {
  const identity = options.identity ?? "-";
  return {
    entitlements: selectMacEntitlementsPath(filePath, options.resourcesDir),
    hardenedRuntime: identity !== "-",
  };
}

/** Signs a macOS Electron .app bundle (ad-hoc by default, or with GOAT2_MAC_SIGN_IDENTITY). */
export async function signMacApplication(
  app: string,
  options: MacSigningOptions = {},
): Promise<void> {
  const identity = options.identity ?? "-";
  const normalizedApp = app.replace(/\/+$/, "");
  await signApplication({
    app,
    identity,
    identityValidation: identity !== "-",
    batchCodesignCalls: true,
    optionsForFile: (filePath: string) => resolveMacSigningOptions(filePath, { ...options, identity }),
    // The computer use helper (Contents/Helpers) comes signed by scripts/build-computer-use-helper.sh
    // and must keep that signature: re-signing it would make macOS treat it as a new app and drop its
    // Accessibility and Screen Recording grants. The app's own seal still covers it as nested code.
    ignore: (file: string) => file.startsWith(`${normalizedApp}/Contents/Helpers/`),
  });
}

function isMainModule(): boolean {
  const entry = process.argv[1];
  return entry !== undefined && resolve(entry) === fileURLToPath(import.meta.url);
}

if (isMainModule()) {
  const app = process.argv[2];
  if (app === undefined) {
    console.error("usage: sign-macos-ad-hoc.ts <app>");
    process.exit(2);
  }
  const identity = process.env.GOAT2_MAC_SIGN_IDENTITY?.trim() || "-";
  await signMacApplication(app, { identity });
}
