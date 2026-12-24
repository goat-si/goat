// macOS signing with 5-plist minimal entitlements (Wave 7-2, zero disable-library-validation).
// Lifted from GOAT v1 scripts/sign-macos-ad-hoc.ts (adapted): GOAT 2 has no electron-builder, so
// it calls @electron/osx-sign directly on the assembled .app with per-helper minimal entitlements:
//   - Main app:                           entitlements.mac.plist (allow-jit + audio-input + camera + apple-events only)
//   - Default Electron helper:            entitlements.mac.helper.plist (allow-jit + audio-input only)
//   - GPU Helper:                         entitlements.mac.gpu.plist (allow-jit only)
//   - Renderer Helper:                    entitlements.mac.renderer.plist (allow-jit only)
//   - Plugin Helper & leaf utilities:     entitlements.mac.plugin.plist (empty <dict/>)
//
// Hardened Runtime note: macOS kernel library validation enforces matching non-empty Team IDs
// between the executable and non-Apple frameworks (Electron Framework.framework). Ad-hoc
// signatures ("-") carry no Team ID, so enabling hardenedRuntime on ad-hoc builds without
// disable-library-validation causes dyld to abort at launch. Therefore:
//   - Ad-hoc signing (identity === "-"): hardenedRuntime is false; all 5 plists remain free of
//     com.apple.security.cs.disable-library-validation.
//   - Certificate signing (Developer ID Application for GOAT team U9ATA49N28 auto-detected from
//     the keychain, or explicit GOAT2_MAC_SIGN_IDENTITY / --identity): hardenedRuntime is true;
//     main binary, frameworks, and bundled host binaries (Contents/Resources/bin/*) share the same
//     Team ID so macOS library validation and GOAT Computer Use helper parent verification succeed
//     with 0% disable-library-validation.
//
// Usage: node apps/desktop/scripts/sign-macos-ad-hoc.ts "<path to .app>" [--identity <id> | --ad-hoc]
import { execFileSync } from "node:child_process";
import { existsSync, lstatSync, readdirSync } from "node:fs";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { sign as signApplication } from "@electron/osx-sign";

/** GOAT's Apple Developer ID Team ID (shared with GOAT 1 for zero-regrant helper adoption). */
export const GOAT_DEVELOPER_ID_TEAM = "U9ATA49N28";

export const MAC_ENTITLEMENT_FILENAMES = {
  main: "entitlements.mac.plist",
  helper: "entitlements.mac.helper.plist",
  gpu: "entitlements.mac.gpu.plist",
  renderer: "entitlements.mac.renderer.plist",
  plugin: "entitlements.mac.plugin.plist",
} as const;

export type MacEntitlementRole = keyof typeof MAC_ENTITLEMENT_FILENAMES;

export const DEFAULT_RESOURCES_DIR = fileURLToPath(new URL("../resources", import.meta.url));

/**
 * Maps a bundle file path to its minimal macOS entitlement role.
 *
 * Only the main Electron app bundle/executable receives `"main"` (`allow-jit` + `audio-input` + `camera` + `apple-events`); the
 * default Electron `Helper.app` receives `allow-jit` + `audio-input`; `(GPU).app` and `(Renderer).app` receive `allow-jit` only;
 * `(Plugin).app` and all leaf utility executables (`ShipIt`, `app_shim_loader`,
 * `chrome_crashpad_handler`, `sandbox_helper`, `rg`, frameworks, dylibs) receive `"plugin"`
 * (empty `<dict/>`) so utility binaries never inherit JIT, microphone, camera or Apple Events entitlements.
 */
export function classifyMacEntitlementRole(filePath: string): MacEntitlementRole {
  const normalized = filePath.replaceAll("\\", "/").replace(/\/+$/u, "");
  // The standalone Node binary runs V8 and needs JIT even under hardened runtime.
  if (/\.app\/Contents\/Resources\/node\/bin\/node$/u.test(normalized)) {
    return "renderer";
  }
  if (/\/Contents\/Frameworks\/[^/]+ Helper \(Plugin\)\.app(?:\/Contents\/MacOS\/[^/]+)?$/u.test(normalized)) {
    return "plugin";
  }
  if (/\/Contents\/Frameworks\/[^/]+ Helper \(GPU\)\.app(?:\/Contents\/MacOS\/[^/]+)?$/u.test(normalized)) {
    return "gpu";
  }
  if (/\/Contents\/Frameworks\/[^/]+ Helper \(Renderer\)\.app(?:\/Contents\/MacOS\/[^/]+)?$/u.test(normalized)) {
    return "renderer";
  }
  if (/\/Contents\/Frameworks\/[^/]+ Helper\.app(?:\/Contents\/MacOS\/[^/]+)?$/u.test(normalized)) {
    return "helper";
  }
  const insideNestedContainer =
    normalized.includes("/Contents/Frameworks/") ||
    normalized.includes("/Contents/Helpers/") ||
    normalized.includes("/Contents/Resources/") ||
    normalized.includes("/Contents/Library/");
  if (!insideNestedContainer) {
    if (normalized.endsWith(".app") || /\.app\/Contents\/MacOS\/[^/]+$/u.test(normalized)) {
      return "main";
    }
  }
  return "plugin";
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
  /** When true (auto-detected Developer ID), fall back to ad-hoc if the keychain is locked/unusable. */
  readonly fallbackToAdHoc?: boolean;
}

