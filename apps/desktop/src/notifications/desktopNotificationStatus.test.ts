import assert from "node:assert/strict";
import { it } from "node:test";
import {
  childEnv,
  linuxNotificationSettingsCommands,
  NOTIFICATION_SETTINGS_URLS,
  openDesktopNotificationSettings,
  probeDesktopNotificationStatus,
  type ProbeRun,
} from "./desktopNotificationStatus.ts";

type Reply = { readonly code: number; readonly stdout: string } | null;
const runner = (replies: Record<string, Reply>) => {
  const calls: string[] = [];
  const run: ProbeRun = async (file, args) => {
    const key = file + " " + args.join(" ");
    calls.push(key);
    const hit = Object.entries(replies).find(([prefix]) => key.startsWith(prefix));
    return hit === undefined ? null : hit[1];
  };
  return { run, calls };
};
const base = { supported: true, appUserModelId: "ai.goat.desktop.dev" };
const dword = (name: string, value: string) => ({ code: 0, stdout: "\r\n    " + name + "    REG_DWORD    " + value + "\r\n" });

it("never claims a macOS answer it cannot read", async () => {
  const { run, calls } = runner({});
  assert.deepEqual(await probeDesktopNotificationStatus({ ...base, platform: "darwin", run }), { state: "unknown", reason: "os-unreadable", canOpenSettings: true });
  assert.deepEqual(await probeDesktopNotificationStatus({ ...base, platform: "darwin", supported: false, run }), { state: "unavailable", reason: "unsupported", canOpenSettings: true });
  assert.deepEqual(calls, []);
});

it("reads the Windows system and per-app toast switches", async () => {
  const on = runner({ "reg query HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\PushNotifications": dword("ToastEnabled", "0x1"), "reg query HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Notifications\\Settings\\ai.goat.desktop.dev": { code: 1, stdout: "" } });
  assert.deepEqual(await probeDesktopNotificationStatus({ ...base, platform: "win32", run: on.run }), { state: "granted", reason: null, canOpenSettings: true });
  assert.equal(on.calls.length, 2);

  const systemOff = runner({ "reg query HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\PushNotifications": dword("ToastEnabled", "0x0") });
  assert.deepEqual(await probeDesktopNotificationStatus({ ...base, platform: "win32", run: systemOff.run }), { state: "denied", reason: "system-off", canOpenSettings: true });
  assert.equal(systemOff.calls.length, 1);

  const appOff = runner({ "reg query HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\PushNotifications": { code: 1, stdout: "" }, "reg query HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Notifications": dword("Enabled", "0x0") });
  assert.deepEqual(await probeDesktopNotificationStatus({ ...base, platform: "win32", run: appOff.run }), { state: "denied", reason: "app-off", canOpenSettings: true });
});

it("reports Windows as unknown when reg cannot run or the AppUserModelID is not a plain id", async () => {
  assert.deepEqual(await probeDesktopNotificationStatus({ ...base, platform: "win32", run: runner({}).run }), { state: "unknown", reason: "os-unreadable", canOpenSettings: true });
  const odd = runner({ "reg query": { code: 1, stdout: "" } });
  assert.deepEqual(await probeDesktopNotificationStatus({ ...base, appUserModelId: "a\\b /v x", platform: "win32", run: odd.run }), { state: "unknown", reason: "os-unreadable", canOpenSettings: true });
  assert.equal(odd.calls.length, 1, "an id that is not plain never reaches reg");
  const garbled = runner({ "reg query": { code: 0, stdout: "nothing useful" } });
  assert.equal((await probeDesktopNotificationStatus({ ...base, platform: "win32", run: garbled.run })).state, "unknown");
});

