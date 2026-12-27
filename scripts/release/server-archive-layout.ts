// Server archive layout: where hc, ONNX Runtime and the pinned cua-driver files sit inside a server
// archive. Pure path data with no runtime imports, so release-types.ts re-exports it without an import cycle.
import type { CrossArch, ReleasePlatform } from "./release-types.ts";

export function serverHcRelPath(platform: ReleasePlatform): string { return platform === "windows" ? "hc.exe" : "hc"; }
export function serverOrtRelPath(platform: ReleasePlatform): string | null { return platform === "linux" ? "libonnxruntime.so" : platform === "windows" ? "onnxruntime.dll" : null; }

/** Every third-party license in one file (scripts/release/third-party-notices.ts). New archives must hold it; the installers and the updater do not ask for it. */
export const THIRD_PARTY_NOTICES_FILE = "THIRD-PARTY-NOTICES.txt";

/** The Pen 2 node (Go, the default) beside goat2-host in a server archive and a desktop bundle (goat2-host finds it there before PATH). */
export const GOAT2_PEN_BINARY = "goat2-pen";
/**
 * The Rust Pen 2 node (Phase 4a-2, docs/design/devlog/2026-12-19-pen-rust-phase4a-2-packaging.md): built by
 * scripts/release/build-pen-rust.sh with the release version stamped and shipped beside goat2-pen in every bundle.
 * goat2-host runs it by default (Phase 4b); Go goat2-pen is the opt-out and the automatic fallback.
 */
export const GOAT2_PEN_RUST_BINARY = "goat2-pen-rust";
/** Both Pen 2 nodes a release bundle ships beside goat2-host, Go first. */
export const GOAT2_PEN_BINARIES = [GOAT2_PEN_BINARY, GOAT2_PEN_RUST_BINARY] as const;
export function serverPenRelPath(platform: ReleasePlatform): string { return platform === "windows" ? `${GOAT2_PEN_BINARY}.exe` : GOAT2_PEN_BINARY; }
export function serverPenRustRelPath(platform: ReleasePlatform): string { return platform === "windows" ? `${GOAT2_PEN_RUST_BINARY}.exe` : GOAT2_PEN_RUST_BINARY; }
/** Both Pen 2 nodes as file names for `platform` ([GOAT2_PEN_BINARIES]). */
export function serverPenRelPaths(platform: ReleasePlatform): readonly string[] { return [serverPenRelPath(platform), serverPenRustRelPath(platform)]; }

/**
 * The sandbox launcher (crates/goat2-sandbox) that starts agents behind the Vault fence. goat2-host looks for it in its
 * own folder. Linux and macOS only: Windows has no such fence and ships no launcher.
 */
export const GOAT2_SANDBOX_BINARY = "goat2-sandbox-exec";
export function serverSandboxRelPaths(platform: ReleasePlatform): readonly string[] { return platform === "windows" ? [] : [GOAT2_SANDBOX_BINARY]; }

/** The Aside ACP bridge sidecar (crates/goat2-aside-acp) shipped beside goat2-host in every new release bundle. */
export const GOAT2_ASIDE_ACP_BINARY = "aside-acp";
export function serverAsideAcpRelPath(platform: ReleasePlatform): string { return platform === "windows" ? `${GOAT2_ASIDE_ACP_BINARY}.exe` : GOAT2_ASIDE_ACP_BINARY; }

/**
 * Platforms whose desktop and server archives bundle the pinned cua-driver files beside goat2-host.
 * Linux is out until goat-cu rebuilds cua-driver-rs for the glibc 2.28 floor (verify-abi-floor.ts
 * LINUX_MAX_GLIBC_VERSION): the cua-driver-rs-v0.73.1-goat.2 Linux prebuilts need GLIBC_2.29/2.30, so
 * the release ABI audit refuses them. Without the bundle a Linux host runs a driver only from
 * GOAT2_CUA_DRIVER (driver.rs choose_executable), as before the bundling landed. To bring Linux back, add
 * "linux" here and to CUA_BUNDLED_OSES in crates/goat2-host-service/src/update/server_archive.rs, the
 * cua entries to linux_server_pieces in scripts/install-goat2-server.sh, and the fetch in goat2-release.yml
 * and scripts/build-goat2-server-archive.sh.
 */