export type MacSignIdentityResolution =
  | { readonly mode: "certificate"; readonly identity: string; readonly team: string | undefined; readonly explicit: boolean }
  | { readonly mode: "ad-hoc"; readonly identity: "-"; readonly team: undefined; readonly explicit: boolean }
  | { readonly mode: "error"; readonly error: string };

interface KeychainIdentityEntry {
  readonly hash: string;
  readonly name: string;
  readonly team: string | undefined;
}

function parseCodesigningIdentities(findIdentityOutput: string): readonly KeychainIdentityEntry[] {
  const entries: KeychainIdentityEntry[] = [];
  const re = /^\s*\d+\)\s+([0-9A-Fa-f]{40})\s+"([^"]+)"/gmu;
  for (const match of findIdentityOutput.matchAll(re)) {
    const hash = (match[1] ?? "").toUpperCase();
    const name = match[2] ?? "";
    const team = /\(([A-Z0-9]{10})\)$/u.exec(name)?.[1];
    entries.push({ hash, name, team });
  }
  return entries;
}

/**
 * Resolves the macOS signing identity from an explicit override or `security find-identity` output.
 * - `explicit === "-"`: explicit ad-hoc signing.
 * - `explicit` unset or `"auto"`: picks a valid Developer ID Application identity for `preferredTeam`
 *   (default `U9ATA49N28`) if present, otherwise falls back cleanly to ad-hoc (`"-"`).
 * - any other `explicit`: requires a matching valid identity in the keychain (never silently downgrades).
 */
export function resolveMacSignIdentity(input: {
  readonly explicit?: string | undefined;
  readonly findIdentityOutput: string;
  readonly preferredTeam?: string;
}): MacSignIdentityResolution {
  const raw = input.explicit?.trim();
  const preferredTeam = input.preferredTeam ?? GOAT_DEVELOPER_ID_TEAM;
  if (raw === "-") {
    return { mode: "ad-hoc", identity: "-", team: undefined, explicit: true };
  }
  const entries = parseCodesigningIdentities(input.findIdentityOutput);
  if (raw === undefined || raw === "" || raw === "auto") {
    const devId = entries.find(
      (entry) =>
        entry.name.startsWith("Developer ID Application:") && entry.team === preferredTeam,
    );
    if (devId !== undefined) {
      return {
        mode: "certificate",
        identity: devId.name,
        team: devId.team,
        explicit: false,
      };
    }
    return { mode: "ad-hoc", identity: "-", team: undefined, explicit: false };
  }
  const normalized = raw.toUpperCase();
  const matched = entries.find(
    (entry) => entry.name === raw || entry.hash === normalized,
  );
  if (matched === undefined) {
    return {
      mode: "error",
      error: `Requested signing identity "${raw}" was not found among valid codesigning identities in this keychain.`,
    };
  }
  return {
    mode: "certificate",
    identity: matched.name,
    team: matched.team,
    explicit: true,
  };
}

/** Queries the macOS login keychain for valid codesigning identities and resolves the signing choice. */
export function detectMacSignIdentity(
  explicit?: string,
  preferredTeam: string = GOAT_DEVELOPER_ID_TEAM,
): MacSignIdentityResolution {
  if (explicit?.trim() === "-") {
    return { mode: "ad-hoc", identity: "-", team: undefined, explicit: true };
  }
  let findIdentityOutput = "";
  if (process.platform === "darwin") {
    try {
      findIdentityOutput = execFileSync("/usr/bin/security", ["find-identity", "-v", "-p", "codesigning"], {
        encoding: "utf8",
        stdio: ["ignore", "pipe", "pipe"],
      });
    } catch {
      findIdentityOutput = "";
    }
  }
  return resolveMacSignIdentity({ explicit, findIdentityOutput, preferredTeam });
}

/** Builds per-file @electron/osx-sign options using the 5-plist minimal entitlements. */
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

/**
 * Signs standalone host binaries in `Contents/Resources/bin/*` (goat2-host, goat2,
 * goat2-acp-mcp-bridge, goat2-screen-cell, hc) with the chosen identity. With Developer ID signing,
 * hardened runtime and timestamp are enabled so goat2-host satisfies the GOAT Computer Use helper's
 * Team ID parent check.
 */
