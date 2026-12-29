import assert from "node:assert/strict";
import { it } from "node:test";
import {
  childEnv,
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

it("drops the host identity from a probe's environment", () => {
  assert.deepEqual(childEnv({ PATH: "/bin", DISPLAY: ":0", GOAT2_HOST_TOKEN: "x", GOAT_A: "y", T3CODE_B: "z", T3_ACP_MCP_C: "w", ELECTRON_RUN_AS_NODE: "1" }), { PATH: "/bin", DISPLAY: ":0" });
});
