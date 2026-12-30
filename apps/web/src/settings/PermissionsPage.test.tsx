// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";
import {
  PermissionsSettingsMain,
  grantLabel,
  notificationLabel,
  permissionsAvailable,
  resolveWindowsSettingsUri,
  watchVisiblePermissions,
} from "./PermissionsPage.tsx";
import { readComputerUsePermissions, HostCapabilityFeed } from "../host/computerUsePermissions.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const validPermissions = {
  platform: "macos", state: "ready", accessibility: "unknown", screenRecording: "granted",
  nextStep: null, panes: { accessibility: { url: "x:accessibility", name: "Accessibility" }, screenRecording: { url: "x:screen", name: "Screen" } }, checkedAt: 1730000000000,
};

const { command, watch, client } = vi.hoisted(() => {
  const command = vi.fn();
  const watch = vi.fn();
  return { command, watch, client: { command, watchPermissionsCapability: watch } };
});
vi.mock("../host/HostProvider.tsx", () => ({ useClient: () => client }));

const permReply = (p: unknown) => ({ ok: true, value: { computerUsePermissions: p } });
const readPerm = (p: unknown) => readComputerUsePermissions(true, vi.fn().mockResolvedValue(permReply(p)));
const setDesktop = (value: unknown) => Object.defineProperty(window, "goat2Desktop", { configurable: true, value });
const setClipboard = (value: unknown) => Object.defineProperty(navigator, "clipboard", { configurable: true, value });

const cleanups: Array<() => Promise<void>> = [];

async function mountPermissions(opts: {
  perms?: unknown;
  cap?: boolean | null;
  desktop?: Record<string, unknown>;
  setupCommand?: () => void;
} = {}) {
  command.mockReset();
  watch.mockImplementation((cb) => { cb(opts.cap === undefined ? true : opts.cap); return () => {}; });
  if (opts.setupCommand) opts.setupCommand();
  else if (opts.perms !== undefined) command.mockResolvedValue(permReply(opts.perms));
  setDesktop(opts.desktop ?? { platform: "darwin", openSystemSettings: vi.fn() });
  const el = document.createElement("div");
  document.body.append(el);
  const root = createRoot(el);
  let unmounted = false;
  const unmount = async () => {
    if (unmounted) return;
    unmounted = true;
    await act(async () => root.unmount());
    el.remove();
  };
  cleanups.push(unmount);
  await act(async () => { root.render(<PermissionsSettingsMain />); await Promise.resolve(); });
  return { el, unmount };
}

