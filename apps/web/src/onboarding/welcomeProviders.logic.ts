import { isStartableProviderEntry } from "../providers/defaultSelection.ts";
import { isNonReinstallableFailure, isProbeChecking } from "../providers/view.ts";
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

/** The one next step for a provider. "manual": GOAT cannot do it, so the row shows the command or the guide. */
export type WelcomeSetupStep =
  | "checking"
  | "turn_on"
  | "install"
  | "install_manual"
  | "sign_in"
  | "sign_in_manual"
  /** Installed, but its check could not tell whether anyone is signed in. */
  | "sign_in_check"
  | "repair"
  | "repair_manual"
  /** Signed in, but the account needs something only its details page or the provider can solve. */
  | "attention"
  | "no_models"
  /** The check did not find out. */
  | "recheck"
  | "ready"
  /** Ready to use, but the provider does not say whether anyone is signed in: its first use tells. */
  | "ready_unverified";

/** Installers that refuse to run over a copy that is already there (install_recipes.rs, self_updating). */
export const NO_REINSTALL: ReadonlySet<string> = new Set(["antigravity"]);

/** Antigravity's probe emits no cli value; installed:false/error is its missing-runtime resolve result. */
function isMissing(entry: ServerProviderEntry): boolean {
  const p = entry.probe;
  return p.cli === "missing" || (entry.driver === "antigravity" && !p.installed && p.status === "error" && p.cli == null);
}

/** The host's own rule (providers/mod.rs install_known): a row with none of these says "installed" without knowing it. */
function installProven(entry: ServerProviderEntry): boolean {
  const p = entry.probe;
  return p.installed && (Boolean(p.version) || p.cli != null || Boolean(p.binaryPath) || p.models.length > 0);
}

/**
 * Which step a provider needs next. undefined: the host's list does not name it. Only auth.status "authenticated" counts as
 * a sign-in: the host derives loginState "signed_in" for every ready row, also when it could not tell (capability_manifest.rs).
 */
export function welcomeSetupStep(entry: ServerProviderEntry | undefined): WelcomeSetupStep {
  if (!entry) return "recheck";
  const p = entry.probe;
  const install = entry.setup?.canInstall === true ? "install" : "install_manual";
  const signIn = entry.setup?.canAuthenticate === true ? "sign_in" : "sign_in_manual";
  // Off: its install state is unknown, unless the host switched a built-in off because it is not installed here (issue 4258).
  if (!entry.enabled) return isMissing(entry) && !p.installed ? install : "turn_on";
  if (isMissing(entry)) return install;
  // On, but the row still is the one from before: the check has not run yet.
  if (p.status === "disabled") return "recheck";
  if (isProbeChecking(p)) return "checking";
  // These need the details page: a link to accept, or another account or plan.
  if (p.auth.action || p.auth.planRequired === true) return "attention";
  // Before a failure: a provider that cannot start without a sign-in reports both.
  if (p.installed && (p.auth.status === "unauthenticated" || p.auth.expired === true)) return signIn;
  if (p.status === "error") {
    if (!installProven(entry)) return "recheck";
    if (isNonReinstallableFailure(p.message)) return "attention";
    return entry.setup?.canInstall === true && !NO_REINSTALL.has(entry.driver) ? "repair" : "repair_manual";
  }
  if (!p.installed) return install;
  if (p.status === "warning" && p.auth.status === "unknown") {
    return installProven(entry) && entry.setup?.canAuthenticate === true ? "sign_in_check" : "recheck";
  }
  if (entry.accountHealth?.closedReason === "needs_reauth") return signIn;
  if (!isStartableProviderEntry(entry)) return "attention";
  if (p.models.length === 0) return "no_models";
  return p.auth.status === "authenticated" ? "ready" : "ready_unverified";
}

/** A new thread can start on it now. */
export function isWelcomeReady(entry: ServerProviderEntry | undefined): boolean {
  const step = welcomeSetupStep(entry);
  return step === "ready" || step === "ready_unverified";
}

/** How far along a provider is, to pick the account a named row shows. */
const STEP_RANK: Readonly<Record<WelcomeSetupStep, number>> = {
  ready: 9,
  ready_unverified: 8,
  no_models: 7,
  sign_in: 6,
  sign_in_manual: 6,
  sign_in_check: 6,
  attention: 5,
  checking: 4,
  repair: 3,
  repair_manual: 3,
  recheck: 2,
  install: 1,
  install_manual: 1,
  turn_on: 0,
};

export function welcomeRows(entries: readonly ServerProviderEntry[]): WelcomeRow[] {
  const rank = (entry: ServerProviderEntry) => STEP_RANK[welcomeSetupStep(entry)];
  const rows: WelcomeRow[] = PRIMARY_DRIVERS.map((driver) => ({
    driver,
    entry: entries
      .filter((e) => e.driver === driver)
      .reduce<ServerProviderEntry | undefined>((best, e) => (!best || rank(e) > rank(best) ? e : best), undefined),
  }));
  const used = new Set(rows.map((row) => row.entry?.instanceId));
  return rows.concat(entries.filter((e) => e.probe.installed && !used.has(e.instanceId)).map((entry) => ({ driver: entry.driver, entry })));
}

/** Mirrors providers/view.ts: user-disabled placeholder rows emit installed:true without probing. */
function isInstallKnown(entry: ServerProviderEntry): boolean {
  return entry.probe.status !== "disabled" || (!entry.probe.installed && entry.probe.cli === "missing");
}

function needsInstall(entry: ServerProviderEntry): boolean {
  const step = welcomeSetupStep(entry);
  return step === "install" || step === "install_manual";
}

function normalizeVersion(raw: string | null | undefined): string | null {
  const trimmed = raw?.trim().replace(/^v/i, "") ?? "";
  return trimmed.length > 0 ? trimmed : null;
}

export function welcomeDetectionBadge(entry: ServerProviderEntry | undefined, available: boolean): WelcomeDetectionBadge {
  if (!available) return { kind: "checking", version: null };
  if (!entry) return { kind: "unknown", version: null };
  if (isInstallKnown(entry) && installProven(entry) && entry.probe.cli !== "missing") {
    return { kind: "installed", version: normalizeVersion(entry.probe.version) };
  }
  if (needsInstall(entry)) {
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
      if (row.entry && isWelcomeReady(row.entry)) connectedCount += 1;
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
  if (inst.phase === "failed" && !entry.probe.installed && needsInstall(entry)) {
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
