// N-3: what the OS says about GOAT's notifications, and the one-click way to its notification settings.
// Electron's renderer Notification.permission comes from the session permission handler, never from the OS, so it is
// not read here. Each platform reports only what it measured:
// - Windows asks the OS itself: ToastNotificationManager.CreateToastNotifier(<AppUserModelID>).Setting, the value
//   Windows uses to decide whether this app's toasts show (Enabled, DisabledForApplication, DisabledForUser,
//   DisabledByGroupPolicy, DisabledByManifest).
// - Linux reports only what rules banners out: no notification server on the session bus, or GNOME's Do Not Disturb.
//   Nothing on Linux tells GOAT that its own banners are allowed, so it never reports "granted".
// - macOS answers through the packaged app's add-on (macNotificationSettings.ts). "unknown" when nobody was asked yet, or when
//   there is no answer (a dev run). A Focus is reported only where macOS already lets GOAT read it: GOAT never asks for that.
// Loaded on demand (desktopNotificationIpc.ts) so the boot chunk does not carry it.
import { execFile, spawn } from "node:child_process";
import type { MacNotificationReading, ReadMacNotifications } from "./macNotificationSettings.ts";

export type DesktopNotificationState = "granted" | "denied" | "muted" | "unavailable" | "unknown";
export type DesktopNotificationReason = "system-off" | "app-off" | "do-not-disturb" | "no-server" | "unsupported" | "os-unreadable";
export interface DesktopNotificationStatus {
  readonly state: DesktopNotificationState;
  readonly reason: DesktopNotificationReason | null;
  readonly canOpenSettings: boolean;
}
/** The finished run (exit code and output), or null when the program did not start or timed out. */
export type ProbeRun = (file: string, args: readonly string[]) => Promise<{ readonly code: number; readonly stdout: string; readonly stderr: string } | null>;
/** Starts a settings program; true when it started and did not fail right away. */
export type Launch = (file: string, args: readonly string[]) => Promise<boolean>;

export interface StatusDeps {
  readonly platform: NodeJS.Platform;
  /** Electron's Notification.isSupported(). */
  readonly supported: boolean;
  /** The Windows AppUserModelID the process runs under. */
  readonly appUserModelId: string;
  /** XDG_CURRENT_DESKTOP on Linux. */
  readonly currentDesktop: string | undefined;
  readonly run: ProbeRun;
  /** macOS: this app's settings, or null when macOS gave none. */
  readonly readMac?: ReadMacNotifications;
}

const AUMID = /^[A-Za-z0-9._-]{1,128}$/u;
// The bus's own answer when nothing owns or can be started for the name; any other failure is not an answer.
const NO_SERVER = /org\.freedesktop\.DBus\.Error\.(?:ServiceUnknown|NameHasNoOwner)/u;
const WINDOWS_SETTING: Readonly<Record<string, DesktopNotificationStatus>> = {
  Enabled: { state: "granted", reason: null, canOpenSettings: true },
  DisabledForApplication: { state: "denied", reason: "app-off", canOpenSettings: true },
  DisabledByManifest: { state: "denied", reason: "app-off", canOpenSettings: true },
  DisabledForUser: { state: "denied", reason: "system-off", canOpenSettings: true },
  DisabledByGroupPolicy: { state: "denied", reason: "system-off", canOpenSettings: true },
};

const status = (state: DesktopNotificationState, reason: DesktopNotificationReason | null, canOpenSettings: boolean): DesktopNotificationStatus =>
  ({ state, reason, canOpenSettings });

/** The PowerShell line that prints the toast setting for an AppUserModelID already checked against AUMID. */
export function windowsToastSettingScript(appUserModelId: string): string {
  return (
    "[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] | Out-Null; " +
    "[Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('" + appUserModelId + "').Setting.ToString()"
  );
}

// UNAuthorizationStatus denied and authorized, UNNotificationSettingDisabled, UNAlertStyleNone.
const MAC = { denied: 1, authorized: 2, alertsDisabled: 1, styleNone: 0 } as const;

function macStatus(reading: MacNotificationReading | null): DesktopNotificationStatus {
  if (reading?.authorization === MAC.denied) return status("denied", "app-off", true);
  if (reading?.authorization !== MAC.authorized) return status("unknown", "os-unreadable", true);
  if (reading.alert === MAC.alertsDisabled || reading.alertStyle === MAC.styleNone) return status("denied", "app-off", true);
  return reading.focused === true ? status("muted", "do-not-disturb", true) : status("granted", null, true);
}

const desktopsOf = (currentDesktop: string | undefined) => (currentDesktop ?? "").toUpperCase().split(":").filter(Boolean);

