import type { ServerProviderEntry } from "../providers/wire.ts";

const PRIMARY_DRIVERS = ["claudeAgent", "codex", "antigravity"] as const;
const ACTIVE_INSTALL_PHASES = new Set(["downloading", "extracting", "verifying"]);

export type WelcomeRow = { driver: string; entry?: ServerProviderEntry | undefined };

export type WelcomeDetectionBadge =
  | { readonly kind: "checking"; readonly version: null }
  | { readonly kind: "installed"; readonly version: string | null }
  | { readonly kind: "not_installed"; readonly version: null }
  | { readonly kind: "unknown"; readonly version: null };

export type WelcomeInstallState =
  | { readonly kind: "idle" }
  | {
      readonly kind: "installing";
      readonly phase: "downloading" | "extracting" | "verifying";
      readonly percent: number | null;
      readonly version: string | null;
      readonly operationId: string | null;
      readonly message: string | null;
    }
  | { readonly kind: "failed"; readonly message: string | null };

export interface WelcomeProgressSummary {
  readonly installedCount: number;
  readonly connectedCount: number;
  readonly missingCount: number;
  readonly primaryTotal: number;
}

export function welcomeRows(entries: readonly ServerProviderEntry[]): WelcomeRow[] {
  const rank = (entry: ServerProviderEntry) => {
    const status = welcomeStatus(entry);
    return status === "connected" ? 4 : status === "connect" ? 3 : entry.probe.installed && entry.probe.status !== "disabled" ? 2 : status === "install" ? 1 : 0;
  };
  const rows: WelcomeRow[] = PRIMARY_DRIVERS.map((driver) => ({
    driver,
    entry: entries
      .filter((e) => e.driver === driver)
      .reduce<ServerProviderEntry | undefined>((best, e) => (!best || rank(e) > rank(best) ? e : best), undefined),
  }));
  const used = new Set(rows.map((row) => row.entry?.instanceId));
  return rows.concat(entries.filter((e) => e.probe.installed && !used.has(e.instanceId)).map((entry) => ({ driver: entry.driver, entry })));
}

export function welcomeStatus(entry: ServerProviderEntry | undefined): "checking" | "connected" | "connect" | "install" | "unknown" {
  if (!entry) return "checking";
  const p = entry.probe;
  // Off: unknown, unless the host switched a built-in off because it is not installed here (issue 4258).
  if (p.status === "disabled") return !p.installed && p.cli === "missing" ? "install" : "unknown";
  // Antigravity's probe emits no cli value; installed:false/error is its missing-runtime resolve result.
  const antigravityMissing = entry.driver === "antigravity" && !p.installed && p.status === "error" && p.cli == null;
  if (p.cli === "missing" || antigravityMissing) return "install";
  if (p.installed && p.auth.status === "unauthenticated") return "connect";
  if (p.status === "error" || (p.status === "warning" && p.auth.status === "unknown")) return "unknown";
  if (!p.installed) return "install";
  if (p.auth.status === "authenticated") return "connected";
  return "unknown";
}

/** Mirrors providers/view.ts: user-disabled placeholder rows emit installed:true without probing. */
function isInstallKnown(entry: ServerProviderEntry): boolean {
  return entry.probe.status !== "disabled" || (!entry.probe.installed && entry.probe.cli === "missing");
}

function normalizeVersion(raw: string | null | undefined): string | null {
  const trimmed = raw?.trim().replace(/^v/i, "") ?? "";
  return trimmed.length > 0 ? trimmed : null;
}

export function welcomeDetectionBadge(entry: ServerProviderEntry | undefined, available: boolean): WelcomeDetectionBadge {
  if (!available) return { kind: "checking", version: null };
  if (!entry) return { kind: "unknown", version: null };
  if (isInstallKnown(entry) && entry.probe.installed && entry.probe.cli !== "missing") {
    return { kind: "installed", version: normalizeVersion(entry.probe.version) };
  }
  if (welcomeStatus(entry) === "install") {
    return { kind: "not_installed", version: null };
  }
  return { kind: "unknown", version: null };
}

export function welcomeProgressSummary(rows: readonly WelcomeRow[], available: boolean): WelcomeProgressSummary {
  const primaryRows = rows.slice(0, PRIMARY_DRIVERS.length);
  let installedCount = 0;
  let connectedCount = 0;
  let missingCount = 0;
  for (const row of primaryRows) {
    const badge = welcomeDetectionBadge(row.entry, available);
    if (badge.kind === "installed") {
      installedCount += 1;
      if (row.entry && welcomeStatus(row.entry) === "connected") connectedCount += 1;
    } else if (badge.kind === "not_installed") {
      missingCount += 1;
    }
  }
  return { installedCount, connectedCount, missingCount, primaryTotal: PRIMARY_DRIVERS.length };
}

export function welcomeInstallState(entry: ServerProviderEntry | undefined): WelcomeInstallState {
  const inst = entry?.install;
  if (!entry || !inst) return { kind: "idle" };
  if (ACTIVE_INSTALL_PHASES.has(inst.phase)) {
    const hasTotals =
      typeof inst.totalBytes === "number" &&
      inst.totalBytes > 0 &&
      typeof inst.downloadedBytes === "number" &&
      Number.isFinite(inst.downloadedBytes);
    const percent = hasTotals
      ? Math.max(0, Math.min(100, Math.round((inst.downloadedBytes / (inst.totalBytes ?? 1)) * 100)))
      : null;
    return {
      kind: "installing",
      phase: inst.phase as "downloading" | "extracting" | "verifying",
      percent,
      version: inst.version ?? null,
      operationId: inst.operationId ?? null,
      message: inst.message ?? null,
    };
  }
  // Ignore stale failure state if the CLI is already installed (e.g., user installed manually and refreshed).
  if (inst.phase === "failed" && !entry.probe.installed && welcomeStatus(entry) === "install") {
    return { kind: "failed", message: inst.message ?? null };
  }
  return { kind: "idle" };
}

function detectPlatform(): "unix" | "windows" {
  if (typeof navigator === "undefined") return "unix";
  const maybeUad = "userAgentData" in navigator ? (navigator as { userAgentData?: { platform?: string } }).userAgentData : undefined;
  const raw = maybeUad?.platform || navigator.platform || navigator.userAgent || "";
  return /win/i.test(raw) && !/darwin/i.test(raw) ? "windows" : "unix";
}

/** Exact vendor CLI install commands matching crates/goat2-host-engines/src/providers/install_recipes*.rs. */
export function welcomeCliInstallCommand(driver: string, platform: "unix" | "windows" = detectPlatform()): string | null {
  if (driver === "codex") return "npm install -g @openai/codex@latest";
  if (driver === "claudeAgent") {
    return platform === "windows"
      ? "irm https://claude.ai/install.ps1 | iex"
      : "curl -fsSL https://claude.ai/install.sh | bash";
  }
  if (driver === "antigravity") {
    return platform === "windows"
      ? "irm https://antigravity.google/cli/install.ps1 | iex"
      : "curl -fsSL https://antigravity.google/cli/install.sh | bash";
  }
  return null;
}

export function welcomeCliSignInCommand(driver: string, entries: readonly ServerProviderEntry[] | null): string | null {
  if (driver === "codex") return "codex login";
  if (driver === "claudeAgent") {
    const msg = entries?.find((e) => e.driver === "claudeAgent")?.probe.message ?? "";
    const match = /`([^`]*claude auth login[^`]*)`/.exec(msg);
    return match?.[1] ?? "claude auth login";
  }
  return null;
}