export const CUA_DRIVER_BUNDLE_PLATFORMS: readonly ReleasePlatform[] = ["windows"];

/** Pinned cua-driver files for Linux and Windows (shipped only on CUA_DRIVER_BUNDLE_PLATFORMS). */
export const GOAT2_LINUX_CUA_ENTRIES = [
  "cua-driver",
  "cua-cursor-theme",
  "wayland-helper/install.sh",
  "wayland-helper/winrects@cua/metadata.json",
  "wayland-helper/winrects@cua/extension.js",
] as const;

export const GOAT2_LINUX_CUA_BINARIES = [
  "cua-driver",
  "cua-cursor-theme",
] as const;

export const GOAT2_WINDOWS_CUA_ENTRIES = [
  "cua-driver.exe",
  "cua-cursor-theme.exe",
  "cua-driver-uia.exe",
] as const;

export interface CuaDriverBundleOptions {
  /**
   * Explicit opt-in toggle to include Linux CUA driver entries/binaries for testing or once
   * goat-cu ships glibc <= 2.28 artifacts. Defaults to false (CUA_DRIVER_BUNDLE_PLATFORMS).
   */
  readonly includeLinuxCua?: boolean | undefined;
}

export function parseIncludeLinuxCuaEnv(
  env: Readonly<Record<string, string | undefined>> = process.env,
): boolean {
  const raw = env["GOAT2_BUNDLE_LINUX_CUA"]?.trim().toLowerCase();
  return raw === "1" || raw === "true";
}

export function isCuaDriverBundled(
  platform: ReleasePlatform,
  options?: CuaDriverBundleOptions,
): boolean {
  if (CUA_DRIVER_BUNDLE_PLATFORMS.includes(platform)) return true;
  return platform === "linux" && options?.includeLinuxCua === true;
}

export function serverCuaDriverEntries(
  platform: ReleasePlatform,
  options?: CuaDriverBundleOptions,
): readonly string[] {
  if (!isCuaDriverBundled(platform, options)) return [];
  if (platform === "linux") return GOAT2_LINUX_CUA_ENTRIES;
  if (platform === "windows") return GOAT2_WINDOWS_CUA_ENTRIES;
  return [];
}

export function serverCuaDriverBinaries(
  platform: ReleasePlatform,
  options?: CuaDriverBundleOptions,
): readonly string[] {
  if (!isCuaDriverBundled(platform, options)) return [];
  if (platform === "linux") return GOAT2_LINUX_CUA_BINARIES;
  if (platform === "windows") return GOAT2_WINDOWS_CUA_ENTRIES;
  return [];
}

/** The native speech engine folder beside goat2-host (goat2-host --speech-worker), staged by scripts/stage-speech-engine.sh
 * into build/speech-engine-deploy. */
export const SPEECH_ENGINE_DIR = "speech-engine";

/** Windows ARM64 has no transcribe.cpp native prebuild, so it ships no speech engine. */
export function speechEngineForTarget(platform: ReleasePlatform, arch: CrossArch): boolean {
  return !(platform === "windows" && arch === "arm64");
}

/** The engine library the speech worker loads (crates/goat2-host-speech/src/speech/worker/native.rs LIBRARY_FILE). */
export function speechEngineLibrary(platform: ReleasePlatform): string {
  return platform === "darwin" ? "libtranscribe.dylib" : platform === "windows" ? "transcribe.dll" : "libtranscribe.so";
}

/** The speech engine entries a target must hold, relative to the folder that holds goat2-host. */
export function speechEngineEntries(platform: ReleasePlatform, arch: CrossArch): readonly string[] {
  return speechEngineForTarget(platform, arch)
    ? [SPEECH_ENGINE_DIR + "/contract.json", SPEECH_ENGINE_DIR + "/" + speechEngineLibrary(platform)]
    : [];
}

