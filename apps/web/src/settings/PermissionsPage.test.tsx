// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";
import { PermissionsSettingsMain, grantLabel, notificationLabel, watchVisiblePermissions } from "./PermissionsPage.tsx";
import { readComputerUsePermissions, HostCapabilityFeed } from "../host/computerUsePermissions.ts";

const validPermissions = {
  platform: "macos", state: "ready", accessibility: "unknown", screenRecording: "granted",
  nextStep: null, panes: { accessibility: { url: "x:accessibility", name: "Accessibility" }, screenRecording: { url: "x:screen", name: "Screen" } }, checkedAt: 1730000000000,
};

const { command, watch, client } = vi.hoisted(() => { const command = vi.fn(); const watch = vi.fn(); return { command, watch, client: { command, watchPermissionsCapability: watch } }; });
vi.mock("../host/HostProvider.tsx", () => ({ useClient: () => client }));
afterEach(() => { vi.restoreAllMocks(); vi.useRealTimers(); });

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
    visible = false; vi.advanceTimersByTime(1500); expect(refresh).toHaveBeenCalledTimes(3);
    visible = true; document.dispatchEvent(new Event("visibilitychange")); expect(refresh).toHaveBeenCalledTimes(4);
    stop(); vi.advanceTimersByTime(1500); expect(refresh).toHaveBeenCalledTimes(4);
  });
  it("does not treat unknown grants as granted", () => {
    expect(grantLabel("unknown")).toBe("Not checked yet");
    expect(grantLabel(undefined)).toBe("Not checked yet");
    expect(grantLabel("missing")).toBe("Not granted");
    expect(grantLabel("granted")).toBe("Granted");
    expect(notificationLabel("default")).toBe("Not asked");
    expect(notificationLabel("denied")).toBe("Denied");
  });
  it("does not send a command without an advertised capability", async () => {
    const send = vi.fn();
    expect(await readComputerUsePermissions(false, send)).toBeNull();
    expect(send).not.toHaveBeenCalled();
  });
  it("accepts open enum values and a numeric timestamp", async () => {
    const value = { ...validPermissions, platform: "future", state: "future", accessibility: "limited" };
    const result = await readComputerUsePermissions(true, vi.fn().mockResolvedValue({ ok: true, value: { computerUsePermissions: value } }));
    expect(result).toEqual(value);
    expect(grantLabel(result?.accessibility)).toBe("Not checked yet");
  });
  it("logs and rejects malformed replies rather than granting access", async () => {
    const log = vi.spyOn(console, "error").mockImplementation(() => {});
    for (const value of [{ ...validPermissions, checkedAt: "today" }, { ...validPermissions, nextStep: undefined }, { ...validPermissions, panes: null }]) {
      expect(await readComputerUsePermissions(true, vi.fn().mockResolvedValue({ ok: true, value: { computerUsePermissions: value } }))).toBeNull();
    }
    expect(log).toHaveBeenCalledTimes(3);
    expect(log.mock.calls[0]?.[0]).toContain("checkedAt");
    expect(log.mock.calls[1]?.[0]).toContain("nextStep");
    expect(log.mock.calls[2]?.[0]).toContain("panes");
  });
  it("renders future grants and states safely and shows the next step", async () => {
    command.mockReset();
    watch.mockImplementation((cb) => { cb(true); return () => {}; });
    command.mockResolvedValue({ ok: true, value: { computerUsePermissions: { ...validPermissions, state: "future", accessibility: "limited", screenRecording: "limited", nextStep: "Try again later." } } });
    Object.defineProperty(window, "goat2Desktop", { configurable: true, value: { platform: "darwin", openSystemSettings: vi.fn() } });
    Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
    const el = document.createElement("div"); document.body.append(el); const root = createRoot(el);
    await act(async () => root.render(<PermissionsSettingsMain />));
    expect(el.textContent?.match(/Not checked yet/g)).toHaveLength(2);
    expect(el.textContent).not.toContain("Granted");
    expect(el.textContent).toContain("Try again later.");
    await act(async () => root.unmount()); el.remove();
  });
  it("names the grantee on both computer-use rows", async () => {
    watch.mockImplementation((cb) => { cb(true); return () => {}; });
    command.mockResolvedValue({ ok: true, value: { computerUsePermissions: { ...validPermissions, grantee: { name: "GOAT Helper", bundleId: "si.goat.helper" } } } });
    Object.defineProperty(window, "goat2Desktop", { configurable: true, value: { platform: "darwin" } });
    Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
    const el = document.createElement("div"); document.body.append(el); const root = createRoot(el);
    await act(async () => root.render(<PermissionsSettingsMain />));
    expect(el.textContent?.match(/GOAT Helper/g)).toHaveLength(2);
    await act(async () => root.unmount()); el.remove();
  });
  it("offers guide actions for the two computer-use permissions", async () => {
    watch.mockImplementation((cb) => { cb(null); return () => {}; });
    const openPermissionGuide = vi.fn().mockResolvedValue(true);
    Object.defineProperty(window, "goat2Desktop", { configurable: true, value: { platform: "darwin", openPermissionGuide } });
    Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
    const el = document.createElement("div"); document.body.append(el); const root = createRoot(el);
    await act(async () => root.render(<PermissionsSettingsMain />));
    const buttons = [...el.querySelectorAll<HTMLButtonElement>('button[aria-label^="Open guide for"]')];
    expect(buttons).toHaveLength(2);
    await act(async () => { buttons[0]!.click(); buttons[1]!.click(); });
    expect(openPermissionGuide.mock.calls).toEqual([["accessibility"], ["screen-recording"]]);
    await act(async () => root.unmount()); el.remove();
  });
  it("clears earlier grants when a malformed refresh arrives", async () => {
    vi.spyOn(console, "error").mockImplementation(() => {});
    command.mockReset(); watch.mockImplementation((cb) => { cb(true); return () => {}; });
    command.mockResolvedValueOnce({ ok: true, value: { computerUsePermissions: validPermissions } })
      .mockResolvedValue({ ok: true, value: { computerUsePermissions: { ...validPermissions, checkedAt: "invalid" } } });
    Object.defineProperty(window, "goat2Desktop", { configurable: true, value: { platform: "darwin", openSystemSettings: vi.fn() } });
    Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
    const el = document.createElement("div"); document.body.append(el); const root = createRoot(el);
    await act(async () => root.render(<PermissionsSettingsMain />));
    expect(el.textContent).toContain("Granted");
    await act(async () => window.dispatchEvent(new Event("focus")));
    expect(el.textContent?.match(/Not checked yet/g)).toHaveLength(2);
    expect(el.textContent).not.toContain("Granted");
    await act(async () => root.unmount()); el.remove();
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
    vi.useFakeTimers(); command.mockReset(); watch.mockImplementation((cb) => { cb(null); return () => {}; });
    Object.defineProperty(window, "goat2Desktop", { configurable: true, value: { platform: "darwin", openSystemSettings: vi.fn() } });
    Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
    const el = document.createElement("div"); document.body.append(el); const root = createRoot(el);
    await act(async () => root.render(<PermissionsSettingsMain />));
    expect(el.textContent?.match(/Not checked yet/g)).toHaveLength(2);
    expect(command).not.toHaveBeenCalled();
    const notification = { permission: "default" };
    vi.stubGlobal("Notification", notification);
    notification.permission = "denied";
    await act(async () => window.dispatchEvent(new Event("focus")));
    expect(el.textContent).toContain("Denied");
    await act(async () => root.unmount());
    notification.permission = "granted";
    window.dispatchEvent(new Event("focus"));
    expect(el.textContent).toBe("");
    el.remove(); vi.unstubAllGlobals();
  });
  it("rechecks advertised computer-use grants on focus and stops after unmount", async () => {
    command.mockReset();
    watch.mockImplementation((cb) => { cb(true); return () => {}; });
    command.mockResolvedValue({ ok: true, value: { computerUsePermissions: validPermissions } });
    Object.defineProperty(window, "goat2Desktop", { configurable: true, value: { platform: "darwin", openSystemSettings: vi.fn() } });
    Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
    const el = document.createElement("div"); document.body.append(el); const root = createRoot(el);
    await act(async () => root.render(<PermissionsSettingsMain />));
    expect(command).toHaveBeenCalledTimes(1);
    expect(command).toHaveBeenCalledWith({ type: "computer_use_permissions" });
    expect(el.textContent).toContain("Not checked yet");
    expect(el.textContent).toContain("Granted");
    await act(async () => window.dispatchEvent(new Event("focus")));
    expect(command).toHaveBeenCalledTimes(2);
    await act(async () => root.unmount());
    window.dispatchEvent(new Event("focus"));
    expect(command).toHaveBeenCalledTimes(2);
    el.remove();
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
      expect(
        await readComputerUsePermissions(
          true,
          vi.fn().mockResolvedValue({ ok: true, value: { computerUsePermissions: bad } }),
        ),
      ).toBeNull();
    }
    expect(log).toHaveBeenCalledTimes(6);

    command.mockReset();
    watch.mockImplementation((cb) => { cb(true); return () => {}; });
    command.mockResolvedValue({
      ok: true,
      value: {
        computerUsePermissions: {
          ...validPermissions,
          enabled: false,
          needsRestart: true,
          diagnosticReason: "Helper fell back to direct app mode",
          grantee: { name: "GOAT 2 (Dev)", bundleId: "si.goat.goat2.dev" },
        },
      },
    });
    Object.defineProperty(window, "goat2Desktop", { configurable: true, value: { platform: "darwin" } });
    Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
    const el = document.createElement("div"); document.body.append(el); const root = createRoot(el);
    await act(async () => root.render(<PermissionsSettingsMain />));
    expect(el.querySelector('[data-permissions-disabled=""]')?.textContent).toContain("turned off");
    expect(el.querySelector('[data-permissions-restart=""]')?.textContent).toContain("quit and reopen GOAT 2 (Dev)");
    expect(el.querySelector('[data-permissions-diagnostic=""]')?.textContent).toContain("Helper fell back to direct app mode");
    await act(async () => root.unmount()); el.remove();
  });

  it("polls while unfocused only when pollWhileUnfocused returns true", () => {
    vi.useFakeTimers();
    let focused = false;
    let visible = true;
    let watchingGuide = true;
    vi.spyOn(document, "hasFocus").mockImplementation(() => focused);
    vi.spyOn(document, "visibilityState", "get").mockImplementation(() => (visible ? "visible" : "hidden"));
    const refresh = vi.fn();
    const stop = watchVisiblePermissions(refresh, window, document, () => watchingGuide);
    expect(refresh).toHaveBeenCalledTimes(1);
    vi.advanceTimersByTime(1500);
    expect(refresh).toHaveBeenCalledTimes(2);
    watchingGuide = false;
    vi.advanceTimersByTime(3000);
    expect(refresh).toHaveBeenCalledTimes(2);
    watchingGuide = true;
    visible = false;
    vi.advanceTimersByTime(1500);
    expect(refresh).toHaveBeenCalledTimes(2);
    focused = true;
    visible = true;
    document.dispatchEvent(new Event("visibilitychange"));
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
      ...validPermissions,
      state: "permission_missing",
      accessibility: "missing",
      screenRecording: "missing",
      helperSource: "shared_goat1_nightly",
      helperPath,
      grantee: { name: "GOAT Computer Use", bundleId: "si.goat.desktop.nightly.computer-use" },
    };
    command.mockReset();
    watch.mockImplementation((cb) => { cb(true); return () => {}; });
    command.mockImplementation(() => Promise.resolve({ ok: true, value: { computerUsePermissions: currentPerms } }));

    const openPermissionGuide = vi.fn().mockResolvedValue(true);
    const openSystemSettings = vi.fn().mockResolvedValue(true);
    const closePermissionGuide = vi.fn().mockResolvedValue(true);
    Object.defineProperty(window, "goat2Desktop", {
      configurable: true,
      value: { platform: "darwin", openPermissionGuide, openSystemSettings, closePermissionGuide },
    });
    Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });

    const el = document.createElement("div");
    document.body.append(el);
    const root = createRoot(el);
    await act(async () => {
      root.render(<PermissionsSettingsMain />);
      await Promise.resolve();
    });

    const accGuideBtn = el.querySelector<HTMLButtonElement>('button[aria-label="Open guide for Accessibility"]');
    const screenSettingsBtn = el.querySelector<HTMLButtonElement>(
      'button[aria-label="Open System Settings for Screen & System Audio Recording"]',
    );
    const micSettingsBtn = el.querySelector<HTMLButtonElement>('button[aria-label="Open System Settings for Microphone"]');
    expect(accGuideBtn).not.toBeNull();
    expect(screenSettingsBtn).not.toBeNull();
    expect(micSettingsBtn).not.toBeNull();

    await act(async () => {
      micSettingsBtn!.click();
      await Promise.resolve();
    });
    expect(openSystemSettings).toHaveBeenCalledWith("microphone");
    expect(openSystemSettings.mock.calls[0]).toHaveLength(1);

    await act(async () => {
      accGuideBtn!.click();
      await Promise.resolve();
    });
    expect(openPermissionGuide).toHaveBeenCalledWith("accessibility", {
      bundlePath: helperPath,
      name: "GOAT Computer Use",
    });

    // Window loses focus while user toggles Accessibility in System Settings -> poll closes guide.
    focused = false;
    currentPerms = { ...currentPerms, accessibility: "granted" };
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1550);
    });
    expect(closePermissionGuide).toHaveBeenCalledTimes(1);

    // Clicking Open System Settings for Screen Recording passes target and auto-closes when granted.
    focused = true;
    await act(async () => {
      screenSettingsBtn!.click();
      await Promise.resolve();
    });
    expect(openSystemSettings).toHaveBeenNthCalledWith(2, "screen-recording", {
      bundlePath: helperPath,
      name: "GOAT Computer Use",
    });
    focused = false;
    currentPerms = { ...currentPerms, state: "ready", screenRecording: "granted" };
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1550);
    });
    expect(closePermissionGuide).toHaveBeenCalledTimes(2);

    await act(async () => root.unmount());
    el.remove();
  });

});

