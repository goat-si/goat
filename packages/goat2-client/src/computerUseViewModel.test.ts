import type { ComputerUsePermissions } from "@goat2/contracts-rs";
import { describe, expect, it } from "vitest";
import {
  cuaTroubleshootingTips,
  cuaWaitingHint,
  deriveComputerUseGrantStatus,
  deriveComputerUseHelperStatus,
  derivePlatformReadinessChecklist,
  formatCheckedAt,
  isHelperUnreachable,
  isSafeRevealPath,
  nonMacPlatformGuidance,
  resolveComputerUseCursorSettings,
  resolvePermissionGuideTarget,
  sendCursorSettingsPatch,
  type ComputerUseTranslate,
} from "./computerUseViewModel.ts";

// A catalog that echoes the key (and its variables), so each label shows which entry it came from.
const t: ComputerUseTranslate = (key, vars) => (vars ? `${key} ${JSON.stringify(vars)}` : key);
const perms = (fields: Record<string, unknown>) => ({ platform: "macos", checkedAt: 5, ...fields }) as unknown as ComputerUsePermissions;

describe("deriveComputerUseHelperStatus", () => {
  it("tells an unanswered helper apart from a missing grant", () => {
    const unreachable = perms({ state: "unknown", diagnosticReason: "The helper did not answer in 5s" });
    expect(isHelperUnreachable(unreachable)).toBe(true);
    const view = deriveComputerUseHelperStatus(unreachable, t, { capability: true });
    expect(view.readinessKind).toBe("helper_unreachable");
    expect(view.permissionMissing).toBe(false);
    expect(view.healthLabel).toBe("settings.computerUse.health.unreachable");
    expect(view.healthTone).toBe("warn");

    const missing = perms({ state: "permission_missing", diagnosticReason: "helper timed out" });
    expect(isHelperUnreachable(missing)).toBe(false);
    expect(deriveComputerUseHelperStatus(missing, t).readinessKind).toBe("permission_missing");
  });

  it("lets the master toggle and the poll error win, and labels a shared GOAT 1 helper by contract source", () => {
    const ready = perms({ state: "ready", helperSource: "shared_goat1", enabled: true });
    const off = deriveComputerUseHelperStatus(ready, t, { enabled: false });
    expect(off.readinessKind).toBe("disabled");
    expect(off.statusSummary).toBe("settings.computerUse.summary.disabled");
    expect(off.isSharedHelper).toBe(true);
    expect(off.sourceBadge).toBe("settings.computerUse.source.shared");

    const failed = deriveComputerUseHelperStatus(null, t, { capability: true, permissionsError: "timeout" });
    expect(failed.healthLabel).toBe("settings.computerUse.health.checkFailed");
    expect(failed.healthTone).toBe("danger");
    expect(deriveComputerUseHelperStatus(null, t, { capability: true }).sourceBadge).toBe("settings.computerUse.source.checking");
  });

  it("uses platform copy for Windows and drops unsafe reveal paths", () => {
    const view = deriveComputerUseHelperStatus(
      perms({ platform: "windows", state: "permission_missing", helperPath: "\\\\server\\share\\h.exe", showInFinderPath: "C:\\GOAT\\helper.exe" }),
      t,
    );
    expect(view.statusSummary).toBe("settings.computerUse.summary.permissionMissingWindows");
    expect(view.helperPath).toBeNull();
    expect(view.showInFinderPath).toBe("C:\\GOAT\\helper.exe");
  });
});

describe("reveal paths and the permission guide target", () => {
  it("accepts absolute POSIX and drive paths and rejects UNC, traversal, flags, streams and control characters", () => {
    expect(isSafeRevealPath("/Applications/GOAT.app", "macos")).toBe(true);
    expect(isSafeRevealPath("C:/GOAT/helper.exe", "windows")).toBe(true);
    for (const bad of ["//host/share", "/a/../b", "-rf", "relative/p", "/a\nb"]) expect(isSafeRevealPath(bad)).toBe(false);
    expect(isSafeRevealPath("C:\\a:stream", "windows")).toBe(false);
    expect(isSafeRevealPath("C:\\GOAT\\x.exe", "macos")).toBe(false);
  });

  it("prefers helperPath, needs an .app bundle and carries the grantee name", () => {
    expect(
      resolvePermissionGuideTarget(perms({ helperPath: "/Applications/H.app", showInFinderPath: "/Other.app", grantee: { name: "GOAT Computer Use", bundleId: "b" } })),
    ).toEqual({ bundlePath: "/Applications/H.app", name: "GOAT Computer Use" });
    expect(resolvePermissionGuideTarget(perms({ helperPath: "/usr/bin/h", showInFinderPath: "/Other.app" }))).toEqual({ bundlePath: "/Other.app" });
    expect(resolvePermissionGuideTarget(perms({ helperPath: "/usr/bin/h" }))).toBeUndefined();
  });
});

