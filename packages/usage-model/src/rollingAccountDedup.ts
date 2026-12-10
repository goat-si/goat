// ToS-compliant, privacy-safe rolling-reset account grouping for unattributed quota readings.
// Operates strictly on the sanctioned provider quota windows each machine already reports
// (never reads auth files, tokens, or external identity stores).

export type QuotaRouteKind = "native" | "custom";

export interface RollingWindowSample {
  readonly id: string;
  readonly kind: string;
  readonly windowDurationMins?: number | null | undefined;
  readonly usedPercent: number;
  readonly resetsAt?: string | null | undefined;
}

export interface RollingAccountCandidate<TKey extends string = string> {
  readonly key: TKey;
  readonly driver: string;
  readonly route: QuotaRouteKind | null;
  /**
   * Plan label when known from a provider probe (lowercased, or "" when probe had no label),
   * or `null` when the feed does not carry a plan (e.g. `subscribe_fleet_usage`).
   */
  readonly plan: string | null;
  readonly machineIds: ReadonlyArray<string>;
  readonly windows: ReadonlyArray<RollingWindowSample>;
}

export interface RollingAccountGroup<TKey extends string = string> {
  readonly signatureId: string;
  readonly keys: ReadonlyArray<TKey>;
}

interface NormalizedWindow {
  readonly shapeKey: string;
  readonly resetSecond: number | null;
  readonly isRolling: boolean;
}

interface PreparedCandidate<TKey extends string> {
  readonly candidate: RollingAccountCandidate<TKey>;
  readonly driver: string;
  readonly route: QuotaRouteKind;
  readonly partitionKey: string;
  readonly windows: ReadonlyArray<NormalizedWindow>;
}

/**
 * Rolling reset jitter tolerance in seconds by driver.
 * Codex returns exact integer Unix epoch seconds from OpenAI's API (0s tolerance).
 * Other providers (such as Antigravity `agy -p /usage`) serialize RFC3339 timestamps that can
 * drift by ±1-2s across machines probing the same rolling window.
 */
function rollingToleranceSeconds(driver: string): number {
  return driver === "codex" ? 0 : 2;
}

/**
 * Parses an ISO reset timestamp into whole epoch seconds, treating missing, invalid,
 * or Unix-epoch (`<= 0`, e.g. `1970-01-01T00:00:00Z` for untouched windows) as `null`.
 */
function parseResetSecond(resetsAt: string | null | undefined): number | null {
  if (typeof resetsAt !== "string" || resetsAt.trim().length === 0) return null;
  const ms = Date.parse(resetsAt);
  if (!Number.isFinite(ms) || ms <= 0) return null;
  return Math.floor(ms / 1000);
}

/**
 * Normalizes a reading's windows for rolling-reset comparison:
 * - Untouched windows (`usedPercent <= 0` with no valid reset timestamp / epoch 0) are ignored
 *   so an unused 5-hour window (`100% left`, `resetsAt: null`) never prevents a `0% left` weekly
 *   window from matching across machines.
 * - Requires at least one off-the-minute rolling reset (`resetSecond % 60 !== 0`); calendar
 *   whole-minute resets alone never count as evidence of a shared account.
 */
function prepareCandidate<TKey extends string>(
  candidate: RollingAccountCandidate<TKey>,
): PreparedCandidate<TKey> | null {
  if (candidate.route === null) return null;
  const normalized: NormalizedWindow[] = [];
  let rollingCount = 0;
  for (const w of candidate.windows) {
    const resetSecond = parseResetSecond(w.resetsAt);
    const used = Number.isFinite(w.usedPercent) ? w.usedPercent : 0;
    if (resetSecond === null && used <= 0) {
      // Untouched window (e.g., 5-hour 100% left with null/epoch reset): ignore.
      continue;
    }
    const isRolling = resetSecond !== null && resetSecond % 60 !== 0;
    if (isRolling) rollingCount += 1;
    normalized.push({
      shapeKey: [w.id, w.kind, w.windowDurationMins ?? "-"].join(":"),
      resetSecond,
      isRolling,
    });
  }
  if (rollingCount === 0) return null;
  normalized.sort((a, b) => a.shapeKey.localeCompare(b.shapeKey));
  const partitionKey = JSON.stringify([
    candidate.driver,
    candidate.route,
    normalized.map((w) => w.shapeKey),
  ]);
  return {
    candidate,
    driver: candidate.driver,
    route: candidate.route,
    partitionKey,
    windows: normalized,
  };
}

function compareWindowTuples(
  a: ReadonlyArray<NormalizedWindow>,
  b: ReadonlyArray<NormalizedWindow>,
): number {
  for (let i = 0; i < a.length; i += 1) {
    const left = a[i]?.resetSecond ?? -1;
    const right = b[i]?.resetSecond ?? -1;
    if (left !== right) return left - right;
  }
  return 0;
}

