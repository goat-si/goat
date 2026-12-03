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
});