/**
 * Stand-ins for the retired Node speech helper that every server archive still carries (with the speech engine). Hosts
 * from before the speech worker check a new archive with their own updater before running it, and that updater
 * requires these three entries (crates/goat2-host-service/src/update/server_archive.rs required_entries at c4a7d510bcb);
 * without them every such install refuses the update. New hosts and installers do not require them; the release
 * verifier does, so they cannot be dropped by accident. Remove once no supported host predates the speech worker.
 */
export const LEGACY_SPEECH_HELPER_ENTRIES = ["speech-helper/package.json", "speech-helper/dist/main.js", "speech-helper/node_modules/"] as const;

/**
 * Stand-ins for the retired Node browser helper. Hosts from before NE-3 check new archives with their own updater,
 * which requires these entries (server_archive.rs required_entries and the installers' piece lists before NE-3).
 * New hosts and installers do not require them; the release verifier does, so they cannot be dropped by accident.
 * Remove once no supported host predates NE-3.
 */
export const LEGACY_BROWSER_HELPER_ENTRIES = ["browser-helper/package.json", "browser-helper/dist/main.js", "browser-helper/node_modules/"] as const;

/**
 * Stand-ins required by updaters and installers from before EH-2 on every server target.
 * New hosts and installers do not require them; release verification does.
 * Remove once no supported host predates EH-2.
 */
export const LEGACY_ENGINE_HELPER_ENTRIES = ["engine-helper/package.json", "engine-helper/dist/main.js", "engine-helper/node_modules/"] as const;
/** Hosts from before Step 6B validate update archives with their own updater and installers,
 * which require these entries. Remove once no supported host predates Step 6B. */
export const LEGACY_FORGE_HELPER_ENTRIES = ["forge-helper/package.json", "forge-helper/dist/main.js", "forge-helper/node_modules/"] as const;

/** Where server archives carried a full Node runtime up to 0.1.0-nightly.20261226.4; now the path of its stand-in. */
export function legacyNodeStandInRelPath(platform: ReleasePlatform): string { return platform === "windows" ? "node/node.exe" : "node/bin/node"; }
/** The server archive binary the stand-in is a byte-for-byte copy of ([legacyNodeEntries]). */
export function legacyNodeStandInSource(platform: ReleasePlatform): string { return platform === "windows" ? "goat2-screen-cell.exe" : "goat2-screen-cell"; }
/**
 * Stand-ins for the retired server Node runtime, on every target. Updaters and installers up to
 * 0.1.0-nightly.20261226.4 require both entries as regular files and refuse the update unless the first one exits 0 for
 * "--version" (they never compare the version it prints). So the stand-in is a real program: a copy of
 * goat2-screen-cell, which every target already builds and signs, is about 2 MB and answers "--version". A script would
 * carry no code signature on macOS and cannot be an .exe on Windows. Nothing in GOAT runs it. New hosts and installers do
 * not require these entries; the release verifier does, and it refuses a program that differs from goat2-screen-cell
 * (such as a full Node runtime). Remove once no supported host predates v0.1.0, the first release without Node.
 */
export function legacyNodeEntries(platform: ReleasePlatform): readonly string[] { return [legacyNodeStandInRelPath(platform), "node/LICENSE"]; }

/** The legacy stand-ins a target's server archive carries (the same targets that once required the helper). */
export function legacyUpdateCompatEntries(platform: ReleasePlatform, arch: CrossArch): readonly string[] {
  return speechEngineForTarget(platform, arch)
    ? [...legacyNodeEntries(platform), ...LEGACY_BROWSER_HELPER_ENTRIES, ...LEGACY_ENGINE_HELPER_ENTRIES, ...LEGACY_FORGE_HELPER_ENTRIES, ...LEGACY_SPEECH_HELPER_ENTRIES]
    : [...legacyNodeEntries(platform), ...LEGACY_BROWSER_HELPER_ENTRIES, ...LEGACY_ENGINE_HELPER_ENTRIES, ...LEGACY_FORGE_HELPER_ENTRIES];
}