it("reads the Linux notification server and GNOME Do Not Disturb", async () => {
  const server = { code: 0, stdout: "('gnome-shell', 'GNOME', '46', '1.2')" };
  const granted = runner({ gdbus: server, gsettings: { code: 0, stdout: "true\n" } });
  assert.deepEqual(await probeDesktopNotificationStatus({ ...base, platform: "linux", run: granted.run }), { state: "granted", reason: null, canOpenSettings: true });
  const muted = runner({ gdbus: server, gsettings: { code: 0, stdout: "false\n" } });
  assert.deepEqual(await probeDesktopNotificationStatus({ ...base, platform: "linux", run: muted.run }), { state: "muted", reason: "do-not-disturb", canOpenSettings: true });
  const noServer = runner({ gdbus: { code: 1, stdout: "" } });
  assert.deepEqual(await probeDesktopNotificationStatus({ ...base, platform: "linux", run: noServer.run }), { state: "unavailable", reason: "no-server", canOpenSettings: true });
  const noTools = runner({ gsettings: { code: 1, stdout: "" } });
  assert.deepEqual(await probeDesktopNotificationStatus({ ...base, platform: "linux", run: noTools.run }), { state: "unknown", reason: "os-unreadable", canOpenSettings: true });
  assert.deepEqual(await probeDesktopNotificationStatus({ ...base, platform: "linux", supported: false, run: granted.run }), { state: "unavailable", reason: "unsupported", canOpenSettings: false });
  assert.deepEqual(await probeDesktopNotificationStatus({ ...base, platform: "freebsd", run: granted.run }), { state: "unavailable", reason: "unsupported", canOpenSettings: false });
});

it("opens the macOS and Windows notification settings by URL", async () => {
  for (const platform of ["darwin", "win32"] as const) {
    const opened: string[] = [];
    const launch = async () => assert.fail("no program launch on " + platform);
    assert.equal(await openDesktopNotificationSettings({ platform, currentDesktop: undefined, openExternal: async (url) => { opened.push(url); }, launch }), true);
    assert.deepEqual(opened, [NOTIFICATION_SETTINGS_URLS[platform]]);
    assert.equal(await openDesktopNotificationSettings({ platform, currentDesktop: undefined, openExternal: async () => { throw new Error("refused"); }, launch }), false);
  }
  assert.equal(NOTIFICATION_SETTINGS_URLS.darwin, "x-apple.systempreferences:com.apple.Notifications-Settings.extension");
  assert.equal(NOTIFICATION_SETTINGS_URLS.win32, "ms-settings:notifications");
});

it("tries the Linux desktop's own settings first and reports when none starts", async () => {
  assert.deepEqual(linuxNotificationSettingsCommands("KDE")[0], ["systemsettings", "kcm_notifications"]);
  assert.deepEqual(linuxNotificationSettingsCommands("ubuntu:GNOME")[0], ["gnome-control-center", "notifications"]);
  assert.deepEqual(linuxNotificationSettingsCommands("XFCE")[0], ["xfce4-notifyd-config"]);
  assert.deepEqual(linuxNotificationSettingsCommands("X-Cinnamon")[0], ["cinnamon-settings", "notifications"]);
  assert.equal(new Set(linuxNotificationSettingsCommands("KDE").map((c) => c.join(" "))).size, linuxNotificationSettingsCommands("KDE").length);

  const tried: string[] = [];
  const openExternal = async () => assert.fail("Linux opens no URL");
  const second = await openDesktopNotificationSettings({ platform: "linux", currentDesktop: "KDE", openExternal, launch: async (file) => { tried.push(file); return file === "systemsettings5"; } });
  assert.equal(second, true);
  assert.deepEqual(tried, ["systemsettings", "systemsettings5"]);
  assert.equal(await openDesktopNotificationSettings({ platform: "linux", currentDesktop: "", openExternal, launch: async () => false }), false);
  assert.equal(await openDesktopNotificationSettings({ platform: "aix", currentDesktop: "", openExternal, launch: async () => true }), false);
});

it("drops the host identity from a probe's environment", () => {
  assert.deepEqual(childEnv({ PATH: "/bin", DISPLAY: ":0", GOAT2_HOST_TOKEN: "x", GOAT_A: "y", T3CODE_B: "z", T3_ACP_MCP_C: "w", ELECTRON_RUN_AS_NODE: "1" }), { PATH: "/bin", DISPLAY: ":0" });
});
