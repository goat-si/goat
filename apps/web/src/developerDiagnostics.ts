// Pure diagnostics derivation and strict allowlist redaction for Settings › Developer (#6D).
// Built exclusively from safe scalars, enums, and aggregate counts — NEVER accepts or forwards
// prompts, messages, credentials, auth tokens, emails, file paths, or raw error messages.
import type { WebTranslationKey } from "./i18n/index.ts";
import { readSendTrace, type SendTraceEvent } from "./host/sendTrace.ts";
import { readTransportTrace, type TransportTraceEvent } from "./host/transportTrace.ts";

export type DeveloperConnectionStatus = "connected" | "connecting" | "disconnected" | "demo";
export type DeveloperTransportState = "open" | "connecting" | "closed";

export interface DeveloperBuildInfo {
  readonly commit: string;
  readonly branch: string;
  readonly builtAt: string;
  readonly dirty?: boolean | undefined;
}

export interface DeveloperStoreCounts {
  readonly threads: number;
  readonly activeRunningThreads: number;
  readonly needsYouThreads: number;
  readonly queuedThreads: number;
  readonly failedThreads: number;
  readonly bots: number;
  readonly projects: number;
  readonly projectsAvailable: boolean;
}

/** Minimal provider health projection: strictly non-sensitive driver + enum status fields. */
export interface DeveloperProviderHealthItem {
  readonly driver: string;
  readonly enabled: boolean;
  readonly installed: boolean;
  readonly probeStatus: "ready" | "warning" | "error" | "disabled";
  readonly authStatus: "authenticated" | "unauthenticated" | "unknown" | (string & {});
}

export interface DeveloperProviderDriverSummary {
  readonly driver: string;
  readonly total: number;
  readonly ready: number;
  readonly needsSignIn: number;
  readonly warning: number;
  readonly error: number;
  readonly disabled: number;
}

export interface DeveloperProviderTotals {
  readonly total: number;
  readonly enabled: number;
  readonly ready: number;
  readonly needsSignIn: number;
  readonly warning: number;
  readonly error: number;
  readonly disabled: number;
}

export interface DeveloperProviderSummary {
  readonly status: "loaded" | "loading" | "unavailable";
  readonly totals: DeveloperProviderTotals;
  readonly byDriver: ReadonlyArray<DeveloperProviderDriverSummary>;
}

export interface DeveloperDiagnosticsData {
  readonly transportState: DeveloperTransportState;
  readonly demoMode: boolean;
  readonly desktop: boolean;
  readonly everConnected: boolean;
  readonly disconnectCount: number;
  readonly outboxLength: number;
  readonly fromCache: boolean;
  readonly cardsCaughtUp: boolean;
  readonly build: DeveloperBuildInfo | null;
  readonly store: DeveloperStoreCounts;
  readonly providers: ReadonlyArray<DeveloperProviderHealthItem> | null;
  readonly providersUnavailable: boolean;
  /** This machine's Pen, on screen only (its detail can name file paths, so the copied snapshot leaves it out). */
  readonly pen?: { readonly program: string; readonly noteKey: WebTranslationKey | null; readonly detail: string | null } | null | undefined;
  readonly sessionUptimeMs?: number | undefined;
  readonly capturedAt?: string | undefined;
}

export interface RedactedDiagnosticSnapshot {
  readonly schemaVersion: 1;
  readonly redacted: true;
  readonly capturedAt: string;
  readonly runtime: {
    readonly surface: "desktop" | "web";
    readonly connectionStatus: DeveloperConnectionStatus;
    readonly transportState: DeveloperTransportState;
    readonly demoMode: boolean;
    readonly everConnected: boolean;
    readonly disconnectCount: number;
    readonly outboxLength: number;
    readonly fromCache: boolean;
    readonly cardsCaughtUp: boolean;
    readonly sessionUptimeMs: number | null;
  };
  readonly build: {
    readonly commit: string | null;
    readonly branch: string | null;
    readonly builtAt: string | null;
    readonly dirty: boolean | null;
  };
  readonly store: {
    readonly threads: number;
    readonly activeRunningThreads: number;
    readonly needsYouThreads: number;
    readonly queuedThreads: number;
    readonly failedThreads: number;
    readonly bots: number;
    readonly projects: number;
    readonly projectsAvailable: boolean;
  };
  readonly providers: DeveloperProviderSummary;
  readonly sendTrace: readonly SendTraceEvent[];
  readonly transportTrace: readonly TransportTraceEvent[];
  readonly telemetryScope: {
    readonly clientLive: true;
    readonly hostProcessTelemetry: "planned_p6_h";
    readonly liveTraceSpans: "planned_p6_h";
    readonly logTailStreaming: "planned_p6_h";
  };
}

