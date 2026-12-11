import type { EnvironmentId, UsageSummary } from "@goat2/contracts";

export const GOAT2_SNAPSHOT_PRICING_SOURCE = "goat2:thread-snapshots";

const GOAT2_PEN_CONNECTION_TAG = "Goat2PenConnectionTarget";

export function isGoat2SnapshotSummary(
  environments: ReadonlyArray<{ readonly summary: UsageSummary | null }>,
): boolean {
  let hasSummary = false;
  for (const environment of environments) {
    if (environment.summary === null) continue;
    hasSummary = true;
    if (environment.summary.pricing.source !== GOAT2_SNAPSHOT_PRICING_SOURCE) {
      return false;
    }
  }
  return hasSummary;
}

export function isGoat2PendingEnvironments(
  environments: ReadonlyArray<{
    readonly environmentId: EnvironmentId;
    readonly summary: UsageSummary | null;
  }>,
  presentations: ReadonlyMap<
    EnvironmentId,
    { readonly entry: { readonly target: { readonly _tag: string } } }
  >,
): boolean {
  if (environments.length === 0) return false;
  for (const environment of environments) {
    if (environment.summary !== null) return false;
    const presentation = presentations.get(environment.environmentId);
    if (presentation?.entry.target._tag !== GOAT2_PEN_CONNECTION_TAG) {
      return false;
    }
  }
  return true;
}
