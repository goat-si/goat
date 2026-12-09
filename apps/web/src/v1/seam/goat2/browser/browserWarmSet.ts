/**
 * Warm guests kept in total: always-kept tabs (protected, agent, unknown, new) take slots first, idle tabs fill the rest.
 * Each warm guest holds a renderer process and its GPU surfaces; a hibernated tab keeps its URL, scroll, zoom, mute,
 * color scheme and a redacted poster (browserTabPosters.ts), so three warm idle tabs cost little continuity.
 */
export const DEFAULT_BROWSER_WARM_SOFT_CAP = 3;
/** A known-idle, unprotected background tab hibernates this long after its last activity. */
export const DEFAULT_BROWSER_IDLE_TTL_MS = 90_000;
export const BROWSER_REQUEST_GRACE_MS = 60_000;

export interface BrowserWarmCandidate {
  readonly runtimeTabId: string;
  readonly requestVersion: number;
  readonly requestedAt: number;
  readonly lastActivityAt: number;
  readonly readiness: "unknown" | "knownIdle";
  readonly agentOwned: boolean;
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
      candidate.agentOwned || candidate.protected || candidate.readiness !== "knownIdle" ||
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
