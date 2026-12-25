// What the shipped Linux launcher (scripts/release/package-platform-release.ts buildLinuxDesktopWrapper) and the app agree
// on: the name the launcher saves NODE_EXTRA_CA_CERTS under, and what a start without Chromium's sandbox means. Node
// built-ins only: the release scripts import this file.

export const PRESERVED_EXTRA_CA_CERTS_ENV = "GOAT2_PRESERVED_NODE_EXTRA_CA_CERTS";

const CONTROL_CHAR_PATTERN = /[\u0000-\u001F\u007F]/;

/**
 * chrome-sandbox beside the app: usable (root-owned, mode 4755), a plain file without that setup, on a nosuid mount where
 * setting it up cannot help, or no file GOAT would ask root to change.
 */
export type ChromeSandboxHelper = "ready" | "not_set_up" | "blocked" | "missing";

export interface ChromiumSandboxFacts {
  /** Chromium's own `no-sandbox` switch: the launcher adds it when neither the helper nor user namespaces work. */
  readonly noSandboxSwitch: boolean;
  readonly helperPath: string;
  readonly helper: ChromeSandboxHelper;
  /** The app version that last found the helper set up; null when none has. */
  readonly helperReadyIn: string | null;
  readonly appVersion: string;
}

export interface ChromiumSandboxStatus {
  readonly sandboxed: boolean;
  readonly helper: ChromeSandboxHelper;
  /** An earlier version had the helper set up; an update puts a copy from the archive in its place. */
  readonly lostInUpdate: boolean;
  /** The one command that sets the helper up; null when it would not help. */
  readonly fixCommand: string | null;
}

/** chown clears the setuid bit, so chmod runs after it. */
export function chromiumSandboxFixCommand(helperPath: string): string {
  const quoted = "'" + helperPath.replaceAll("'", "'\\''") + "'";
  return `sudo chown root:root ${quoted} && sudo chmod 4755 ${quoted}`;
}

export function chromiumSandboxStatus(facts: ChromiumSandboxFacts): ChromiumSandboxStatus {
  const sandboxed = !facts.noSandboxSwitch;
  return {
    sandboxed,
    helper: facts.helper,
    lostInUpdate: facts.helper === "not_set_up" && facts.helperReadyIn !== null && facts.helperReadyIn !== facts.appVersion,
    fixCommand: !sandboxed && facts.helper === "not_set_up" ? chromiumSandboxFixCommand(facts.helperPath) : null,
  };
}

const HELPER_LOG_TEXT: Readonly<Record<ChromeSandboxHelper, string>> = {
  ready: "chrome-sandbox is set up",
  not_set_up: "chrome-sandbox is not root-owned with mode 4755",
  blocked: "chrome-sandbox is on a nosuid mount",
  missing: "chrome-sandbox is missing",
};

export function chromiumSandboxLogLine(status: ChromiumSandboxStatus): string {
  const helper = HELPER_LOG_TEXT[status.helper] + (status.lostInUpdate ? " (an update replaced the one that was set up)" : "");
  return status.sandboxed
    ? `linux sandbox: the Chromium sandbox is on; ${helper}`
    : `linux sandbox: running without the Chromium sandbox (--no-sandbox); ${helper}. Settings > Security & System shows how to turn it on`;
}

/** Whether the mount that holds an absolute real path has nosuid, from the text of /proc/self/mountinfo. */
export function isNosuidMount(mountinfo: string, path: string): boolean {
  let best = -1;
  let nosuid = false;
  for (const line of mountinfo.split("\n")) {
    const [, , , , rawPoint, options] = line.split(" ");
    if (rawPoint === undefined || options === undefined) continue;
    const point = rawPoint.replace(/\\([0-7]{3})/g, (_, octal: string) => String.fromCharCode(parseInt(octal, 8)));
    const holds = point === "/" || path === point || path.startsWith(point + "/");
    // A later mount on the same point covers the earlier one.
    if (!holds || point.length < best) continue;
    best = point.length;
    nosuid = options.split(",").includes("nosuid");
  }
  return nosuid;
}

/**
 * Recovers the `NODE_EXTRA_CA_CERTS` path the Linux launcher saved before Electron's
 * `EnableNodeOptionsEnvironmentVariable=false` fuse removed the variable.
 */
export function resolvePreservedLinuxExtraCaCerts(
  env: Readonly<Record<string, string | undefined>>,
): string | undefined {
  const raw = env[PRESERVED_EXTRA_CA_CERTS_ENV] ?? env["NODE_EXTRA_CA_CERTS"];
  if (typeof raw !== "string" || raw.length === 0) return undefined;
  const trimmed = raw.replace(/\r?\n$/, "");
  if (!trimmed.startsWith("/") || CONTROL_CHAR_PATTERN.test(trimmed)) return undefined;
  return trimmed;
}