export async function probeDesktopNotificationStatus(d: StatusDeps): Promise<DesktopNotificationStatus> {
  if (d.platform !== "darwin" && d.platform !== "win32" && d.platform !== "linux") return status("unavailable", "unsupported", false);
  const canOpen = d.platform !== "linux" || linuxNotificationSettingsCommands(d.currentDesktop).length > 0;
  if (!d.supported) return status("unavailable", "unsupported", canOpen);
  if (d.platform === "darwin") return macStatus((await d.readMac?.()) ?? null);
  if (d.platform === "win32") {
    if (!AUMID.test(d.appUserModelId)) return status("unknown", "os-unreadable", true);
    const result = await d.run("powershell.exe", ["-NoProfile", "-NonInteractive", "-Command", windowsToastSettingScript(d.appUserModelId)]);
    const setting = result?.code === 0 ? result.stdout.trim() : "";
    const answer = Object.hasOwn(WINDOWS_SETTING, setting) ? WINDOWS_SETTING[setting] : undefined;
    return answer ?? status("unknown", "os-unreadable", true);
  }
  const server = await d.run("gdbus", [
    "call", "--session", "--dest", "org.freedesktop.Notifications", "--object-path", "/org/freedesktop/Notifications",
    "--method", "org.freedesktop.Notifications.GetServerInformation",
  ]);
  if (server !== null && server.code !== 0 && NO_SERVER.test(server.stderr + server.stdout)) return status("unavailable", "no-server", canOpen);
  if (desktopsOf(d.currentDesktop).includes("GNOME")) {
    const banners = await d.run("gsettings", ["get", "org.gnome.desktop.notifications", "show-banners"]);
    if (banners?.code === 0 && banners.stdout.trim() === "false") return status("muted", "do-not-disturb", canOpen);
  }
  return status("unknown", "os-unreadable", canOpen);
}

export const NOTIFICATION_SETTINGS_URLS = Object.freeze({
  darwin: "x-apple.systempreferences:com.apple.Notifications-Settings.extension",
  win32: "ms-settings:notifications",
});

type Command = readonly [string, ...string[]];

/** The current Linux desktop's notification settings programs (XDG_CURRENT_DESKTOP is a colon list); none when unknown. */
export function linuxNotificationSettingsCommands(currentDesktop: string | undefined): readonly Command[] {
  const desktops = desktopsOf(currentDesktop);
  if (desktops.includes("KDE")) return [["systemsettings", "kcm_notifications"], ["systemsettings5", "kcm_notifications"]];
  if (desktops.includes("XFCE")) return [["xfce4-notifyd-config"]];
  if (desktops.includes("X-CINNAMON") || desktops.includes("CINNAMON")) return [["cinnamon-settings", "notifications"]];
  if (desktops.some((name) => name === "GNOME" || name === "UNITY")) return [["gnome-control-center", "notifications"]];
  return [];
}

export interface OpenDeps {
  readonly platform: NodeJS.Platform;
  readonly currentDesktop: string | undefined;
  readonly openExternal: (url: string) => Promise<void>;
  readonly launch: Launch;
}

/** Opens the OS notification settings; false when none could be opened. */
export async function openDesktopNotificationSettings(d: OpenDeps): Promise<boolean> {
  if (d.platform === "darwin" || d.platform === "win32") {
    try {
      await d.openExternal(NOTIFICATION_SETTINGS_URLS[d.platform]);
      return true;
    } catch {
      return false;
    }
  }
  if (d.platform !== "linux") return false;
  for (const [file, ...args] of linuxNotificationSettingsCommands(d.currentDesktop)) {
    if (await d.launch(file, args)) return true;
  }
  return false;
}

const PROBE_TIMEOUT_MS = 5_000;
/** A settings program that fails (missing module, no display) exits within this; one still running opened its window. */
const LAUNCH_SETTLE_MS = 1_500;
const HOST_ENV = /^(?:GOAT2_|GOAT_|T3CODE_|T3_ACP_MCP_)|^ELECTRON_RUN_AS_NODE$/u;

/** The child's environment: this process's, without the host identity a child must never inherit. */
export function childEnv(env: NodeJS.ProcessEnv): NodeJS.ProcessEnv {
  return Object.fromEntries(Object.entries(env).filter(([key]) => !HOST_ENV.test(key)));
}

export const runProbe: ProbeRun = (file, args) =>
  new Promise((resolve) => {
    execFile(file, args, { timeout: PROBE_TIMEOUT_MS, windowsHide: true, env: childEnv(process.env) }, (error, stdout, stderr) => {
      if (error === null) return resolve({ code: 0, stdout: String(stdout), stderr: String(stderr) });
      const code = (error as { code?: unknown }).code;
      resolve(typeof code === "number" && error.killed !== true ? { code, stdout: String(stdout), stderr: String(stderr) } : null);
    });
  });

export const launchDetached: Launch = (file, args) =>
  new Promise((resolve) => {
    const child = spawn(file, args, { detached: true, stdio: "ignore", windowsHide: true, env: childEnv(process.env) });
    let timer: ReturnType<typeof setTimeout> | undefined;
    child.once("error", () => {
      clearTimeout(timer);
      resolve(false);
    });
    child.once("exit", (code) => {
      clearTimeout(timer);
      resolve(code === 0);
    });
    child.once("spawn", () => {
      timer = setTimeout(() => {
        child.removeAllListeners("exit");
        child.unref();
        resolve(true);
      }, LAUNCH_SETTLE_MS);
    });
  });