/** Short stable 8-hex-digit FNV-1a id for an inferred card (reset times only, no identity). */
export function rollingSignatureId(signature: string): string {
  let hash = 0x811c9dc5;
  for (let i = 0; i < signature.length; i += 1) {
    hash ^= signature.charCodeAt(i);
    hash = Math.imul(hash, 0x01000193) >>> 0;
  }
  return hash.toString(16).padStart(8, "0");
}

function canJoinCluster<TKey extends string>(
  cluster: ReadonlyArray<PreparedCandidate<TKey>>,
  next: PreparedCandidate<TKey>,
  toleranceSec: number,
): boolean {
  const winCount = next.windows.length;
  for (let i = 0; i < winCount; i += 1) {
    const nextWin = next.windows[i];
    if (!nextWin) return false;
    let minSec: number | null = nextWin.resetSecond;
    let maxSec: number | null = nextWin.resetSecond;
    for (const member of cluster) {
      const mWin = member.windows[i];
      if (!mWin) return false;
      if ((mWin.resetSecond === null) !== (nextWin.resetSecond === null)) {
        return false;
      }
      if (mWin.resetSecond !== null && nextWin.resetSecond !== null) {
        if (!mWin.isRolling || !nextWin.isRolling) {
          // Calendar whole-minute resets must match to the exact second.
          if (mWin.resetSecond !== nextWin.resetSecond) return false;
        }
        minSec = minSec === null ? mWin.resetSecond : Math.min(minSec, mWin.resetSecond);
        maxSec = maxSec === null ? mWin.resetSecond : Math.max(maxSec, mWin.resetSecond);
      }
    }
    if (minSec !== null && maxSec !== null && maxSec - minSec > toleranceSec) {
      return false;
    }
  }
  // Never mix two distinct known plans (providers entries have string plans, including "" when
  // unlabeled; fleetUsage entries have plan === null and may match at most one known plan).
  let knownPlan: string | null = next.candidate.plan;
  for (const member of cluster) {
    const mp = member.candidate.plan;
    if (mp !== null) {
      if (knownPlan !== null && knownPlan !== mp) return false;
      knownPlan = mp;
    }
  }
  return true;
}

/**
 * Groups unattributed quota readings from 2+ distinct machines whose rolling reset timestamps
 * prove they belong to the same upstream account.
 *
 * - Preserves strict `(driver, route)` isolation (`native` never mixes with `custom`; `null` never merges).
 * - Preserves strict plan isolation whenever known plans differ.
 * - Ignores untouched windows (`usedPercent <= 0 && resetsAt == null`).
 * - Leaves any group containing two instances on the same machine unmerged.
 */
export function groupLikelySameAccounts<TKey extends string>(
  candidates: ReadonlyArray<RollingAccountCandidate<TKey>>,
): ReadonlyArray<RollingAccountGroup<TKey>> {
  const byPartition = new Map<string, PreparedCandidate<TKey>[]>();
  for (const candidate of candidates) {
    const prepared = prepareCandidate(candidate);
    if (prepared === null) continue;
    const list = byPartition.get(prepared.partitionKey);
    if (list) list.push(prepared);
    else byPartition.set(prepared.partitionKey, [prepared]);
  }

  const groups: RollingAccountGroup<TKey>[] = [];
  for (const members of byPartition.values()) {
    if (members.length < 2) continue;
    const first = members[0];
    if (!first) continue;
    const toleranceSec = rollingToleranceSeconds(first.driver);

    // Deterministic order independent of input machine order.
    members.sort(
      (a, b) =>
        compareWindowTuples(a.windows, b.windows) ||
        (a.candidate.plan ?? "").localeCompare(b.candidate.plan ?? "") ||
        a.candidate.key.localeCompare(b.candidate.key),
    );

    const clusters: PreparedCandidate<TKey>[][] = [];
    for (const member of members) {
      let placed = false;
      for (const cluster of clusters) {
        if (canJoinCluster(cluster, member, toleranceSec)) {
          cluster.push(member);
          placed = true;
          break;
        }
      }
      if (!placed) {
        clusters.push([member]);
      }
    }

    for (const cluster of clusters) {
      const allMachineIds = cluster.flatMap((m) => m.candidate.machineIds);
      const distinctMachines = new Set(allMachineIds);
      if (distinctMachines.size < 2 || distinctMachines.size !== allMachineIds.length) {
        continue;
      }
      const plan = cluster.find((m) => m.candidate.plan !== null)?.candidate.plan ?? "";
      const canonicalWindows = first.windows.map((win, idx) => {
        let minSec: number | null = null;
        for (const m of cluster) {
          const sec = m.windows[idx]?.resetSecond ?? null;
          if (sec !== null) {
            minSec = minSec === null ? sec : Math.min(minSec, sec);
          }
        }
        return `${win.shapeKey}:${minSec ?? "-"}`;
      });
      const signature = JSON.stringify([first.driver, first.route, plan, canonicalWindows]);
      groups.push({
        signatureId: rollingSignatureId(signature),
        keys: cluster.map((m) => m.candidate.key),
      });
    }
  }

  return groups;
}
