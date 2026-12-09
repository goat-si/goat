// The app's build stamp: build-info.json in a packaged app, otherwise a description of this checkout by git
// (v1 DesktopAppIdentity). main.ts reads it while its module loads, before Electron's ready event, so nothing here
// may block (P4-A, Part 4 desktop boot): git runs asynchronously and its answer arrives later through onDescribed.
import { execFile } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";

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

/** What an unpackaged checkout shows until git answered, and when git cannot describe it. */
export const UNDESCRIBED_CHECKOUT: BuildInfo = Object.freeze({ commit: "unknown", branch: "unknown", dirty: false, builtAt: null });

/** Runs `git -C <repoRoot> <args>` and resolves its stdout; rejects when git fails. */
export type GitCommand = (repoRoot: string, args: readonly string[]) => Promise<string>;

const GIT_TIMEOUT_MS = 10_000;

export const execGit: GitCommand = (repoRoot, args) =>
  new Promise((resolve, reject) => {
    execFile("git", ["-C", repoRoot, ...args], { encoding: "utf8", timeout: GIT_TIMEOUT_MS, windowsHide: true }, (error, stdout) => {
      if (error) reject(error);
      else resolve(stdout);
    });
  });

/** This checkout's commit, branch and dirty flag, from three git calls run side by side. Never rejects. */
export async function describeCheckout(repoRoot: string, run: GitCommand = execGit): Promise<BuildInfo> {
  const git = (...args: string[]) => run(repoRoot, args).then((out) => out.trim(), () => "");
  const [commit, branch, status] = await Promise.all([
    // v1 DesktopAppIdentity COMMIT_HASH_DISPLAY_LENGTH = 12.
    git("rev-parse", "--short=12", "HEAD"),
    git("rev-parse", "--abbrev-ref", "HEAD"),
    git("status", "--porcelain"),
  ]);
  return { commit: commit || "unknown", branch: branch || "unknown", dirty: status !== "", builtAt: null };
}

/**
 * build-info.json in appPath when the package has one. Otherwise UNDESCRIBED_CHECKOUT at once, and git's description
 * of repoRoot through onDescribed once it answered.
 */
export function readBuildInfo(
  repoRoot: string,
  appPath: string,
  onDescribed: (described: BuildInfo) => void,
  run: GitCommand = execGit,
): BuildInfo {
  const file = join(appPath, "build-info.json");
  if (existsSync(file)) return JSON.parse(readFileSync(file, "utf8")) as BuildInfo;
  void describeCheckout(repoRoot, run).then(onDescribed);
  return UNDESCRIBED_CHECKOUT;
}

/** Shown in the title bar, About and desktop.log: `<branch> <commit>[+dirty]`. */
export const versionLabelOf = (build: BuildInfo): string => `${build.branch} ${build.commit}${build.dirty ? "+dirty" : ""}`;
