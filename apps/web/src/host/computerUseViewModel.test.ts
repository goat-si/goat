// @vitest-environment jsdom
// Settings > Computer use view model labels follow the active web language (GOAT 2 catalog, en + ko).
import { afterEach, describe, expect, it } from "vitest";
import type { ComputerUsePermissions } from "@goat2/contracts-rs";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";
import {
  cuaTroubleshootingTips,
  deriveComputerUseGrantStatus,
  deriveComputerUseHelperStatus,
  derivePlatformReadinessChecklist,
  isSafeRevealPath,
  nonMacPlatformGuidance,
} from "./computerUseViewModel.ts";

const MISSING = { state: "permission_missing", helperSource: "shared_goat1" } as unknown as ComputerUsePermissions;

afterEach(() => {
  setWebLocaleForTest(null);
});

describe("computerUseViewModel copy", () => {
  it("classifies a missing permission as a readiness issue", () => {
    const view = deriveComputerUseHelperStatus(MISSING);
    expect(view.readinessKind).toBe("permission_missing");
  });

  it("warns about missing permissions and targets the installed helper in the reset command", async () => {
    setWebLocaleForTest("ko");
    await loadWebLocale("ko");
    const view = deriveComputerUseHelperStatus(MISSING);
    expect(view.healthTone).toBe("warn");
    const tips = cuaTroubleshootingTips({ name: "Helper", bundleId: "si.goat.x", isHelperApp: true, source: "installed" });
    expect(tips.at(-1)).toContain("tccutil reset ScreenCapture si.goat.x");
  });

  it("validates Windows and POSIX reveal paths safely and rejects unsafe Windows paths", () => {
    expect(isSafeRevealPath("C:\\Users\\jun\\.goat2\\bin\\cua-driver.exe")).toBe(true);
    expect(isSafeRevealPath("D:\\Program Files\\GOAT 2\\cua-driver-uia.exe", "windows")).toBe(true);
    expect(isSafeRevealPath("C:/Users/jun/cua-driver.exe", "windows")).toBe(true);
    expect(isSafeRevealPath("/opt/goat/cua-driver", "linux")).toBe(true);
    expect(isSafeRevealPath("\\\\server\\share\\cua-driver.exe")).toBe(false);
    expect(isSafeRevealPath("C:relative\\cua-driver.exe")).toBe(false);
    expect(isSafeRevealPath("C:\\Users\\..\\Windows\\cmd.exe")).toBe(false);
    expect(isSafeRevealPath("C:\\Users\\jun\\driver.exe|calc")).toBe(false);
    expect(isSafeRevealPath("C:\\Users\\jun\\driver.exe:stream")).toBe(false);
    expect(isSafeRevealPath("/Applications/GOAT.app", "windows")).toBe(false);
    expect(isSafeRevealPath("C:\\Users\\jun\\cua-driver.exe", "macos")).toBe(false);
  });

  it("avoids macOS copy leaks on Windows and Linux and builds OS-specific readiness checklists", () => {
    const winMissing = {
      platform: "windows",
      state: "permission_missing",
      accessibility: "missing",
      screenRecording: "granted",
      helperPath: "C:\\Users\\jun\\.goat2\\cua-driver.exe",
      nextStep: null,
      checkedAt: 1730000000000,
    } as unknown as ComputerUsePermissions;
    const winView = deriveComputerUseHelperStatus(winMissing, { platform: "windows" });
    expect(winView.helperPath).toBe("C:\\Users\\jun\\.goat2\\cua-driver.exe");
    expect(winView.showInFinderPath).toBe("C:\\Users\\jun\\.goat2\\cua-driver.exe");
    expect(winView.statusSummary).not.toMatch(/macOS|Screen Recording/i);
    expect(winView.statusSummary).toContain("Windows");

    const linuxUnreachable = {
      platform: "linux",
      state: "helper_unreachable",
      accessibility: "unknown",
      screenRecording: "unknown",
      nextStep: null,
      checkedAt: 1730000000000,
    } as unknown as ComputerUsePermissions;
    const linuxView = deriveComputerUseHelperStatus(linuxUnreachable, { platform: "linux" });
    expect(linuxView.statusSummary).not.toMatch(/macOS/i);
    expect(linuxView.statusSummary).toContain("Retry");

    expect(nonMacPlatformGuidance("windows").detail).not.toMatch(/macOS/i);
    expect(nonMacPlatformGuidance("linux").detail).not.toMatch(/macOS|Accessibility and Screen Recording/i);

    const winChecklist = derivePlatformReadinessChecklist("windows", winMissing);
    expect(winChecklist.items.map((item) => item.id)).toEqual(["session", "uia_helper", "capture", "input"]);
    expect(winChecklist.tips.join(" ")).toMatch(/UAC.*UIPI.*Session 0/s);

    const linuxChecklist = derivePlatformReadinessChecklist("linux", linuxUnreachable);
    expect(linuxChecklist.items.map((item) => item.id)).toEqual(["display_server", "atspi", "capture", "input"]);
    expect(linuxChecklist.items.find((item) => item.id === "atspi")?.copyCommand).toContain("toolkit-accessibility true");
    expect(linuxChecklist.tips.join(" ")).toMatch(/AT-SPI.*Wayland.*X11/s);
  });

  it("surfaces Check failed and Host offline distinctly when permissionsError or capability === null (DF-507)", () => {
    const failed = deriveComputerUseHelperStatus(null, {
      capability: true,
      permissionsError: "Permission check timed out",
    });
    expect(failed.healthLabel).toBe("Check failed");
    expect(failed.healthTone).toBe("danger");
    expect(failed.statusSummary).toContain("Could not reach the host");
    expect(
      deriveComputerUseGrantStatus(undefined, { permissionsError: "Permission check timed out", capability: true }),
    ).toEqual({
      labelKey: "settings.computerUse.health.checkFailed",
      tone: "danger",
    });

    const offline = deriveComputerUseHelperStatus(null, { capability: null });
    expect(offline.healthLabel).toBe("Host offline");
    expect(offline.healthTone).toBe("muted");
    expect(offline.statusSummary).toContain("offline");
    expect(deriveComputerUseGrantStatus(undefined, { capability: null })).toEqual({
      labelKey: "settings.computerUse.status.hostOffline",
      tone: "muted",
    });

    // Real missing grant still shows Not allowed cleanly.
    expect(deriveComputerUseGrantStatus("missing", { capability: true })).toEqual({
      labelKey: "settings.computerUse.grant.notAllowed",
      tone: "warn",
    });
  });
});
