import assert from "node:assert/strict";
import { it } from "node:test";
import {
  childEnv,
  linuxNotificationSettingsCommands,
  NOTIFICATION_SETTINGS_URLS,
  openDesktopNotificationSettings,
  probeDesktopNotificationStatus,
  windowsToastSettingScript,
  type ProbeRun,
} from "./desktopNotificationStatus.ts";

type Reply = { readonly code: number; readonly stdout: string; readonly stderr?: string } | null;
const runner = (replies: Record<string, Reply>) => {
  const calls: Array<{ file: string; args: readonly string[] }> = [];
  const run: ProbeRun = async (file, args) => {
    calls.push({ file, args });
    const hit = replies[file];
    return hit === undefined || hit === null ? null : { stderr: "", ...hit };
  };
  return { run, calls };
};
const base = { supported: true, appUserModelId: "si.goat.goat2.dev", currentDesktop: undefined };
const ok = (stdout: string) => ({ code: 0, stdout });

it("never claims a macOS answer it cannot read", async () => {
  const { run, calls } = runner({});
  assert.deepEqual(await probeDesktopNotificationStatus({ ...base, platform: "darwin", run }), { state: "unknown", reason: "os-unreadable", canOpenSettings: true });
  assert.deepEqual(await probeDesktopNotificationStatus({ ...base, platform: "darwin", supported: false, run }), { state: "unavailable", reason: "unsupported", canOpenSettings: true });
  assert.deepEqual(calls, []);
});

it("asks Windows for this app's toast setting and maps every answer", async () => {
  const cases = [
    ["Enabled", { state: "granted", reason: null }],
    ["DisabledForApplication", { state: "denied", reason: "app-off" }],
    ["DisabledByManifest", { state: "denied", reason: "app-off" }],
    ["DisabledForUser", { state: "denied", reason: "system-off" }],
    ["DisabledByGroupPolicy", { state: "denied", reason: "system-off" }],
  ] as const;
  for (const [answer, expected] of cases) {
    const { run, calls } = runner({ "powershell.exe": ok(answer + "\r\n") });
    assert.deepEqual(await probeDesktopNotificationStatus({ ...base, platform: "win32", run }), { ...expected, canOpenSettings: true }, answer);
    assert.deepEqual(calls, [{ file: "powershell.exe", args: ["-NoProfile", "-NonInteractive", "-Command", windowsToastSettingScript("si.goat.goat2.dev")] }]);
  }
  assert.match(windowsToastSettingScript("si.goat.goat2.dev"), /CreateToastNotifier\('si\.goat\.goat2\.dev'\)\.Setting/u);
});

it("reports Windows as unknown for anything but a known answer", async () => {
  const unknown = { state: "unknown", reason: "os-unreadable", canOpenSettings: true };
  for (const reply of [null, { code: 1, stdout: "", stderr: "Element not found." }, ok(""), ok("Maybe"), ok("toString"), ok("constructor"), { code: 1, stdout: "Enabled" }]) {
    assert.deepEqual(await probeDesktopNotificationStatus({ ...base, platform: "win32", run: runner({ "powershell.exe": reply }).run }), unknown);
  }
  const odd = runner({ "powershell.exe": ok("Enabled") });
  assert.deepEqual(await probeDesktopNotificationStatus({ ...base, appUserModelId: "x'); Remove-Item ('y", platform: "win32", run: odd.run }), unknown);
  assert.deepEqual(odd.calls, [], "an id that is not plain never reaches PowerShell");
});

it("on Linux reports only what rules banners out, never granted", async () => {
  const server = ok("('gnome-shell', 'GNOME', '46', '1.2')");
  const gnome = { ...base, platform: "linux" as const, currentDesktop: "ubuntu:GNOME" };
  const unknown = { state: "unknown", reason: "os-unreadable", canOpenSettings: true };
  assert.deepEqual(await probeDesktopNotificationStatus({ ...gnome, run: runner({ gdbus: server, gsettings: ok("true\n") }).run }), unknown);
  assert.deepEqual(await probeDesktopNotificationStatus({ ...gnome, run: runner({ gdbus: server, gsettings: ok("false\n") }).run }), { state: "muted", reason: "do-not-disturb", canOpenSettings: true });
  assert.deepEqual(await probeDesktopNotificationStatus({ ...gnome, run: runner({ gdbus: server, gsettings: { code: 1, stdout: "" } }).run }), unknown);
  // GNOME's switch says nothing about KDE's Do Not Disturb, so KDE never reads it.
  const kde = runner({ gdbus: server, gsettings: ok("false\n") });
  assert.deepEqual(await probeDesktopNotificationStatus({ ...base, platform: "linux", currentDesktop: "KDE", run: kde.run }), unknown);
  assert.deepEqual(kde.calls.map((c) => c.file), ["gdbus"]);
});