export function signBundledHostBinaries(app: string, identity: string): void {
  const binDir = join(app.replace(/\/+$/, ""), "Contents", "Resources", "bin");
  if (!existsSync(binDir)) return;
  const entries = readdirSync(binDir).map((name) => join(binDir, name));
  const speechDir = join(binDir, "speech-engine");
  if (existsSync(speechDir)) {
    entries.push(...readdirSync(speechDir).filter((name) => name.endsWith(".dylib")).map((name) => join(speechDir, name)));
  }
  for (const filePath of entries.sort()) {
    const stat = lstatSync(filePath);
    if (!stat.isFile()) continue;
    const args =
      identity === "-"
        ? ["--force", "--sign", "-", filePath]
        : ["--force", "--options", "runtime", "--timestamp", "--sign", identity, filePath];
    execFileSync("/usr/bin/codesign", args, { stdio: ["ignore", "pipe", "pipe"] });
  }
}

function isKeychainAccessFailure(error: unknown): boolean {
  const message =
    error instanceof Error
      ? `${error.message} ${String((error as { stderr?: unknown }).stderr ?? "")}`
      : String(error);
  return /errSecInternalComponent|User interaction is not allowed|unable to build chain|The specified item could not be found in the keychain/iu.test(
    message,
  );
}

/** Signs a macOS Electron .app bundle (ad-hoc by default, or with Developer ID identity). */
export async function signMacApplication(
  app: string,
  options: MacSigningOptions = {},
): Promise<{ readonly identity: string; readonly usedFallbackAdHoc: boolean }> {
  const identity = options.identity ?? "-";
  const normalizedApp = app.replace(/\/+$/, "");
  const runSign = async (signingIdentity: string): Promise<void> => {
    signBundledHostBinaries(normalizedApp, signingIdentity);
    await signApplication({
      app: normalizedApp,
      identity: signingIdentity,
      identityValidation: signingIdentity !== "-",
      batchCodesignCalls: true,
      optionsForFile: (filePath: string) =>
        resolveMacSigningOptions(filePath, { ...options, identity: signingIdentity }),
      // The computer use helper (Contents/Helpers) comes signed by scripts/build-computer-use-helper.sh
      // and must keep that signature: re-signing it would make macOS treat it as a new app and drop its
      // Accessibility and Screen Recording grants. Contents/Resources/bin/* are signed explicitly above
      // without unnecessary Electron entitlements. Contents/Resources/node-compile-cache/* holds pure V8
      // bytecode data files (not Mach-O binaries), so skipping individual codesign avoids extra timestamp
      // calls while the outer .app signature still seals every byte into _CodeSignature/CodeResources.
      ignore: (file: string) =>
        file.startsWith(`${normalizedApp}/Contents/Helpers/`) ||
        file.startsWith(`${normalizedApp}/Contents/Resources/bin/`) ||
        file.startsWith(`${normalizedApp}/Contents/Resources/node-compile-cache/`),
    });
  };

  try {
    await runSign(identity);
    return { identity, usedFallbackAdHoc: false };
  } catch (error) {
    if (identity !== "-" && options.fallbackToAdHoc === true && isKeychainAccessFailure(error)) {
      console.warn(
        "Developer ID keychain signing unavailable in this session; falling back cleanly to ad-hoc signing.",
      );
      await runSign("-");
      return { identity: "-", usedFallbackAdHoc: true };
    }
    throw error;
  }
}

function parseCli(argv: readonly string[]): { readonly app: string; readonly explicit?: string } {
  let app: string | undefined;
  let explicit: string | undefined = process.env.GOAT2_MAC_SIGN_IDENTITY?.trim() || undefined;
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--ad-hoc") {
      explicit = "-";
    } else if (arg === "--identity") {
      const value = argv[i + 1];
      if (value === undefined || value.trim() === "") {
        throw new Error("--identity requires a signing identity");
      }
      explicit = value.trim();
      i += 1;
    } else if (arg !== undefined && !arg.startsWith("--") && app === undefined) {
      app = arg;
    } else {
      throw new Error(`unknown argument: ${String(arg)}`);
    }
  }
  if (app === undefined) {
    throw new Error("usage: sign-macos-ad-hoc.ts <app> [--identity <id> | --ad-hoc]");
  }
  return { app, ...(explicit !== undefined ? { explicit } : {}) };
}

function isMainModule(): boolean {
  const entry = process.argv[1];
  return entry !== undefined && resolve(entry) === fileURLToPath(import.meta.url);
}

if (isMainModule()) {
  let parsed: { readonly app: string; readonly explicit?: string };
  try {
    parsed = parseCli(process.argv.slice(2));
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exit(2);
  }
  const resolved = detectMacSignIdentity(parsed.explicit);
  if (resolved.mode === "error") {
    console.error(resolved.error);
    process.exit(1);
  }
  const result = await signMacApplication(parsed.app, {
    identity: resolved.identity,
    fallbackToAdHoc: resolved.mode === "certificate" && !resolved.explicit,
  });
  if (result.identity === "-") {
    console.log("macOS signing: ad-hoc");
  } else {
    console.log(
      `macOS signing: Developer ID${resolved.team !== undefined ? ` (team ${resolved.team})` : ""}`,
    );
  }
}