describe("tips, hints, grants and platform checklists", () => {
  it("offers the tccutil reset only with a bundle id, and the helper switch tip only for a helper app", () => {
    const tips = cuaTroubleshootingTips({ name: "H", bundleId: "si.goat.cu", isHelperApp: true, source: "installed", t });
    expect(tips[0]).toBe('settings.computerUse.tips.notAllowedHelperApp {"name":"H"}');
    expect(tips).toContain('settings.computerUse.tips.onlyThisSwitch {"name":"H"}');
    expect(tips.at(-1)).toBe('settings.computerUse.tips.tccutilReset {"bundleId":"si.goat.cu"}');
    const appTips = cuaTroubleshootingTips({ name: "H", bundleId: null, isHelperApp: false, source: "app", t });
    expect(appTips.some((tip) => tip.includes("tccutil") || tip.includes("onlyThisSwitch"))).toBe(false);
    expect(cuaWaitingHint({ name: "H", isHelperApp: false, t })).toBe('settings.computerUse.waitingHint.app {"name":"H"}');
  });

  it("separates a failed check and an offline host from a missing grant", () => {
    expect(deriveComputerUseGrantStatus("missing")).toEqual({ labelKey: "settings.computerUse.grant.notAllowed", tone: "warn" });
    expect(deriveComputerUseGrantStatus(undefined, { permissionsError: "boom" }).labelKey).toBe("settings.computerUse.health.checkFailed");
    expect(deriveComputerUseGrantStatus(undefined, { capability: null }).labelKey).toBe("settings.computerUse.status.hostOffline");
  });

  it("flags Session 0 on Windows and prefers host preflight items", () => {
    const session0 = derivePlatformReadinessChecklist("windows", perms({ platform: "windows", state: "unknown", diagnosticReason: "running in Session 0" }), t);
    expect(session0.items.find((i) => i.id === "session")?.status).toBe("unavailable");
    expect(session0.tips).toHaveLength(4);
    const hostItems = [{ id: "x", status: "ready", title: "X", detail: "d" }];
    expect(derivePlatformReadinessChecklist("linux", perms({ platform: "linux", preflightItems: hostItems }), t).items).toBe(hostItems);
    const x11 = derivePlatformReadinessChecklist("linux", perms({ platform: "linux", state: "ready", displayServer: "x11" }), t);
    expect(x11.items.find((i) => i.id === "capture")?.copyCommand).toContain("xcompmgr");
    expect(nonMacPlatformGuidance("unknown", t).title).toBe("settings.computerUse.guidance.otherTitle");
  });
});

describe("cursor settings and checked-at time", () => {
  it("fills cursor defaults and sends only the fields a patch sets", async () => {
    expect(resolveComputerUseCursorSettings({ cursorNameLabel: "bogus" } as never)).toEqual({ showAgentCursor: true, cursorNameLabel: "minimal", cursorWindowBorder: true });
    const patches: unknown[] = [];
    await sendCursorSettingsPatch(async (patch) => {
      patches.push(patch);
      return { type: "command_result", reqId: "r", ok: true } as never;
    }, { cursorWindowBorder: false });
    expect(patches).toEqual([{ cursorWindowBorder: false }]);
  });

  it("formats no time for an unset or invalid check", () => {
    expect(formatCheckedAt(null, "en")).toBeNull();
    expect(formatCheckedAt(0, "en")).toBeNull();
    expect(formatCheckedAt(Number.NaN, "en")).toBeNull();
    expect(formatCheckedAt(Date.UTC(2026, 0, 1, 12, 34, 56), "en")).toMatch(/\d{2}:\d{2}:\d{2}/);
  });
});