const SAFE_COMMIT_RE = /^[0-9a-fA-F]{4,64}$/;
const SAFE_BRANCH_RE = /^[A-Za-z0-9][A-Za-z0-9._/-]{0,119}$/;
const SECRET_PREFIX_RE = /^(?:sk-|gh[pousr]_|xox[baprs]-|AKIA|ASIA|eyJ|AIza|ya29\.|Bearer\b)/i;
const SAFE_ISO_RE = /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:\d{2})$/;

/** Canonical GOAT provider driver allowlist (providerDriverMeta.ts + contracts). */
export const KNOWN_PROVIDER_DRIVERS: ReadonlySet<string> = new Set([
  "acpRegistry",
  "antigravity",
  "claudeAgent",
  "claudeCloud",
  "codex",
  "cursor",
  "cursorCloud",
  "devinCloud",
  "fx",
  "grok",
  "mhc",
  "muse",
  "omo",
  "opencode",
  "pi",
]);

function sanitizeCount(value: number): number {
  if (!Number.isFinite(value) || value < 0) return 0;
  return Math.floor(value);
}

function sanitizeCommit(value: unknown): string | null {
  if (typeof value !== "string") return null;
  const trimmed = value.trim();
  return SAFE_COMMIT_RE.test(trimmed) ? trimmed : null;
}

function sanitizeBranch(value: unknown): string | null {
  if (typeof value !== "string") return null;
  const trimmed = value.trim();
  if (!SAFE_BRANCH_RE.test(trimmed)) return null;
  if (
    trimmed.includes("@") ||
    trimmed.startsWith("/") ||
    trimmed.endsWith("/") ||
    trimmed.includes("//") ||
    trimmed.includes("..")
  ) {
    return null;
  }
  const segments = trimmed.split("/");
  if (segments.some((segment) => segment.length === 0 || SECRET_PREFIX_RE.test(segment))) {
    return null;
  }
  return trimmed;
}

function sanitizeIsoTimestamp(value: unknown): string | null {
  if (typeof value !== "string") return null;
  const trimmed = value.trim();
  return SAFE_ISO_RE.test(trimmed) ? trimmed : null;
}

export function sanitizeDriverId(value: unknown): string {
  if (typeof value !== "string") return "unknown";
  const trimmed = value.trim();
  return KNOWN_PROVIDER_DRIVERS.has(trimmed) ? trimmed : "unknown";
}

export function sanitizeTransportState(value: unknown): DeveloperTransportState {
  if (value === "open" || value === "connecting" || value === "closed") {
    return value;
  }
  return "closed";
}

export function resolveConnectionStatus(input: {
  readonly transportState: DeveloperTransportState;
  readonly demoMode: boolean;
}): DeveloperConnectionStatus {
  const transportState = sanitizeTransportState(input.transportState);
  if (transportState === "connecting") return "connecting";
  if (transportState === "closed") return "disconnected";
  return input.demoMode ? "demo" : "connected";
}

export type ProviderHealthBucket = "ready" | "needsSignIn" | "warning" | "error" | "disabled";

export function classifyProviderHealth(item: DeveloperProviderHealthItem): ProviderHealthBucket {
  if (!item.enabled || item.probeStatus === "disabled") return "disabled";
  if (item.probeStatus === "error" || !item.installed) return "error";
  if (item.authStatus === "unauthenticated") return "needsSignIn";
  if (item.probeStatus === "warning") return "warning";
  return "ready";
}

