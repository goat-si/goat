// Server archive layout: where the pinned Node, hc, ONNX Runtime and the pinned cua-driver files sit inside a server
// archive. Pure path data with no runtime imports, so release-types.ts re-exports it without an import cycle.
import type { ReleasePlatform } from "./release-types.ts";

export function serverNodeRelPath(platform: ReleasePlatform): string { return platform === "windows" ? "node/node.exe" : "node/bin/node"; }
export function serverHcRelPath(platform: ReleasePlatform): string { return platform === "windows" ? "hc.exe" : "hc"; }
export function serverOrtRelPath(platform: ReleasePlatform): string | null { return platform === "linux" ? "libonnxruntime.so" : platform === "windows" ? "onnxruntime.dll" : null; }

/**
 * Platforms whose desktop and server archives bundle the pinned cua-driver files beside goat2-host.
 * Linux needs a cua-driver-rs build within the glibc 2.28 floor (verify-abi-floor.ts
 * LINUX_MAX_GLIBC_VERSION); goat-cu builds its Linux assets against glibc 2.28 from
 * cua-driver-rs-v0.73.1-goat.3 on. To drop a platform again, remove it here and from CUA_BUNDLED_OSES in
 * crates/goat2-host-service/src/update/server_archive.rs, and for Linux also the cua entries of
 * linux_server_pieces in scripts/install-goat2-server.sh and the fetch in goat2-release.yml and
 * scripts/build-goat2-server-archive.sh.
 */
export const CUA_DRIVER_BUNDLE_PLATFORMS: readonly ReleasePlatform[] = ["linux", "windows"];

/** Pinned cua-driver files for Linux and Windows (shipped only on CUA_DRIVER_BUNDLE_PLATFORMS). */
export const GOAT2_LINUX_CUA_ENTRIES = [
  "cua-driver",
  "cua-cursor-theme",
  "wayland-helper/install.sh",
  "wayland-helper/winrects@cua/metadata.json",
  "wayland-helper/winrects@cua/extension.js",
] as const;

export const GOAT2_WINDOWS_CUA_ENTRIES = [
  "cua-driver.exe",
  "cua-cursor-theme.exe",
  "cua-driver-uia.exe",
] as const;

export function serverCuaDriverEntries(platform: ReleasePlatform): readonly string[] {
  if (!CUA_DRIVER_BUNDLE_PLATFORMS.includes(platform)) return [];
  if (platform === "linux") return GOAT2_LINUX_CUA_ENTRIES;
  if (platform === "windows") return GOAT2_WINDOWS_CUA_ENTRIES;
  return [];
}

export function serverCuaDriverBinaries(platform: ReleasePlatform): readonly string[] {
  if (!CUA_DRIVER_BUNDLE_PLATFORMS.includes(platform)) return [];
  if (platform === "linux") return ["cua-driver", "cua-cursor-theme"];
  if (platform === "windows") return GOAT2_WINDOWS_CUA_ENTRIES;
  return [];
}
