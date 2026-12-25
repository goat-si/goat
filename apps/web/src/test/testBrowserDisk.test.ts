import { readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";

import { testBrowserDiskProblem, type TestBrowserPlace } from "./testBrowserDisk.ts";

const STARTUP = 1;
const SYSTEM = 2;
const EXTERNAL = 3;

// /Users/dev/.cache/goat2 is a link to the external disk, as on a Mac that keeps its scratch folders there.
const DISKS: Record<string, number> = {
  "/": SYSTEM,
  "/System/Volumes/Data": STARTUP,
  "/Users/dev": STARTUP,
  "/Users/dev/Library/Caches/ms-playwright": STARTUP,
  "/Users/dev/.cache/goat2": EXTERNAL,
  "/Volumes/SSD": EXTERNAL,
  "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome": STARTUP,
};

const problem = (env: TestBrowserPlace["env"], more: Partial<TestBrowserPlace> = {}) =>
  testBrowserDiskProblem({ platform: "darwin", env, home: "/Users/dev", cwd: "/Volumes/SSD/worktree/apps/web", diskOf: (file) => DISKS[file], ...more });

describe("test browser disk", () => {
  it("accepts the normal cache and an installed Chrome, also from a worktree on an external disk", () => {
    expect(problem({})).toBeNull();
    expect(problem({ GOAT2_PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH: "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" })).toBeNull();
  });

  it("refuses a browser folder on another disk before it is installed, also through a link", () => {
    expect(problem({ PLAYWRIGHT_BROWSERS_PATH: "/Volumes/SSD/scratch/pw" })).toContain("/Volumes/SSD/scratch/pw");
    expect(problem({ PLAYWRIGHT_BROWSERS_PATH: "/Users/dev/.cache/goat2/scratch/lane/pw" })).toContain("startup disk");
  });

  it("refuses browsers kept in node_modules of a worktree there, and an executable there", () => {
    expect(problem({ PLAYWRIGHT_BROWSERS_PATH: "0" })).toContain("node_modules");
    expect(problem({ PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH: "/Volumes/SSD/pw/chrome-headless-shell" })).toContain("chrome-headless-shell");
  });

  it("refuses a default cache that was moved to another disk", () => {
    const moved: Record<string, number> = { ...DISKS, "/Users/dev/Library/Caches/ms-playwright": EXTERNAL };
    expect(problem({}, { diskOf: (file) => moved[file] })).toContain("ms-playwright");
  });

  it("checks nothing on other systems", () => {
    expect(problem({ PLAYWRIGHT_BROWSERS_PATH: "/Volumes/SSD/pw" }, { platform: "linux" })).toBeNull();
  });

  it("is asked by every Playwright config", () => {
    const web = path.resolve(import.meta.dirname, "../..");
    const configs = readdirSync(web).filter((name) => /^playwright.*\.config\.ts$/.test(name));
    expect(configs.length).toBeGreaterThan(0);
    const without = configs.filter((name) => !/e2e\/support\/gitEnv\.ts|requireTestBrowserOnStartupDisk\(\)/.test(readFileSync(path.join(web, name), "utf8")));
    expect(without).toEqual([]);
  });
});