describe("driver not installed and the Linux session checks", () => {
  const session = (fields: Record<string, unknown> = {}) => ({
    displayServer: "x11",
    session: "ready",
    atspi: "ready",
    capture: "ready",
    input: "limited",
    uinputWritable: false,
    ...fields,
  });

  it("names an installable host Not installed, not driver unavailable", () => {
    const view = deriveComputerUseHelperStatus(
      perms({ platform: "linux", state: "driver_unavailable", driverState: "not_installed", linuxSession: session() }),
      t,
      { capability: true, platform: "linux" },
    );
    expect(view.driverInstallable).toBe(true);
    expect(view.healthLabel).toBe("settings.computerUse.health.driverNotInstalled");
    expect(view.healthTone).toBe("warn");
    expect(view.statusSummary).toBe("settings.computerUse.summary.driverNotInstalled");
    expect(view.displayServer).toBe("x11");
    const missing = deriveComputerUseHelperStatus(perms({ platform: "linux", state: "driver_unavailable", driverState: "missing" }), t, { capability: true, platform: "linux" });
    expect(missing.driverInstallable).toBe(false);
    expect(missing.healthLabel).toBe("settings.computerUse.health.driverUnavailable");
  });

  it("takes each Linux check from the host session, never Unavailable just because no driver is installed", () => {
    const ready = derivePlatformReadinessChecklist("linux", perms({ platform: "linux", state: "driver_unavailable", driverState: "not_installed", linuxSession: session() }), t);
    const status = (id: string) => ready.items.find((i) => i.id === id);
    expect(status("display_server")?.status).toBe("ready");
    expect(status("atspi")?.status).toBe("ready");
    expect(status("atspi")?.copyCommand).toBeUndefined();
    expect(status("capture")?.status).toBe("ready");
    expect(status("input")?.status).toBe("limited");
    expect(status("input")?.detail).toBe("settings.computerUse.linux.inputUinputDetail");
    expect(status("input")?.copyCommand).toContain('GROUP="uinput"');
    expect(status("input")?.copyCommand).not.toContain("-aG input ");

    const fixes = derivePlatformReadinessChecklist(
      "linux",
      perms({ platform: "linux", linuxSession: session({ atspi: "action_needed", capture: "limited", input: "ready", uinputWritable: true }) }),
      t,
    );
    expect(fixes.items.find((i) => i.id === "atspi")?.copyCommand).toContain("toolkit-accessibility true");
    expect(fixes.items.find((i) => i.id === "capture")?.copyCommand).toContain("xcompmgr");
    expect(fixes.items.find((i) => i.id === "input")?.copyCommand).toBeUndefined();
    // A newer status reads as waiting, never as ready.
    const newer = derivePlatformReadinessChecklist("linux", perms({ platform: "linux", linuxSession: session({ session: "from_the_future" }) }), t);
    expect(newer.items.find((i) => i.id === "display_server")?.status).toBe("waiting");
  });
});


describe("Linux readiness (#5679)", () => {
  const session = (fields: Record<string, unknown> = {}) => ({
    displayServer: "x11",
    session: "ready",
    atspi: "ready",
    capture: "ready",
    input: "ready",
    ...fields,
  });
  const linux = (fields: Record<string, unknown>) =>
    deriveComputerUseHelperStatus(perms({ platform: "linux", state: "ready", driverState: "installed", ...fields }), t, {
      platform: "linux",
      capability: true,
    });

  it("reads Partly ready while AT-SPI needs action and capture is limited, and names the installed driver", () => {
    const view = linux({ linuxSession: session({ atspi: "action_needed", capture: "limited" }) });
    expect(view.readinessKind).toBe("ready");
    expect(view.healthLabel).toBe("settings.computerUse.health.partlyReady");
    expect(view.healthTone).toBe("warn");
    expect(view.statusSummary).toBe("settings.computerUse.summary.readyLinuxPartial");
    expect(view.sourceBadge).toBe("settings.computerUse.source.driverInstalled");
    expect(view.driverInstalled).toBe(true);
  });

  it("counts foreground-only X11 input as a gap, and portal checks that ask on first use as none", () => {
    expect(linux({ linuxSession: session({ input: "limited" }) }).linuxGaps).toBe(true);
    expect(linux({ linuxSession: session({ atspi: "unavailable" }) }).linuxGaps).toBe(true);
    const wayland = linux({ linuxSession: session({ displayServer: "wayland", capture: "waiting", input: "waiting" }) });
    expect(wayland.linuxGaps).toBe(false);
    expect(wayland.healthLabel).toBe("settings.computerUse.health.ready");
  });

  it("reads Ready for a fully ready Linux session and keeps other states and macOS copy", () => {
    const ready = linux({ linuxSession: session() });
    expect(ready.healthLabel).toBe("settings.computerUse.health.ready");
    expect(ready.healthTone).toBe("ready");
    expect(ready.statusSummary).toBe("settings.computerUse.summary.ready");
    expect(linux({ state: "driver_unavailable", driverState: "not_installed", linuxSession: session({ atspi: "action_needed" }) }).healthLabel).toBe(
      "settings.computerUse.health.driverNotInstalled",
    );
    const mac = deriveComputerUseHelperStatus(perms({ state: "ready", driverState: "installed" }), t, { platform: "macos" });
    expect(mac.sourceBadge).toBe("settings.computerUse.source.notDetected");
    expect(mac.statusSummary).toBe("settings.computerUse.summary.ready");
    expect(mac.driverInstalled).toBe(false);
    // A driver version alone never contradicts the host's own driverState.
    expect(linux({ driverState: "not_installed", driverVersion: "0.73.1", linuxSession: session() }).driverInstalled).toBe(false);
    expect(linux({ driverState: undefined, driverVersion: "0.73.1", linuxSession: session() }).driverInstalled).toBe(true);
  });
});
