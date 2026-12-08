import * as NodeFs from "node:fs";
import * as NodeOs from "node:os";
import * as NodePath from "node:path";
import { describe, expect, it } from "vitest";
import { BROWSER_INSTALL_HINT, discoverBrowserExecutable } from "../src/browserDiscovery.ts";

describe("discoverBrowserExecutable", () => {
  it("uses explicit executablePath when present on disk", () => {
    const result = discoverBrowserExecutable({
      executablePath: "/custom/bin/chromium",
      existsSync: (p) => p === "/custom/bin/chromium",
      playwrightExecutablePath: () => "/pw/chromium",
    });
    expect(result).toEqual({
      available: true,
      executablePath: "/custom/bin/chromium",
      source: "env",
    });
  });

  it("returns browser_not_installed with installHint when explicit executablePath is missing", () => {
    const result = discoverBrowserExecutable({
      executablePath: "/missing/bin/chromium",
      existsSync: (p) => p === "/pw/chromium" || p === "/usr/bin/google-chrome",
      playwrightExecutablePath: () => "/pw/chromium",
      platform: "linux",
    });
    expect(result).toEqual({
      available: false,
      errorCode: "browser_not_installed",
      message: "Configured Chromium/Chrome executable was not found at '/missing/bin/chromium'.",
      installHint: BROWSER_INSTALL_HINT,
    });
  });

  it("uses GOAT2_BROWSER_HELPER_EXECUTABLE env override and refuses missing env path", () => {
    const ok = discoverBrowserExecutable({
      env: { GOAT2_BROWSER_HELPER_EXECUTABLE: "/opt/chrome/chrome" },
      existsSync: (p) => p === "/opt/chrome/chrome",
      playwrightExecutablePath: () => undefined,
    });
    expect(ok).toEqual({
      available: true,
      executablePath: "/opt/chrome/chrome",
      source: "env",
    });

    const missing = discoverBrowserExecutable({
      env: { GOAT2_BROWSER_HELPER_EXECUTABLE: "/opt/missing/chrome" },
      existsSync: (p) => p === "/usr/bin/chromium",
      playwrightExecutablePath: () => undefined,
      platform: "linux",
    });
    expect(missing.available).toBe(false);
    if (!missing.available) {
      expect(missing.errorCode).toBe("browser_not_installed");
      expect(missing.installHint).toBe(BROWSER_INSTALL_HINT);
    }
  });

  it("prefers Playwright managed Chromium when available", () => {
    const result = discoverBrowserExecutable({
      env: {},
      platform: "linux",
      playwrightExecutablePath: () => "/cache/ms-playwright/chromium/chrome",
      existsSync: (p) => p === "/cache/ms-playwright/chromium/chrome" || p === "/usr/bin/google-chrome",
    });
    expect(result).toEqual({
      available: true,
      executablePath: "/cache/ms-playwright/chromium/chrome",
      source: "playwright",
    });
  });

  it("falls back to system Chrome/Chromium paths on linux, darwin, and win32", () => {
    const linux = discoverBrowserExecutable({
      env: {},
      platform: "linux",
      playwrightExecutablePath: () => {
        throw new Error("playwright missing");
      },
      existsSync: (p) => p === "/usr/bin/chromium-browser",
    });
    expect(linux).toEqual({
      available: true,
      executablePath: "/usr/bin/chromium-browser",
      source: "system",
    });

    const mac = discoverBrowserExecutable({
      env: {},
      platform: "darwin",
      playwrightExecutablePath: () => "/missing/pw",
      existsSync: (p) => p === "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
    });
    expect(mac).toEqual({
      available: true,
      executablePath: "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
      source: "system",
    });

    const win = discoverBrowserExecutable({
      env: { LocalAppData: "C:\\Users\\Dev\\AppData\\Local" },
      platform: "win32",
      playwrightExecutablePath: () => undefined,
      existsSync: (p) => p === "C:\\Users\\Dev\\AppData\\Local\\Google\\Chrome\\Application\\chrome.exe",
    });
    expect(win).toEqual({
      available: true,
      executablePath: "C:\\Users\\Dev\\AppData\\Local\\Google\\Chrome\\Application\\chrome.exe",
      source: "system",
    });
  });

  it("returns truthful browser_not_installed when no browser exists and never throws", () => {
    const result = discoverBrowserExecutable({
      env: {},
      platform: "linux",
      playwrightExecutablePath: () => {
        throw new Error("boom");
      },
      existsSync: () => {
        throw new Error("fs error");
      },
    });
    expect(result).toEqual({
      available: false,
      errorCode: "browser_not_installed",
      message: "No Chromium or Google Chrome executable was found on this host.",
      installHint: BROWSER_INSTALL_HINT,
    });
  });

  it("orders Windows Chrome, Chromium, Edge, then Brave across all roots", () => {
    const roots = ["C:\\PF", "C:\\PF86", "C:\\Local"];
    const paths = [
      "Google\\Chrome\\Application\\chrome.exe",
      "Chromium\\Application\\chrome.exe",
      "Microsoft\\Edge\\Application\\msedge.exe",
      "BraveSoftware\\Brave-Browser\\Application\\brave.exe",
    ].map((suffix) => roots.map((root) => NodePath.win32.join(root, suffix)));
    const discover = (available: string[]) => discoverBrowserExecutable({
      env: { ProgramFiles: roots[0], "ProgramFiles(x86)": roots[1], LocalAppData: roots[2] },
      platform: "win32",
      playwrightExecutablePath: () => undefined,
      existsSync: (p) => available.includes(p),
    });
    for (let i = 0; i < paths.length; i++) {
      const remaining = paths.slice(i).flat();
      expect(discover(remaining)).toEqual({ available: true, executablePath: paths[i]?.[0], source: "system" });
    }
    expect(discover([paths[0]![2]!, paths[1]![0]!])).toEqual({
      available: true, executablePath: paths[0]![2], source: "system",
    });
  });

  it("finds browsers in absolute PATH entries after fixed candidates", () => {
    const discover = (platform: NodeJS.Platform, env: Record<string, string>, available: string[]) =>
      discoverBrowserExecutable({
        platform, env, playwrightExecutablePath: () => undefined,
        existsSync: (p) => available.includes(p),
      });
    expect(discover("linux", { PATH: "relative:/opt/bin" }, ["relative/google-chrome", "/opt/bin/chromium"])).toEqual({
      available: true, executablePath: "/opt/bin/chromium", source: "system",
    });
    expect(discover("win32", { Path: "relative;C:\\Tools" }, ["relative\\chrome.exe", "C:\\Tools\\chromium.exe"])).toEqual({
      available: true, executablePath: "C:\\Tools\\chromium.exe", source: "system",
    });
    expect(discover("linux", { PATH: "relative" }, ["relative/google-chrome"]).available).toBe(false);
    expect(discover("linux", { PATH: "/opt/bin" }, ["/usr/bin/chromium", "/opt/bin/google-chrome"])).toEqual({
      available: true, executablePath: "/usr/bin/chromium", source: "system",
    });
    expect(discover("linux", { PATH: "/opt/bin" }, ["/opt/bin/chromium", "/opt/bin/google-chrome"])).toEqual({
      available: true, executablePath: "/opt/bin/google-chrome", source: "system",
    });
  });

  it("discovers verified chrome-headless-shell cache from GOAT2_DATA_DIR and GOAT2_CHROME_HEADLESS_SHELL_DIR as fallback", () => {
    const tmp = NodeFs.mkdtempSync(NodePath.join(NodeOs.tmpdir(), "goat2-browser-cache-"));
    try {
      const olderDir = NodePath.join(tmp, "tools", "chrome-headless-shell", "linux64", "156.0.0.1");
      const newerDir = NodePath.join(tmp, "tools", "chrome-headless-shell", "linux64", "157.0.8103.78");
      NodeFs.mkdirSync(olderDir, { recursive: true });
      NodeFs.mkdirSync(newerDir, { recursive: true });
      const olderBin = NodePath.join(olderDir, "chrome-headless-shell");
      const newerBin = NodePath.join(newerDir, "chrome-headless-shell");
      NodeFs.writeFileSync(olderBin, "#!/bin/sh\nexit 0\n");
      NodeFs.writeFileSync(newerBin, "#!/bin/sh\nexit 0\n");
      if (process.platform !== "win32") {
        NodeFs.chmodSync(olderBin, 0o755);
        NodeFs.chmodSync(newerBin, 0o755);
      }

      // Discovers newest verified cache binary via GOAT2_DATA_DIR when Playwright & system browsers are absent.
      const viaDataDir = discoverBrowserExecutable({
        env: { GOAT2_DATA_DIR: tmp, PATH: "/missing/bin" },
        platform: "linux",
        arch: "x64",
        playwrightExecutablePath: () => undefined,
        existsSync: () => false,
      });
      expect(viaDataDir).toEqual({
        available: true,
        executablePath: newerBin,
        source: "goat-cache",
      });

      // Discovers via explicit GOAT2_CHROME_HEADLESS_SHELL_DIR as well.
      const viaShellDir = discoverBrowserExecutable({
        env: { GOAT2_CHROME_HEADLESS_SHELL_DIR: NodePath.join(tmp, "tools", "chrome-headless-shell") },
        platform: "linux",
        arch: "x64",
        playwrightExecutablePath: () => undefined,
        existsSync: () => false,
      });
      expect(viaShellDir).toEqual({
        available: true,
        executablePath: newerBin,
        source: "goat-cache",
      });

      // System Chrome/Chromium still wins over goat-cache fallback.
      const systemWins = discoverBrowserExecutable({
        env: { GOAT2_DATA_DIR: tmp },
        platform: "linux",
        arch: "x64",
        playwrightExecutablePath: () => undefined,
        existsSync: (p) => p === "/usr/bin/chromium",
      });
      expect(systemWins).toEqual({
        available: true,
        executablePath: "/usr/bin/chromium",
        source: "system",
      });
    } finally {
      NodeFs.rmSync(tmp, { recursive: true, force: true });
    }
  });

  it("rejects symlinked or non-executable entries in chrome-headless-shell cache", () => {
    if (process.platform === "win32") return;
    const tmp = NodeFs.mkdtempSync(NodePath.join(NodeOs.tmpdir(), "goat2-browser-symlink-"));
    try {
      const outside = NodePath.join(tmp, "outside-bin");
      NodeFs.writeFileSync(outside, "#!/bin/sh\nexit 0\n");
      NodeFs.chmodSync(outside, 0o755);

      const cacheRoot = NodePath.join(tmp, "tools", "chrome-headless-shell");
      const symlinkVerDir = NodePath.join(cacheRoot, "mac-arm64", "158.0.0.1");
      NodeFs.mkdirSync(symlinkVerDir, { recursive: true });
      NodeFs.symlinkSync(outside, NodePath.join(symlinkVerDir, "chrome-headless-shell"));

      const nonExecVerDir = NodePath.join(cacheRoot, "mac-arm64", "157.0.0.1");
      NodeFs.mkdirSync(nonExecVerDir, { recursive: true });
      const nonExecBin = NodePath.join(nonExecVerDir, "chrome-headless-shell");
      NodeFs.writeFileSync(nonExecBin, "not-executable");
      NodeFs.chmodSync(nonExecBin, 0o644);

      const escapedDir = NodePath.join(tmp, "outside-dir");
      NodeFs.mkdirSync(escapedDir, { recursive: true });
      const escapedBin = NodePath.join(escapedDir, "chrome-headless-shell");
      NodeFs.writeFileSync(escapedBin, "#!/bin/sh\nexit 0\n");
      NodeFs.chmodSync(escapedBin, 0o755);
      NodeFs.symlinkSync(escapedDir, NodePath.join(cacheRoot, "mac-arm64", "159.0.0.1"));

      const result = discoverBrowserExecutable({
        env: { GOAT2_CHROME_HEADLESS_SHELL_DIR: cacheRoot },
        platform: "darwin",
        arch: "arm64",
        playwrightExecutablePath: () => undefined,
        existsSync: () => false,
      });
      expect(result.available).toBe(false);

      // Adding a valid regular executable version below the symlinked 159.0.0.1 resolves safely to it.
      const validDir = NodePath.join(cacheRoot, "mac-arm64", "156.0.0.1");
      NodeFs.mkdirSync(validDir, { recursive: true });
      const validBin = NodePath.join(validDir, "chrome-headless-shell");
      NodeFs.writeFileSync(validBin, "#!/bin/sh\nexit 0\n");
      NodeFs.chmodSync(validBin, 0o755);
      const fallbackResult = discoverBrowserExecutable({
        env: { GOAT2_CHROME_HEADLESS_SHELL_DIR: cacheRoot },
        platform: "darwin",
        arch: "arm64",
        playwrightExecutablePath: () => undefined,
        existsSync: () => false,
      });
      expect(fallbackResult).toEqual({
        available: true,
        executablePath: validBin,
        source: "goat-cache",
      });
    } finally {
      NodeFs.rmSync(tmp, { recursive: true, force: true });
    }
  });

  it("does not blindly suggest npx on server-only hosts without npx on PATH", () => {
    expect(BROWSER_INSTALL_HINT).not.toContain("npx");
    const serverOnly = discoverBrowserExecutable({
      env: { PATH: "/nonexistent-server-bin" },
      platform: "linux",
      arch: "x64",
      playwrightExecutablePath: () => undefined,
      existsSync: () => false,
    });
    expect(serverOnly.available).toBe(false);
    if (!serverOnly.available) {
      expect(serverOnly.installHint).not.toContain("npx");
    }

    const withNpx = discoverBrowserExecutable({
      env: { PATH: "/usr/local/bin" },
      platform: "linux",
      arch: "x64",
      playwrightExecutablePath: () => undefined,
      existsSync: (p) => p === "/usr/local/bin/npx",
    });
    expect(withNpx.available).toBe(false);
    if (!withNpx.available) {
      expect(withNpx.installHint).toContain("npx playwright install chromium");
    }
  });
});
