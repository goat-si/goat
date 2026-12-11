import type { EnvironmentId, ServerProvider } from "@goat2/contracts";
import { routedThroughOpenCodex, type LimitPresentations } from "@goat2/shared/usageLimits";

interface NormalizedWindow {
  readonly shapeKey: string;
  readonly resetSecond: number | null;
  readonly isRolling: boolean;
}

interface Candidate {
  readonly envId: EnvironmentId;
  readonly providerIndex: number;
  readonly driver: string;
  readonly route: "native" | "custom";
  readonly plan: string;
  readonly partitionKey: string;
  readonly windows: readonly NormalizedWindow[];
}

function parseResetSecond(resetsAt: string | undefined): number | null {
  if (typeof resetsAt !== "string" || resetsAt.trim().length === 0) return null;
  const ms = Date.parse(resetsAt);
  if (!Number.isFinite(ms) || ms <= 0) return null;
  return Math.floor(ms / 1000);
}

function fnv1aHex(signature: string): string {
  let hash = 0x811c9dc5;
  for (let i = 0; i < signature.length; i += 1) {
    hash ^= signature.charCodeAt(i);
    hash = Math.imul(hash, 0x01000193) >>> 0;
  }
  return hash.toString(16).padStart(8, "0");
}

function rollingToleranceSeconds(driver: string): number {
  return driver === "codex" ? 0 : 2;
}

function toCandidate(
  envId: EnvironmentId,
  providerIndex: number,
  provider: ServerProvider,
): Candidate | null {
  if (!provider.enabled || !provider.usageLimits) return null;
  if (routedThroughOpenCodex(provider.usageLimits)) return null;
  if (provider.auth.email?.trim() || provider.usageLimits.credentialFingerprint) return null;
  const windows: NormalizedWindow[] = [];
  let rollingCount = 0;
  for (const w of provider.usageLimits.windows) {
    const resetSecond = parseResetSecond(w.resetsAt);
    const used = Number.isFinite(w.usedPercent) ? w.usedPercent : 0;
    if (resetSecond === null && used <= 0) continue;
    const isRolling = resetSecond !== null && resetSecond % 60 !== 0;
    if (isRolling) rollingCount += 1;
    windows.push({
      shapeKey: [w.id, w.kind, w.windowDurationMins ?? "-"].join(":"),
      resetSecond,
      isRolling,
    });
  }
  if (rollingCount === 0) return null;
  windows.sort((a, b) => a.shapeKey.localeCompare(b.shapeKey));
  const route: "native" | "custom" = provider.auth.endpoint?.trim() ? "custom" : "native";
  const plan = provider.auth.label?.trim().toLowerCase() ?? "";
  return {
    envId,
    providerIndex,
    driver: provider.driver,
    route,
    plan,
    partitionKey: JSON.stringify([provider.driver, route, plan, windows.map((w) => w.shapeKey)]),
    windows,
  };
}

function canJoin(cluster: readonly Candidate[], next: Candidate, toleranceSec: number): boolean {
  for (let i = 0; i < next.windows.length; i += 1) {
    const nw = next.windows[i];
    if (!nw) return false;
    let minSec = nw.resetSecond;
    let maxSec = nw.resetSecond;
    for (const m of cluster) {
      const mw = m.windows[i];
      if (!mw) return false;
      if ((mw.resetSecond === null) !== (nw.resetSecond === null)) return false;
      if (mw.resetSecond !== null && nw.resetSecond !== null) {
        if ((!mw.isRolling || !nw.isRolling) && mw.resetSecond !== nw.resetSecond) return false;
        minSec = minSec === null ? mw.resetSecond : Math.min(minSec, mw.resetSecond);
        maxSec = maxSec === null ? mw.resetSecond : Math.max(maxSec, mw.resetSecond);
      }
    }
    if (minSec !== null && maxSec !== null && maxSec - minSec > toleranceSec) return false;
  }
  return true;
}

/**
 * Attaches client-only rolling-reset fingerprints to unattributed provider readings that share
 * identical rolling reset windows across 2+ environments (ToS-safe: uses only reported quota windows).
 * Enables `limitBoard()` on Mobile to fold duplicate Antigravity 0%-left unattributed cards into
 * one shared account row listing all environments, matching Web fleet quota deduplication.
 */
export function withInferredRollingAccountKeys(
  presentations: LimitPresentations,
): LimitPresentations {
  const byPartition = new Map<string, Candidate[]>();
  for (const [envId, presentation] of presentations) {
    const providers = presentation.serverConfig?.providers ?? [];
    for (let i = 0; i < providers.length; i += 1) {
      const provider = providers[i];
      if (!provider) continue;
      const candidate = toCandidate(envId, i, provider);
      if (!candidate) continue;
      const list = byPartition.get(candidate.partitionKey);
      if (list) list.push(candidate);
      else byPartition.set(candidate.partitionKey, [candidate]);
    }
  }

  const assigned = new Map<string, string>();
  for (const members of byPartition.values()) {
    if (members.length < 2) continue;
    const first = members[0];
    if (!first) continue;
    const toleranceSec = rollingToleranceSeconds(first.driver);
    members.sort((a, b) => {
      for (let i = 0; i < a.windows.length; i += 1) {
        const diff = (a.windows[i]?.resetSecond ?? -1) - (b.windows[i]?.resetSecond ?? -1);
        if (diff !== 0) return diff;
      }
      return String(a.envId).localeCompare(String(b.envId)) || a.providerIndex - b.providerIndex;
    });

    const clusters: Candidate[][] = [];
    for (const member of members) {
      let placed = false;
      for (const cluster of clusters) {
        if (canJoin(cluster, member, toleranceSec)) {
          cluster.push(member);
          placed = true;
          break;
        }
      }
      if (!placed) clusters.push([member]);
    }

    for (const cluster of clusters) {
      const envIds = new Set(cluster.map((m) => m.envId));
      if (envIds.size < 2 || envIds.size !== cluster.length) continue;
      const canonical = first.windows.map((win, idx) => {
        let minSec: number | null = null;
        for (const m of cluster) {
          const sec = m.windows[idx]?.resetSecond ?? null;
          if (sec !== null) minSec = minSec === null ? sec : Math.min(minSec, sec);
        }
        return `${win.shapeKey}:${minSec ?? "-"}`;
      });
      const fingerprint = `likely:${fnv1aHex(JSON.stringify([first.driver, first.route, first.plan, canonical]))}`;
      for (const m of cluster) {
        assigned.set(`${String(m.envId)}:${m.providerIndex}`, fingerprint);
      }
    }
  }

  if (assigned.size === 0) return presentations;

  const next = new Map(presentations);
  for (const [envId, presentation] of presentations) {
    const config = presentation.serverConfig;
    if (!config) continue;
    let changed = false;
    const providers = config.providers.map((provider, idx) => {
      const fingerprint = assigned.get(`${String(envId)}:${idx}`);
      if (!fingerprint || !provider.usageLimits) return provider;
      changed = true;
      return {
        ...provider,
        usageLimits: {
          ...provider.usageLimits,
          credentialFingerprint: fingerprint,
        },
      };
    });
    if (changed) {
      next.set(envId, {
        ...presentation,
        serverConfig: { ...config, providers },
      });
    }
  }
  return next;
}