afterEach(async () => {
  for (const cleanup of cleanups.splice(0).reverse()) await cleanup();
  setWebLocaleForTest(null);
  Reflect.deleteProperty(window, "goat2Desktop");
  Reflect.deleteProperty(navigator, "clipboard");
  vi.restoreAllMocks();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("permissions", () => {
  it("polls only when visible and focused and refreshes when focus or visibility returns", () => {
    vi.useFakeTimers();
    let focused = true, visible = true;
    vi.spyOn(document, "hasFocus").mockImplementation(() => focused);
    vi.spyOn(document, "visibilityState", "get").mockImplementation(() => visible ? "visible" : "hidden");
    const refresh = vi.fn();
    const stop = watchVisiblePermissions(refresh, window, document);
    vi.advanceTimersByTime(1500); expect(refresh).toHaveBeenCalledTimes(2);
    focused = false; vi.advanceTimersByTime(3000); expect(refresh).toHaveBeenCalledTimes(2);
    focused = true; window.dispatchEvent(new Event("focus")); expect(refresh).toHaveBeenCalledTimes(3);
    visible = false; document.dispatchEvent(new Event("visibilitychange"));
    expect(vi.getTimerCount()).toBe(0);
    vi.advanceTimersByTime(1500); expect(refresh).toHaveBeenCalledTimes(3);
    visible = true; document.dispatchEvent(new Event("visibilitychange")); expect(refresh).toHaveBeenCalledTimes(4);
    stop(); vi.advanceTimersByTime(1500); expect(refresh).toHaveBeenCalledTimes(4);
  });

  it("does not treat unknown grants as granted", () => {
    expect(grantLabel("unknown")).toBe("Not checked yet");
    expect(grantLabel(undefined)).toBe("Not checked yet");
    expect(grantLabel("missing")).toBe("Not granted");
    expect(grantLabel("granted")).toBe("Granted");
    expect(notificationLabel()).toBe("Set in your computer's notification settings");
  });

  it("does not send a command without an advertised capability", async () => {
    const send = vi.fn();
    expect(await readComputerUsePermissions(false, send)).toBeNull();
    expect(send).not.toHaveBeenCalled();
  });

  it("accepts open enum values and a numeric timestamp", async () => {
    const value = { ...validPermissions, platform: "future", state: "future", accessibility: "limited" };
    const result = await readPerm(value);
    expect(result).toEqual(value);
    expect(grantLabel(result?.accessibility)).toBe("Not checked yet");
  });

  it("logs and rejects malformed replies rather than granting access", async () => {
    const log = vi.spyOn(console, "error").mockImplementation(() => {});
    for (const value of [{ ...validPermissions, checkedAt: "today" }, { ...validPermissions, nextStep: undefined }, { ...validPermissions, panes: null }]) {
      expect(await readPerm(value)).toBeNull();
    }
    expect(log).toHaveBeenCalledTimes(3);
    expect(log.mock.calls[0]?.[0]).toContain("checkedAt");
    expect(log.mock.calls[1]?.[0]).toContain("nextStep");
    expect(log.mock.calls[2]?.[0]).toContain("panes");
  });

  it("accepts valid Windows and Linux payloads without macOS panes while still rejecting malformed non-object panes", async () => {
    const log = vi.spyOn(console, "error").mockImplementation(() => {});
    const winNoPanes = {
      platform: "windows", state: "ready", accessibility: "granted", screenRecording: "granted",
      nextStep: null, helperPath: "C:\\Users\\jun\\.goat2\\bin\\cua-driver.exe", checkedAt: 1730000000000,
    };
    const linuxNullPanes = {
      platform: "linux", state: "permission_missing", accessibility: "missing", screenRecording: "granted",
      nextStep: "Enable AT-SPI accessibility.", panes: null, displayServer: "wayland", inputMode: "foreground_only", checkedAt: 1730000000001,
    };
    const winMsSettingsPane = {
      ...winNoPanes,
      panes: { accessibility: { url: "ms-settings:easeofaccess", name: "Accessibility" }, screenRecording: { url: "", name: "" } },
    };
    for (const payload of [winNoPanes, linuxNullPanes, winMsSettingsPane]) {
      expect(await readPerm(payload)).toEqual(payload);
    }
    expect(log).not.toHaveBeenCalled();

    expect(await readPerm({ ...linuxNullPanes, panes: "invalid" })).toBeNull();
    expect(log).toHaveBeenCalledTimes(1);
  });

  it("renders future grants and states safely and shows the next step", async () => {
    const { el } = await mountPermissions({
      perms: { ...validPermissions, state: "future", accessibility: "limited", screenRecording: "limited", nextStep: "Try again later." },
    });
    expect(el.textContent?.match(/Not checked yet/g)).toHaveLength(2);
    expect(el.textContent).not.toContain("Granted");
    expect(el.textContent).toContain("Try again later.");
  });

  it("names the grantee on both computer-use rows", async () => {
    const { el } = await mountPermissions({
      perms: { ...validPermissions, grantee: { name: "GOAT Helper", bundleId: "si.goat.helper" } },
      desktop: { platform: "darwin" },
    });
    expect(el.textContent?.match(/GOAT Helper/g)).toHaveLength(2);
  });

  it("offers guide actions for the two computer-use permissions", async () => {
    const openPermissionGuide = vi.fn().mockResolvedValue(true);
    const { el } = await mountPermissions({ cap: null, desktop: { platform: "darwin", openPermissionGuide } });
    const buttons = [...el.querySelectorAll<HTMLButtonElement>('button[aria-label^="Open guide for"]')];
    expect(buttons).toHaveLength(2);
    await act(async () => { buttons[0]!.click(); buttons[1]!.click(); });
    expect(openPermissionGuide.mock.calls).toEqual([["accessibility"], ["screen-recording"]]);
  });

  it("clears earlier grants when a malformed refresh arrives", async () => {
    vi.spyOn(console, "error").mockImplementation(() => {});
    const { el } = await mountPermissions({
      setupCommand: () => {
        command.mockResolvedValueOnce(permReply(validPermissions))
          .mockResolvedValue(permReply({ ...validPermissions, checkedAt: "invalid" }));
      },
    });
    expect(el.textContent).toContain("Granted");
    await act(async () => window.dispatchEvent(new Event("focus")));
    expect(el.textContent?.match(/Not checked yet/g)).toHaveLength(2);
    expect(el.textContent).not.toContain("Granted");
  });

  it("subscribes only while watched and forgets the capability on disconnect", () => {
    const send = vi.fn(); const seen: (boolean | null)[] = [];
    const feed = new HostCapabilityFeed(send, () => "s");
    feed.onOpen(); const stop = feed.watch((v) => seen.push(v));
    expect(send).toHaveBeenCalledWith({ type: "subscribe_host_status", subId: "s" });
    feed.onFrame({ type: "host_status", subId: "s", computerUsePermissions: true } as never);
    feed.onClosed();
    expect(seen).toEqual([null, true, null]);
    stop();
  });

  it("shares one subscription across capability watchers until the last leaves", () => {
    const send = vi.fn();
    const permissions: (boolean | null)[] = []; const awake: (boolean | null)[] = [];
    const feed = new HostCapabilityFeed(send, () => "shared");
    feed.onOpen();
    const stopPermissions = feed.watch((value) => permissions.push(value));
    const stopAwake = feed.watch((value) => awake.push(value), "keepAwakeWhileAgentsWork");
    expect(send).toHaveBeenCalledTimes(1);
    feed.onFrame({ type: "host_status", subId: "shared", computerUsePermissions: true, keepAwakeWhileAgentsWork: true } as never);
    expect(permissions).toEqual([null, true]);
    expect(awake).toEqual([null, true]);
    stopPermissions();
    expect(send).toHaveBeenCalledTimes(1);
    stopAwake();
    expect(send).toHaveBeenLastCalledWith({ type: "unsubscribe", subId: "shared" });
  });

  it("renders unknown states and re-reads on focus only while mounted", async () => {
    vi.useFakeTimers();
    const { el, unmount } = await mountPermissions({ cap: null });
    expect(el.textContent?.match(/Not checked yet/g)).toHaveLength(2);
    expect(command).not.toHaveBeenCalled();
    // Electron's Notification.permission comes from the session, not the OS: the page never repeats it as the OS answer.
    const notification = { permission: "granted" };
    vi.stubGlobal("Notification", notification);
    await act(async () => window.dispatchEvent(new Event("focus")));
    expect(el.textContent).toContain("Set in your computer's notification settings");
    expect(el.textContent).not.toContain("Granted");
    notification.permission = "denied";
    await act(async () => window.dispatchEvent(new Event("focus")));
    expect(el.textContent).not.toContain("Denied");
    await unmount();
    notification.permission = "granted";
    window.dispatchEvent(new Event("focus"));
    expect(el.textContent).toBe("");
  });

  it("rechecks advertised computer-use grants on focus and stops after unmount", async () => {
    const { el, unmount } = await mountPermissions({ perms: validPermissions });
    expect(command).toHaveBeenCalledTimes(1);
    expect(command).toHaveBeenCalledWith({ type: "computer_use_permissions" });
    expect(el.textContent).toContain("Not checked yet");
    expect(el.textContent).toContain("Granted");
    await act(async () => window.dispatchEvent(new Event("focus")));
    expect(command).toHaveBeenCalledTimes(2);
    await unmount();
    window.dispatchEvent(new Event("focus"));
    expect(command).toHaveBeenCalledTimes(2);
  });

  it("validates additive CUA helper fields and renders disabled, restart, and diagnostic notes", async () => {
    const log = vi.spyOn(console, "error").mockImplementation(() => {});
    for (const bad of [
      { ...validPermissions, enabled: null },
      { ...validPermissions, helperSource: 123 },
      { ...validPermissions, helperPath: null },
      { ...validPermissions, showInFinderPath: false },
      { ...validPermissions, needsRestart: "yes" },
      { ...validPermissions, diagnosticReason: null },
    ]) {
      expect(await readPerm(bad)).toBeNull();
    }
    expect(log).toHaveBeenCalledTimes(6);

    const { el } = await mountPermissions({
      perms: {
        ...validPermissions, enabled: false, needsRestart: true,
        diagnosticReason: "Helper fell back to direct app mode",
        grantee: { name: "GOAT 2 (Dev)", bundleId: "si.goat.goat2.dev" },
      },
      desktop: { platform: "darwin" },
    });
    expect(el.querySelector('[data-permissions-disabled=""]')?.textContent).toContain("turned off");
    expect(el.querySelector('[data-permissions-restart=""]')?.textContent).toContain("quit and reopen GOAT 2 (Dev)");
    expect(el.querySelector('[data-permissions-diagnostic=""]')?.textContent).toContain("Helper fell back to direct app mode");
  });

  it("polls while unfocused only when pollWhileUnfocused returns true", () => {
    vi.useFakeTimers();
    let focused = false, visible = true, watchingGuide = true;
    vi.spyOn(document, "hasFocus").mockImplementation(() => focused);
    vi.spyOn(document, "visibilityState", "get").mockImplementation(() => (visible ? "visible" : "hidden"));
    const refresh = vi.fn();
    const stop = watchVisiblePermissions(refresh, window, document, () => watchingGuide);
    expect(refresh).toHaveBeenCalledTimes(1);
    vi.advanceTimersByTime(1500); expect(refresh).toHaveBeenCalledTimes(2);
    watchingGuide = false; vi.advanceTimersByTime(3000); expect(refresh).toHaveBeenCalledTimes(2);
    watchingGuide = true; visible = false; vi.advanceTimersByTime(1500); expect(refresh).toHaveBeenCalledTimes(2);
    focused = true; visible = true; document.dispatchEvent(new Event("visibilitychange"));
    expect(refresh).toHaveBeenCalledTimes(3);
    stop();
  });

  it("passes helperPath target for CUA panes only, omits target for non-CUA panes, and closes guide on grant while unfocused", async () => {
    vi.useFakeTimers();
    let focused = true;
    vi.spyOn(document, "hasFocus").mockImplementation(() => focused);
    vi.spyOn(document, "visibilityState", "get").mockReturnValue("visible");
    const helperPath = "/Users/test/.goat/desktop-nightly/userdata/computer-use-helper/GOAT Computer Use.app";
    let currentPerms = {
      ...validPermissions, state: "permission_missing", accessibility: "missing", screenRecording: "missing",
      helperSource: "shared_goat1_nightly", helperPath,
      grantee: { name: "GOAT Computer Use", bundleId: "si.goat.desktop.nightly.computer-use" },
    };
    const openPermissionGuide = vi.fn().mockResolvedValue(true);
    const openSystemSettings = vi.fn().mockResolvedValue(true);
    const closePermissionGuide = vi.fn().mockResolvedValue(true);
    const { el } = await mountPermissions({
      setupCommand: () => { command.mockImplementation(() => Promise.resolve(permReply(currentPerms))); },
      desktop: { platform: "darwin", openPermissionGuide, openSystemSettings, closePermissionGuide },
    });

    const accGuideBtn = el.querySelector<HTMLButtonElement>('button[aria-label="Open guide for Accessibility"]');
    const screenSettingsBtn = el.querySelector<HTMLButtonElement>('button[aria-label="Open System Settings for Screen & System Audio Recording"]');
    const micSettingsBtn = el.querySelector<HTMLButtonElement>('button[aria-label="Open System Settings for Microphone"]');
    expect(accGuideBtn && screenSettingsBtn && micSettingsBtn).toBeTruthy();

    await act(async () => { micSettingsBtn!.click(); await Promise.resolve(); });
    expect(openSystemSettings).toHaveBeenCalledWith("microphone");
    expect(openSystemSettings.mock.calls[0]).toHaveLength(1);

    await act(async () => { accGuideBtn!.click(); await Promise.resolve(); });
    expect(openPermissionGuide).toHaveBeenCalledWith("accessibility", { bundlePath: helperPath, name: "GOAT Computer Use" });

    // Window loses focus while user toggles Accessibility in System Settings -> poll closes guide.
    focused = false;
    currentPerms = { ...currentPerms, accessibility: "granted" };
    await act(async () => { await vi.advanceTimersByTimeAsync(1550); });
    expect(closePermissionGuide).toHaveBeenCalledTimes(1);

    // Clicking Open System Settings for Screen Recording passes target and auto-closes when granted.
    focused = true;
    await act(async () => { screenSettingsBtn!.click(); await Promise.resolve(); });
    expect(openSystemSettings).toHaveBeenNthCalledWith(2, "screen-recording", { bundlePath: helperPath, name: "GOAT Computer Use" });
    focused = false;
    currentPerms = { ...currentPerms, state: "ready", screenRecording: "granted" };
    await act(async () => { await vi.advanceTimersByTimeAsync(1550); });
    expect(closePermissionGuide).toHaveBeenCalledTimes(2);
  });

  it("Open System Settings for a computer use pane asks the helper's own prompt first, then opens on the helper copy", async () => {
    const helperPath = "/Applications/GOAT 2 (Nightly).app/Contents/Helpers/GOAT 2 Computer Use (Nightly).app";
    const order: string[] = [];
    const requestComputerUsePermission = vi.fn(async () => {
      order.push("prompt");
      return { outcome: "requested", bundleId: "si.goat.desktop.nightly.computer-use", helperPath, accessibility: false, screenRecording: false, otherCopies: [] };
    });
    const openSystemSettings = vi.fn(async (pane: string) => { order.push(`open:${pane}`); return true; });
    const { el } = await mountPermissions({
      perms: {
        ...validPermissions, state: "permission_missing", accessibility: "missing", screenRecording: "missing",
        helperSource: "bundled", helperPath,
        grantee: { name: "GOAT 2 Computer Use (Nightly)", bundleId: "si.goat.desktop.nightly.computer-use" },
      },
      desktop: { platform: "darwin", requestComputerUsePermission, openSystemSettings },
    });
    await act(async () => {
      el.querySelector<HTMLButtonElement>('button[aria-label="Open System Settings for Accessibility"]')?.click();
      await Promise.resolve();
      await Promise.resolve();
    });
    await vi.waitFor(() => expect(openSystemSettings).toHaveBeenCalledTimes(1));
    expect(order).toEqual(["prompt", "open:accessibility"]);
    expect(openSystemSettings).toHaveBeenCalledWith("accessibility", { bundlePath: helperPath, name: "GOAT 2 Computer Use (Nightly)" });
  });

  it("marks computerUsePermissions false on HostCapabilityFeed error frame", () => {
    const seen: (boolean | null)[] = [];
    const feed = new HostCapabilityFeed(vi.fn(), () => "err-sub");
    feed.onOpen();
    const stop = feed.watch((v) => seen.push(v));
    feed.onFrame({ type: "error", subId: "err-sub", code: "internal", message: "failed" } as never);
    expect(seen).toEqual([null, false]);
    stop();
  });

  it("renders OS-accurate Windows ms-settings: deep-links and Linux setup guidance without macOS copy leaks (WL-312)", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    setClipboard({ writeText });

    // Plain browser (no desktop bridge) -> unavailable.
    Reflect.deleteProperty(window, "goat2Desktop");
    expect(permissionsAvailable()).toBe(false);

    // 1. Windows desktop: surfaces ms-settings: deep-links and respects host pane URLs.
    const { el: winEl, unmount: unmountWin } = await mountPermissions({
      perms: {
        platform: "windows", state: "ready", accessibility: "granted", screenRecording: "granted", nextStep: null,
        panes: {
          accessibility: { url: "ms-settings:easeofaccess-narrator", name: "Accessibility" },
          screenRecording: { url: "ms-settings:privacy-graphics-captureprogrammatic", name: "Capture" },
        },
        checkedAt: 1730000000000,
      },
      desktop: { platform: "win32" },
    });
    expect(permissionsAvailable()).toBe(true);
    expect(winEl.querySelector('[data-permissions-windows=""]')).not.toBeNull();
    for (const [key, href] of [
      ["accessibility", "ms-settings:easeofaccess-narrator"],
      ["capture", "ms-settings:privacy-graphics-captureprogrammatic"],
      ["notifications", "ms-settings:notifications"],
      ["microphone", "ms-settings:privacy-microphone"],
    ]) {
      expect(winEl.querySelector(`[data-permissions-deeplink="${key}"]`)?.getAttribute("href")).toBe(href);
    }
    expect(winEl.textContent).not.toMatch(/Full Disk Access|Input Monitoring|Open guide|macOS/i);
    await act(async () => { winEl.querySelector<HTMLButtonElement>('[data-permissions-copy-uri="accessibility"]')?.click(); });
    expect(writeText).toHaveBeenCalledWith("ms-settings:easeofaccess-narrator");
    await unmountWin();

    // 2. Linux desktop: surfaces AT-SPI / Wayland / X11 setup commands with copy buttons.
    writeText.mockClear();
    const { el: linEl } = await mountPermissions({
      perms: {
        platform: "linux", state: "permission_missing", accessibility: "missing", screenRecording: "granted",
        nextStep: "Enable AT-SPI toolkit accessibility.", panes: null, checkedAt: 1730000000001,
      },
      desktop: { platform: "linux" },
    });
    expect(permissionsAvailable()).toBe(true);
    expect(linEl.querySelector('[data-permissions-linux=""]')).not.toBeNull();
    expect(linEl.textContent).toContain("AT-SPI");
    expect(linEl.textContent).toContain("gsettings set org.gnome.desktop.interface toolkit-accessibility true");
    expect(linEl.textContent).toContain("setsid xcompmgr");
    expect(linEl.textContent).not.toMatch(/Full Disk Access|Input Monitoring|Automation|System Settings/i);
    await act(async () => { linEl.querySelector<HTMLButtonElement>('[data-permissions-copy-command="atspi"]')?.click(); });
    expect(writeText).toHaveBeenCalledWith("gsettings set org.gnome.desktop.interface toolkit-accessibility true");
  });

  it("enforces exact lowercase Windows ms-settings: allowlist and never calls macOS-only openSystemSettings on win32 Electron", async () => {
    for (const [uri, fallback, expected] of [
      ["ms-settings:easeofaccess", "ms-settings:easeofaccess", "ms-settings:easeofaccess"],
      ["  MS-SETTINGS:EaseOfAccess-Narrator  ", "ms-settings:easeofaccess", "ms-settings:easeofaccess-narrator"],
      ["MS-SETTINGS:Privacy-Graphics-CaptureProgrammatic", "ms-settings:privacy-graphics", "ms-settings:privacy-graphics-captureprogrammatic"],
      ["ms-settings:notifications", "ms-settings:easeofaccess", "ms-settings:notifications"],
      ["ms-settings:privacy-microphone", "ms-settings:easeofaccess", "ms-settings:privacy-microphone"],
      ["ms-settings:windowsupdate", "ms-settings:easeofaccess", "ms-settings:easeofaccess"],
      ["ms-settings:easeofaccess?extra=1", "ms-settings:easeofaccess", "ms-settings:easeofaccess"],
      ["ms-settings:easeofaccess\n", "ms-settings:privacy-graphics", "ms-settings:privacy-graphics"],
      ["ms-settings:easeofaccess\u0000", "ms-settings:privacy-graphics", "ms-settings:privacy-graphics"],
      ["javascript:alert(1)", "ms-settings:easeofaccess", "ms-settings:easeofaccess"],
    ] as const) {
      expect(resolveWindowsSettingsUri(uri, fallback)).toBe(expected);
    }

    const writeText = vi.fn().mockResolvedValue(undefined);
    const openSystemSettings = vi.fn().mockResolvedValue(false);
    setClipboard({ writeText });
    const { el } = await mountPermissions({
      perms: {
        platform: "windows", state: "ready", accessibility: "granted", screenRecording: "granted", nextStep: null,
        panes: {
          accessibility: { url: "ms-settings:windowsupdate", name: "Disallowed" },
          screenRecording: { url: "MS-SETTINGS:Privacy-Graphics-CaptureProgrammatic", name: "Capture" },
        },
        checkedAt: 1730000000000,
      },
      desktop: { platform: "win32", openSystemSettings },
    });

    expect(el.querySelector('[data-permissions-windows=""]')).not.toBeNull();
    expect(el.querySelector('[data-permissions-row="accessibility"]')?.getAttribute("data-os-settings-uri")).toBe("ms-settings:easeofaccess");
    expect(el.querySelector('[data-permissions-row="capture"]')?.getAttribute("data-os-settings-uri")).toBe("ms-settings:privacy-graphics-captureprogrammatic");
    expect(el.querySelector('[data-permissions-deeplink="accessibility"]')).toBeNull();
    expect(el.querySelector('[data-permissions-deeplink="capture"]')).toBeNull();

    const copyBtn = el.querySelector<HTMLButtonElement>('[data-permissions-copy-uri="capture"]');
    expect(copyBtn).not.toBeNull();
    await act(async () => { copyBtn!.click(); });
    expect(writeText).toHaveBeenCalledWith("ms-settings:privacy-graphics-captureprogrammatic");
    expect(openSystemSettings).not.toHaveBeenCalled();
    expect(el.querySelector('[role="alert"]')).toBeNull();
    expect(el.textContent).not.toContain("Could not open System Settings");
  });
});

describe("permissions in Korean", () => {
  it("switches the page to the ko catalog while mounted", async () => {
    const { el } = await mountPermissions({
      perms: { ...validPermissions, accessibility: "granted", grantee: { name: "GOAT Helper", bundleId: "si.goat.helper" } },
      desktop: { platform: "darwin", openSystemSettings: vi.fn(), openPermissionGuide: vi.fn() },
    });
    expect(el.querySelector("h1")?.textContent).toBe("Permissions");
    await act(async () => { setWebLocaleForTest("ko"); await loadWebLocale("ko"); });
    expect(el.querySelector("h1")?.textContent).toBe("권한");
    expect(el.textContent).toContain("손쉬운 사용");
    expect(el.textContent).toContain("허용됨 · GOAT Helper");
    expect(el.querySelector('button[aria-label="손쉬운 사용 안내 열기"]')).not.toBeNull();
    expect(grantLabel("missing")).toBe("허용 안 됨");
  });
});

describe("permissions copy failures", () => {
  it.each([
    ["refused", { writeText: () => Promise.reject(new Error("denied")) }],
    ["missing", undefined],
  ])("says so in the row when the clipboard is %s", async (_case, clipboard) => {
    setClipboard(clipboard);
    const { el } = await mountPermissions({
      perms: { ...validPermissions, platform: "linux", panes: null },
      desktop: { platform: "linux" },
    });
    const copy = async (id: string) => {
      await act(async () => el.querySelector<HTMLButtonElement>(`[data-permissions-copy-command="${id}"]`)?.click());
    };
    await copy("atspi");
    const alert = el.querySelector('[role="alert"]');
    expect(alert?.textContent).toBe("Could not copy. Select the text and copy it yourself.");
    expect(alert?.closest("[data-permissions-row]")?.getAttribute("data-permissions-row")).toBe("atspi");

    setClipboard({ writeText: () => Promise.resolve() });
    await copy("atspi");
    expect(el.querySelector('[role="alert"]')).toBeNull();
    expect(el.querySelector('[data-permissions-copy-command="atspi"]')?.textContent).toBe("Copied");
  });
});
