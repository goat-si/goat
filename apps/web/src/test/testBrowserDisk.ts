// Test browsers run from this Mac's startup disk only.
//
// Chromium's GPU process makes itself responsible for its own privacy checks and opens the files next to its executable.
// On an external disk macOS therefore asks for that copy of the browser, whatever the GOAT host may already open, and each
// ad-hoc signed copy counts as a new program. Until somebody answers, file access of other programs waits behind the
// question (docs/design/devlog/2026-12-25-macos-removable-volume-prompt-after-update.md).
import { statSync } from "node:fs";
import { homedir } from "node:os";
import path from "node:path";

export interface TestBrowserPlace {
  readonly platform: NodeJS.Platform;
  readonly env: Readonly<Record<string, string | undefined>>;
  readonly home: string;
  readonly cwd: string;
  /** The disk a path is on, links followed; undefined when nothing is there. */
  readonly diskOf: (file: string) => number | undefined;
}

/** The browser an explicit executable, PLAYWRIGHT_BROWSERS_PATH or Playwright's default cache names. */
function browserPlace({ env, home, cwd }: TestBrowserPlace): string {
  const executable = env.GOAT2_PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH || env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH;
  if (executable) return path.resolve(cwd, executable);
  const browsers = env.PLAYWRIGHT_BROWSERS_PATH;
  // Playwright keeps the browsers in node_modules for "0".
  if (browsers === "0") return path.join(cwd, "node_modules");
  return browsers ? path.resolve(cwd, browsers) : path.join(home, "Library/Caches/ms-playwright");
}

/** Why the test browser must not start from where it is, or null. */
export function testBrowserDiskProblem(place: TestBrowserPlace): string | null {
  if (place.platform !== "darwin") return null;
  const browser = browserPlace(place);
  let existing = browser;
  while (place.diskOf(existing) === undefined && path.dirname(existing) !== existing) existing = path.dirname(existing);
  const disk = place.diskOf(existing);
  if (disk === place.diskOf("/System/Volumes/Data") || disk === place.diskOf("/")) return null;
  return `The test browser is not on this Mac's startup disk: ${browser}. macOS would ask for permission for this copy and hold other programs until somebody answers. Unset PLAYWRIGHT_BROWSERS_PATH (and any *PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH) and run "pnpm --filter @goat2/web exec playwright install chromium".`;
}

export function requireTestBrowserOnStartupDisk(): void {
  const problem = testBrowserDiskProblem({
    platform: process.platform,
    env: process.env,
    home: homedir(),
    cwd: process.cwd(),
    diskOf: (file) => statSync(file, { throwIfNoEntry: false })?.dev,
  });
  if (problem !== null) throw new Error(problem);
}
