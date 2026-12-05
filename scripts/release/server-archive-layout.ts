// Server archive layout: where the pinned Node, hc, ONNX Runtime and the pinned cua-driver files sit inside a server
// archive. Pure path data with no runtime imports, so release-types.ts re-exports it without an import cycle.
import type { ReleasePlatform } from "./release-types.ts";

export function serverNodeRelPath(platform: ReleasePlatform): string { return platform === "windows" ? "node/node.exe" : "node/bin/node"; }
export function serverHcRelPath(platform: ReleasePlatform): string { return platform === "windows" ? "hc.exe" : "hc"; }
export function serverOrtRelPath(platform: ReleasePlatform): string | null { return platform === "linux" ? "libonnxruntime.so" : platform === "windows" ? "onnxruntime.dll" : null; }

/** Pinned cua-driver files shipped beside goat2-host on Linux and Windows. */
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
  if (platform === "linux") return GOAT2_LINUX_CUA_ENTRIES;
  if (platform === "windows") return GOAT2_WINDOWS_CUA_ENTRIES;
  return [];
}

export function serverCuaDriverBinaries(platform: ReleasePlatform): readonly string[] {
  if (platform === "linux") return ["cua-driver", "cua-cursor-theme"];
  if (platform === "windows") return GOAT2_WINDOWS_CUA_ENTRIES;
  return [];
}