it("reports no server only on the bus's own answer", async () => {
  const gnome = { ...base, platform: "linux" as const, currentDesktop: "GNOME" };
  for (const stderr of ["Error: GDBus.Error:org.freedesktop.DBus.Error.ServiceUnknown: The name is not activatable", "GDBus.Error:org.freedesktop.DBus.Error.NameHasNoOwner: no owner"]) {
    assert.deepEqual(await probeDesktopNotificationStatus({ ...gnome, run: runner({ gdbus: { code: 1, stdout: "", stderr } }).run }), { state: "unavailable", reason: "no-server", canOpenSettings: true });
  }
  for (const reply of [null, { code: 1, stdout: "", stderr: "Error connecting: Could not connect: Permission denied" }]) {
    assert.equal((await probeDesktopNotificationStatus({ ...gnome, run: runner({ gdbus: reply }).run })).state, "unknown");
  }
});

it("offers Linux settings only on a desktop it knows, and reports unsupported apart from the OS", async () => {
  const run = runner({}).run;
  assert.equal((await probeDesktopNotificationStatus({ ...base, platform: "linux", currentDesktop: "sway", run })).canOpenSettings, false);
  assert.deepEqual(await probeDesktopNotificationStatus({ ...base, platform: "linux", currentDesktop: "KDE", supported: false, run }), { state: "unavailable", reason: "unsupported", canOpenSettings: true });
  assert.deepEqual(await probeDesktopNotificationStatus({ ...base, platform: "freebsd", run }), { state: "unavailable", reason: "unsupported", canOpenSettings: false });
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

it("launches only the current Linux desktop's settings and reports when none starts", async () => {
  assert.deepEqual(linuxNotificationSettingsCommands("KDE"), [["systemsettings", "kcm_notifications"], ["systemsettings5", "kcm_notifications"]]);
  assert.deepEqual(linuxNotificationSettingsCommands("ubuntu:GNOME"), [["gnome-control-center", "notifications"]]);
  assert.deepEqual(linuxNotificationSettingsCommands("XFCE"), [["xfce4-notifyd-config"]]);
  assert.deepEqual(linuxNotificationSettingsCommands("X-Cinnamon"), [["cinnamon-settings", "notifications"]]);
  assert.deepEqual(linuxNotificationSettingsCommands("sway"), []);
  assert.deepEqual(linuxNotificationSettingsCommands(undefined), []);

  const tried: string[] = [];
  const openExternal = async () => assert.fail("Linux opens no URL");
  assert.equal(await openDesktopNotificationSettings({ platform: "linux", currentDesktop: "KDE", openExternal, launch: async (file) => { tried.push(file); return file === "systemsettings5"; } }), true);
  assert.deepEqual(tried, ["systemsettings", "systemsettings5"]);
  assert.equal(await openDesktopNotificationSettings({ platform: "linux", currentDesktop: "sway", openExternal, launch: async () => assert.fail("no guess on an unknown desktop") }), false);
  assert.equal(await openDesktopNotificationSettings({ platform: "linux", currentDesktop: "GNOME", openExternal, launch: async () => false }), false);
  assert.equal(await openDesktopNotificationSettings({ platform: "aix", currentDesktop: "", openExternal, launch: async () => true }), false);
});

it("drops the host identity from a probe's environment", () => {
  assert.deepEqual(childEnv({ PATH: "/bin", DISPLAY: ":0", GOAT2_HOST_TOKEN: "x", GOAT_A: "y", T3CODE_B: "z", T3_ACP_MCP_C: "w", ELECTRON_RUN_AS_NODE: "1" }), { PATH: "/bin", DISPLAY: ":0" });
});
