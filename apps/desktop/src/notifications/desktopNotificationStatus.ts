// N-3: what the OS says about GOAT's notifications, and the one-click way to its notification settings.
// Electron's renderer Notification.permission comes from the session permission handler, never from the OS, so it is
// not read here. Each platform reports only what it can read: Windows its toast switches in the registry, Linux its
// notification server and GNOME's Do Not Disturb, macOS nothing (Electron does not expose UNUserNotificationCenter),
// which is reported as "unknown". Loaded on demand (mainIpcHandlers.ts) so the boot chunk does not carry it.
import { execFile, spawn } from "node:child_process";

export type DesktopNotificationState = "granted" | "denied" | "muted" | "unavailable" | "unknown";
export type DesktopNotificationReason = "system-off" | "app-off" | "do-not-disturb" | "no-server" | "unsupported" | "os-unreadable";
export interface DesktopNotificationStatus {
  readonly state: DesktopNotificationState;
  readonly reason: DesktopNotificationReason | null;
  readonly canOpenSettings: boolean;
}
/** The finished run (exit code and stdout), or null when the program did not start or timed out. */
export type ProbeRun = (file: string, args: readonly string[]) => Promise<{ readonly code: number; readonly stdout: string } | null>;
/** Starts a detached program; true once it started. */
export type Launch = (file: string, args: readonly string[]) => Promise<boolean>;

export interface StatusDeps {
  readonly platform: NodeJS.Platform;
  /** Electron's Notification.isSupported(). */
  readonly supported: boolean;
  /** The Windows AppUserModelID the process runs under (its per-app toast switch lives under it). */
  readonly appUserModelId: string;
  readonly run: ProbeRun;
}

const AUMID = /^[A-Za-z0-9._-]{1,128}$/u;
const WINDOWS_TOASTS = "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\PushNotifications";
const WINDOWS_APPS = "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Notifications\\Settings";

const status = (state: DesktopNotificationState, reason: DesktopNotificationReason | null, canOpenSettings = true): DesktopNotificationStatus =>
  ({ state, reason, canOpenSettings });

/** A DWORD switch: false when set to 0, true when set otherwise or absent (reg exits 1), null when reg could not run. */
async function windowsSwitch(run: ProbeRun, key: string, value: "ToastEnabled" | "Enabled"): Promise<boolean | null> {
  const result = await run("reg", ["query", key, "/v", value]);
  if (result === null) return null;
  if (result.code === 1) return true;
  if (result.code !== 0) return null;
  const match = new RegExp("\\b" + value + "\\s+REG_DWORD\\s+0x([0-9a-f]+)", "iu").exec(result.stdout);
  return match?.[1] === undefined ? null : Number.parseInt(match[1], 16) !== 0;
}

export async function probeDesktopNotificationStatus(d: StatusDeps): Promise<DesktopNotificationStatus> {
  if (d.platform !== "darwin" && d.platform !== "win32" && d.platform !== "linux") return status("unavailable", "unsupported", false);
  if (!d.supported) return status("unavailable", "unsupported", d.platform !== "linux");
  if (d.platform === "darwin") return status("unknown", "os-unreadable");
  if (d.platform === "win32") {
    const system = await windowsSwitch(d.run, WINDOWS_TOASTS, "ToastEnabled");
    if (system === false) return status("denied", "system-off");
    const app = AUMID.test(d.appUserModelId) ? await windowsSwitch(d.run, WINDOWS_APPS + "\\" + d.appUserModelId, "Enabled") : null;
    if (app === false) return status("denied", "app-off");
    return system === true && app === true ? status("granted", null) : status("unknown", "os-unreadable");
  }
  // Linux: a notification server must own org.freedesktop.Notifications on the session bus.
  const server = await d.run("gdbus", [
    "call", "--session", "--dest", "org.freedesktop.Notifications", "--object-path", "/org/freedesktop/Notifications",
    "--method", "org.freedesktop.Notifications.GetServerInformation",
  ]);
  if (server !== null && server.code !== 0) return status("unavailable", "no-server");
  const banners = await d.run("gsettings", ["get", "org.gnome.desktop.notifications", "show-banners"]);
  if (banners?.code === 0 && banners.stdout.trim() === "false") return status("muted", "do-not-disturb");
  return server === null ? status("unknown", "os-unreadable") : status("granted", null);
}

export const NOTIFICATION_SETTINGS_URLS = Object.freeze({
  darwin: "x-apple.systempreferences:com.apple.Notifications-Settings.extension",
  win32: "ms-settings:notifications",
});

type Command = readonly [string, ...string[]];
const GNOME: Command = ["gnome-control-center", "notifications"];
const KDE: readonly Command[] = [["systemsettings", "kcm_notifications"], ["systemsettings5", "kcm_notifications"]];
const XFCE: Command = ["xfce4-notifyd-config"];
const CINNAMON: Command = ["cinnamon-settings", "notifications"];

/** Linux settings programs to try, the current desktop's first (XDG_CURRENT_DESKTOP is a colon list). */
export function linuxNotificationSettingsCommands(currentDesktop: string | undefined): readonly Command[] {
  const desktops = (currentDesktop ?? "").toUpperCase().split(":");
  const first: Command[] = [];
  if (desktops.includes("KDE")) first.push(...KDE);
  if (desktops.includes("XFCE")) first.push(XFCE);
  if (desktops.includes("X-CINNAMON") || desktops.includes("CINNAMON")) first.push(CINNAMON);
  if (desktops.some((name) => name === "GNOME" || name === "UNITY" || name === "BUDGIE")) first.push(GNOME);
  const all = [...first, GNOME, ...KDE, XFCE, CINNAMON];
  return all.filter((command, index) => all.indexOf(command) === index);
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

const PROBE_TIMEOUT_MS = 3_000;
const HOST_ENV = /^(?:GOAT2_|GOAT_|T3CODE_|T3_ACP_MCP_)|^ELECTRON_RUN_AS_NODE$/u;

/** The child's environment: this process's, without the host identity a child must never inherit. */
export function childEnv(env: NodeJS.ProcessEnv): NodeJS.ProcessEnv {
  return Object.fromEntries(Object.entries(env).filter(([key]) => !HOST_ENV.test(key)));
}

export const runProbe: ProbeRun = (file, args) =>
  new Promise((resolve) => {
    execFile(file, args, { timeout: PROBE_TIMEOUT_MS, windowsHide: true, env: childEnv(process.env) }, (error, stdout) => {
      if (error === null) return resolve({ code: 0, stdout: String(stdout) });
      const code = (error as { code?: unknown }).code;
      resolve(typeof code === "number" && error.killed !== true ? { code, stdout: String(stdout) } : null);
    });
  });

export const launchDetached: Launch = (file, args) =>
  new Promise((resolve) => {
    const child = spawn(file, args, { detached: true, stdio: "ignore", windowsHide: true, env: childEnv(process.env) });
    child.once("error", () => resolve(false));
    child.once("spawn", () => {
      child.unref();
      resolve(true);
    });
  });