export function summarizeProvidersByDriver(
  entries: ReadonlyArray<DeveloperProviderHealthItem> | null,
  unavailable = false,
): DeveloperProviderSummary {
  const emptyTotals: DeveloperProviderTotals = {
    total: 0,
    enabled: 0,
    ready: 0,
    needsSignIn: 0,
    warning: 0,
    error: 0,
    disabled: 0,
  };
  if (unavailable) {
    return { status: "unavailable", totals: emptyTotals, byDriver: [] };
  }
  if (entries === null) {
    return { status: "loading", totals: emptyTotals, byDriver: [] };
  }

  const byDriverMap = new Map<
    string,
    {
      driver: string;
      total: number;
      ready: number;
      needsSignIn: number;
      warning: number;
      error: number;
      disabled: number;
    }
  >();

  let enabled = 0;
  let ready = 0;
  let needsSignIn = 0;
  let warning = 0;
  let error = 0;
  let disabled = 0;

  for (const item of entries) {
    const driver = sanitizeDriverId(item.driver);
    let bucket = byDriverMap.get(driver);
    if (!bucket) {
      bucket = {
        driver,
        total: 0,
        ready: 0,
        needsSignIn: 0,
        warning: 0,
        error: 0,
        disabled: 0,
      };
      byDriverMap.set(driver, bucket);
    }

    bucket.total += 1;
    const status = classifyProviderHealth(item);
    if (status !== "disabled") enabled += 1;
    switch (status) {
      case "ready":
        bucket.ready += 1;
        ready += 1;
        break;
      case "needsSignIn":
        bucket.needsSignIn += 1;
        needsSignIn += 1;
        break;
      case "warning":
        bucket.warning += 1;
        warning += 1;
        break;
      case "error":
        bucket.error += 1;
        error += 1;
        break;
      case "disabled":
        bucket.disabled += 1;
        disabled += 1;
        break;
    }
  }

  const byDriver = [...byDriverMap.values()].sort((a, b) => a.driver.localeCompare(b.driver));

  return {
    status: "loaded",
    totals: {
      total: entries.length,
      enabled,
      ready,
      needsSignIn,
      warning,
      error,
      disabled,
    },
    byDriver,
  };
}

export function buildRedactedDiagnosticSnapshot(
  data: DeveloperDiagnosticsData,
  nowIso: string = new Date().toISOString(),
): RedactedDiagnosticSnapshot {
  const transportState = sanitizeTransportState(data.transportState);
  const connectionStatus = resolveConnectionStatus({
    transportState,
    demoMode: data.demoMode,
  });
  const providers = summarizeProvidersByDriver(data.providers, data.providersUnavailable);

  return {
    schemaVersion: 1,
    redacted: true,
    capturedAt: sanitizeIsoTimestamp(data.capturedAt) ?? sanitizeIsoTimestamp(nowIso) ?? new Date(0).toISOString(),
    runtime: {
      surface: data.desktop ? "desktop" : "web",
      connectionStatus,
      transportState,
      demoMode: Boolean(data.demoMode),
      everConnected: Boolean(data.everConnected),
      disconnectCount: sanitizeCount(data.disconnectCount),
      outboxLength: sanitizeCount(data.outboxLength),
      fromCache: Boolean(data.fromCache),
      cardsCaughtUp: Boolean(data.cardsCaughtUp),
      sessionUptimeMs:
        typeof data.sessionUptimeMs === "number" && Number.isFinite(data.sessionUptimeMs) && data.sessionUptimeMs >= 0
          ? Math.round(data.sessionUptimeMs)
          : null,
    },
    build: {
      commit: sanitizeCommit(data.build?.commit),
      branch: sanitizeBranch(data.build?.branch),
      builtAt: sanitizeIsoTimestamp(data.build?.builtAt),
      dirty: typeof data.build?.dirty === "boolean" ? data.build.dirty : null,
    },
    store: {
      threads: sanitizeCount(data.store.threads),
      activeRunningThreads: sanitizeCount(data.store.activeRunningThreads),
      needsYouThreads: sanitizeCount(data.store.needsYouThreads),
      queuedThreads: sanitizeCount(data.store.queuedThreads),
      failedThreads: sanitizeCount(data.store.failedThreads),
      bots: sanitizeCount(data.store.bots),
      projects: sanitizeCount(data.store.projects),
      projectsAvailable: Boolean(data.store.projectsAvailable),
    },
    providers,
    sendTrace: readSendTrace(),
    transportTrace: readTransportTrace(),
    telemetryScope: {
      clientLive: true,
      hostProcessTelemetry: "planned_p6_h",
      liveTraceSpans: "planned_p6_h",
      logTailStreaming: "planned_p6_h",
    },
  };
}

