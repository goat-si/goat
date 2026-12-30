// Each warm guest holds a renderer and GPU surfaces. Protected, unknown and new tabs take
// slots first. The desktop also blocks sleep during active automation. A later agent step
// wakes a sleeping tab with its saved display state and redacted poster.
export const DEFAULT_BROWSER_WARM_SOFT_CAP = 3;
/** A known-idle, unprotected background tab hibernates this long after its last activity. */
export const DEFAULT_BROWSER_IDLE_TTL_MS = 90_000;
export const BROWSER_REQUEST_GRACE_MS = 60_000;

/** How hard this machine's memory is pressed, from its host status (hostLoad.ts reads the same reasons for the fleet) and the desktop watchdog. */
export type BrowserMemoryTone = "elevated" | "critical" | null;

export interface BrowserWarmLimits {
  readonly softCap: number;
  readonly idleTtlMs: number;
}

// Pressure reduces idle capacity only. Even at critical pressure, keep protected tabs,
// tabs of unknown readiness and tabs within the request grace period.
export function browserWarmLimits(memory: BrowserMemoryTone): BrowserWarmLimits {
  if (memory === "critical") return { softCap: 0, idleTtlMs: 20_000 };
  if (memory === "elevated") return { softCap: 1, idleTtlMs: 45_000 };
  return { softCap: DEFAULT_BROWSER_WARM_SOFT_CAP, idleTtlMs: DEFAULT_BROWSER_IDLE_TTL_MS };
}

/** The worst memory level among the host status pressure reasons; "warning" is the disk feed's name for elevated. */
export function localMemoryTone(
  status: { readonly pressure?: { readonly reasons?: ReadonlyArray<{ readonly signal: string; readonly level: string }> } | null } | null,
): BrowserMemoryTone {
  let tone: BrowserMemoryTone = null;
  for (const reason of status?.pressure?.reasons ?? []) {
    if (reason.signal !== "memory") continue;
    if (reason.level === "critical") return "critical";
    if (reason.level === "elevated" || reason.level === "warning") tone = "elevated";
  }
  return tone;
}

/** The level in a desktop "memory:watchdog" event or watchdog status; undefined when it carries none. */
export function watchdogMemoryTone(payload: unknown): BrowserMemoryTone | undefined {
  switch ((payload as { readonly severity?: unknown } | null | undefined)?.severity) {
    case "critical": return "critical";
    case "warning": return "elevated";
    case "normal": return null;
    default: return undefined;
  }
}

export function worstMemoryTone(a: BrowserMemoryTone, b: BrowserMemoryTone): BrowserMemoryTone {
  return a === "critical" || b === "critical" ? "critical" : (a ?? b);
}

export interface BrowserWarmCandidate {
  readonly runtimeTabId: string;
  readonly requestVersion: number;
  readonly requestedAt: number;
  readonly lastActivityAt: number;
  readonly readiness: "unknown" | "knownIdle";
  readonly protected: boolean;
}

/** Selects guests to retain; the caller must establish readiness from current signals. */
export function selectWarmBrowserTabIds(input: {
  readonly now: number;
  readonly candidates: readonly BrowserWarmCandidate[];
  readonly softCap?: number;
  readonly idleTtlMs?: number;
}): Set<string> {
  const kept = new Set<string>();
  const eligible: BrowserWarmCandidate[] = [];
  for (const candidate of input.candidates) {
    if (
      candidate.protected || candidate.readiness !== "knownIdle" ||
      !Number.isFinite(candidate.requestedAt) || !Number.isFinite(candidate.lastActivityAt) ||
      input.now - candidate.requestedAt < BROWSER_REQUEST_GRACE_MS
    ) {
      kept.add(candidate.runtimeTabId);
    } else if (input.now - candidate.lastActivityAt < (input.idleTtlMs ?? DEFAULT_BROWSER_IDLE_TTL_MS)) {
      eligible.push(candidate);
    }
  }
  eligible.sort((a, b) => b.lastActivityAt - a.lastActivityAt || a.runtimeTabId.localeCompare(b.runtimeTabId));
  const available = Math.max(0, (input.softCap ?? DEFAULT_BROWSER_WARM_SOFT_CAP) - kept.size);
  for (const candidate of eligible.slice(0, available)) kept.add(candidate.runtimeTabId);
  return kept;
}