describe("permissions in Korean", () => {
  it("switches the page to the ko catalog while mounted", async () => {
    watch.mockImplementation((cb) => { cb(true); return () => {}; });
    command.mockResolvedValue({ ok: true, value: { computerUsePermissions: { ...validPermissions, accessibility: "granted", grantee: { name: "GOAT Helper", bundleId: "si.goat.helper" } } } });
    Object.defineProperty(window, "goat2Desktop", { configurable: true, value: { platform: "darwin", openSystemSettings: vi.fn(), openPermissionGuide: vi.fn() } });
    Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
    const el = document.createElement("div"); document.body.append(el); const root = createRoot(el);
    try {
      await act(async () => root.render(<PermissionsSettingsMain />));
      expect(el.querySelector("h1")?.textContent).toBe("Permissions");
      await act(async () => { setWebLocaleForTest("ko"); await loadWebLocale("ko"); });
      expect(el.querySelector("h1")?.textContent).toBe("권한");
      expect(el.textContent).toContain("손쉬운 사용");
      expect(el.textContent).toContain("허용됨 · GOAT Helper");
      expect(el.querySelector('button[aria-label="손쉬운 사용 안내 열기"]')).not.toBeNull();
      expect(grantLabel("missing")).toBe("허용 안 됨");
    } finally {
      await act(async () => { setWebLocaleForTest(null); root.unmount(); });
      el.remove();
    }
  });
});