export function serializeRedactedDiagnosticSnapshot(
  data: DeveloperDiagnosticsData,
  nowIso?: string,
): string {
  return JSON.stringify(buildRedactedDiagnosticSnapshot(data, nowIso), null, 2);
}

// ---------------------------------------------------------------------------------------------
// Diagnostic bundle (.zip) download: the host builds and redacts the bundle
// (`POST /diagnostics/problem-report.zip`, goat2-host-diagnostics problem_report_zip); the client
// sends only this fixed request and saves the bytes it gets back.

/** The fixed request Settings › Developer sends: host diagnostics only, no thread data. */
export const DIAGNOSTIC_BUNDLE_REQUEST = {
  category: "other",
  summary: "Diagnostic bundle exported from Settings > Developer",
  includeDiagnostics: true,
  includeThreadOutline: false,
  includeRedactedTranscript: false,
} as const;

export type DiagnosticBundleResult =
  | { readonly ok: true; readonly blob: Blob; readonly fileName: string }
  | { readonly ok: false; readonly reason: "unreachable" | "refused" | "not_zip"; readonly status?: number };

const SAFE_BUNDLE_FILE_NAME = /^[A-Za-z0-9._-]{1,128}\.zip$/;

/** The host's `attachment; filename="…"` when it is a plain `.zip` name, else a dated fallback. */
export function diagnosticBundleFileName(contentDisposition: string | null, now: Date = new Date()): string {
  const match = contentDisposition ? /filename="([^"]*)"/.exec(contentDisposition) : null;
  const name = match?.[1];
  if (name && SAFE_BUNDLE_FILE_NAME.test(name)) return name;
  const stamp = now.toISOString().slice(0, 19).replace(/[-:]/g, "").replace("T", "-");
  return `goat-diagnostics-${stamp}.zip`;
}

/** Asks the authenticated host for the redacted diagnostic bundle as a `.zip`. Never rejects. */
export async function fetchDiagnosticBundle(
  baseUrl: string,
  token: string,
  fetchImpl: typeof fetch,
): Promise<DiagnosticBundleResult> {
  const base = baseUrl.endsWith("/") ? baseUrl.slice(0, -1) : baseUrl;
  let res: Response;
  try {
    res = await fetchImpl(`${base}/diagnostics/problem-report.zip`, {
      method: "POST",
      headers: { Authorization: `Bearer ${token}`, "Content-Type": "application/json" },
      body: JSON.stringify(DIAGNOSTIC_BUNDLE_REQUEST),
    });
  } catch {
    return { ok: false, reason: "unreachable" };
  }
  if (!res.ok) return { ok: false, reason: "refused", status: res.status };
  if (!(res.headers.get("content-type") ?? "").startsWith("application/zip")) {
    return { ok: false, reason: "not_zip" };
  }
  let blob: Blob;
  try {
    blob = await res.blob();
  } catch {
    // The host went away after the headers: nothing was saved.
    return { ok: false, reason: "unreachable" };
  }
  return { ok: true, blob, fileName: diagnosticBundleFileName(res.headers.get("content-disposition")) };
}
