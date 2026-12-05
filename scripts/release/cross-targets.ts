import type { CrossArch, CrossPlatform } from "./release-types.ts";

export const CROSS_TARGETS: ReadonlyArray<{ readonly platform: CrossPlatform; readonly arch: CrossArch }> = [
  { platform: "linux", arch: "x64" },
  { platform: "linux", arch: "arm64" },
  { platform: "windows", arch: "x64" },
  { platform: "windows", arch: "arm64" },
];
