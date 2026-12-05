// Where the bundled Cursor SDK can run. @cursor/sdk loads a native package named
// @cursor/sdk-<platform>-<arch> from its optionalDependencies; 1.2.0 (and every later release up to 1.5.5,
// checked 2026-12-05) ships none for win32-arm64, so pnpm installs nothing there and the real SDK cannot load.
// test/cursor-platform.test.ts keeps this list equal to the installed SDK's optionalDependencies.
export const CURSOR_SDK_VERSION = "1.2.0";
export const CURSOR_NATIVE_TARGETS: readonly string[] = ["darwin-arm64", "darwin-x64", "linux-arm64", "linux-x64", "win32-x64"];

function platformLabel(platform: string, arch: string): string {
  if (platform === "win32" && arch === "arm64") return "Windows on Arm";
  return `${platform}-${arch}`;
}

/** The reason Cursor cannot run on this machine, or undefined when the SDK ships a native build for it. */
export function cursorPlatformUnsupported(platform: string = process.platform, arch: string = process.arch): string | undefined {
  if (CURSOR_NATIVE_TARGETS.includes(`${platform}-${arch}`)) return undefined;
  return `Cursor is not available on ${platformLabel(platform, arch)}: the Cursor SDK (@cursor/sdk ${CURSOR_SDK_VERSION}) has no native build for ${platform}-${arch}.`;
}
