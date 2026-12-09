import { execFileSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { app } from "electron";

export interface BuildInfo {
  readonly commit: string;
  readonly branch: string;
  readonly dirty: boolean;
  readonly builtAt: string | null;
  /** The build kept the Node inspector (GOAT2_DEV_INSPECT=1 at build time). */
  readonly inspect?: boolean;
  /** Build channel stamped by scripts/build-dev-app.sh --channel; absent means Dev. */
  readonly channel?: string;
  /** The bundled goat2-host's version (apps/desktop/scripts/write-build-info.ts); absent in dev checkouts and older bundles. */
  readonly hostVersion?: string;
}

/** build-info.json when the package has one, otherwise git describe of this checkout (v1 DesktopAppIdentity). */
export function readBuildInfo(repoRoot: string): BuildInfo {
  const file = join(app.getAppPath(), "build-info.json");
  if (existsSync(file)) return JSON.parse(readFileSync(file, "utf8")) as BuildInfo;
  const git = (...args: string[]) => {
    try {
      return execFileSync("git", ["-C", repoRoot, ...args], { encoding: "utf8", windowsHide: true }).trim();
    } catch {
      return "";
    }
  };
  return {
    // v1 DesktopAppIdentity COMMIT_HASH_DISPLAY_LENGTH = 12.
    commit: git("rev-parse", "--short=12", "HEAD") || "unknown",
    branch: git("rev-parse", "--abbrev-ref", "HEAD") || "unknown",
    dirty: git("status", "--porcelain") !== "",
    builtAt: null,
  };
}
