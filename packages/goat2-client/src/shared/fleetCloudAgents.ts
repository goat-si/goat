import { scopeThreadRef, type ScopedThreadRefOf } from "./scopedRefs.ts";

/**
 * Fleet's cloud agents: runs on Claude Cloud, Cursor Cloud and Devin Cloud, grouped under one
 * node per provider. This is a separate kind from Fleet's "cloud" machines, which are Boat
 * sandboxes GOAT reaches over SSH. Each run names the environment that holds its login (the
 * holder that launched or follows it) and who launched it.
 *
 * The environment and thread id types stay generic, so a caller with branded ids gets branded refs back.
 */

export type CloudAgentProvider = "claudeCloud" | "cursorCloud" | "devinCloud";

/** A cloud run as a host lists it (CloudRunSummary in packages/v1/contracts/src/cloudAgents.ts). */
export interface CloudRunSummary<T extends string = string> {
  readonly threadId: T;
  readonly provider: CloudAgentProvider;
  readonly title: string;
  readonly status: "submitting" | "running" | "succeeded" | "failed" | "cancelled" | "unknown";
  readonly tracking: "live" | "polled" | "link-only";
  readonly url?: string | undefined;
  readonly repository: string;
  readonly branch?: string | undefined;
  /** Registered runs: who launched them outside GOAT. Absent for runs GOAT launched. */
  readonly launchedBy?: string | undefined;
  readonly updatedAt: string;
}

export type FleetCloudRunState = "running" | "finished" | "link-only";

export interface FleetCloudRun<E extends string = string, T extends string = string> {
  readonly key: string;
  readonly ref: ScopedThreadRefOf<E, T>;
  readonly provider: CloudAgentProvider;
  readonly title: string;
  readonly state: FleetCloudRunState;
  readonly status: CloudRunSummary["status"];
  readonly url: string | null;
  readonly repository: string;
  readonly branch: string | null;
  /** The environment that launched or follows the run, by its connection label. */
  readonly holder: string;
  /** "GOAT" for runs GOAT launched; otherwise the outside agent that registered it. */
  readonly launchedBy: string;
  readonly updatedAt: string;
}

export interface FleetCloudAgentGroup<E extends string = string, T extends string = string> {
  readonly kind: "cloud-agent";
  readonly provider: CloudAgentProvider;
  readonly label: string;
  readonly running: number;
  readonly runs: ReadonlyArray<FleetCloudRun<E, T>>;
}

export interface FleetCloudRunSource<E extends string = string, T extends string = string> {
  readonly environmentId: E;
  readonly label: string;
  readonly runs: ReadonlyArray<CloudRunSummary<T>>;
}

const LABELS: Record<CloudAgentProvider, string> = {
  claudeCloud: "Claude Cloud",
  cursorCloud: "Cursor Cloud",
  devinCloud: "Devin Cloud",
};
const ORDER: ReadonlyArray<CloudAgentProvider> = ["claudeCloud", "cursorCloud", "devinCloud"];

/** How long Fleet keeps a run after it last changed, unless it is still running. */
const FLEET_CLOUD_RUN_RECENT_MS = 15 * 60_000;

const shownUntil = (run: Pick<FleetCloudRun, "updatedAt">) =>
  Date.parse(run.updatedAt) + FLEET_CLOUD_RUN_RECENT_MS;

function stateOf(run: CloudRunSummary<string>): FleetCloudRunState {
  if (run.tracking === "link-only") return "link-only";
  return run.status === "running" || run.status === "submitting" ? "running" : "finished";
}

const shortRepository = (repository: string) => repository.replace(/^https:\/\/github\.com\//u, "");

/**
 * Running first, then most recently changed, so finished runs settle below live ones. A run that
 * is not running stays until 15 minutes after it last changed; a provider with none left is dropped.
 */
export function groupCloudAgentRuns<E extends string, T extends string>(
  sources: ReadonlyArray<FleetCloudRunSource<E, T>>,
  nowMs: number,
): ReadonlyArray<FleetCloudAgentGroup<E, T>> {
  const byProvider = new Map<CloudAgentProvider, FleetCloudRun<E, T>[]>();
  for (const source of sources) {
    for (const run of source.runs) {
      const state = stateOf(run);
      if (state !== "running" && !(nowMs < shownUntil(run))) continue;
      const list = byProvider.get(run.provider) ?? [];
      list.push({
        key: `${source.environmentId}:${run.threadId}`,
        ref: scopeThreadRef(source.environmentId, run.threadId),
        provider: run.provider,
        title: run.title,
        state,
        status: run.status,
        url: run.url ?? null,
        repository: shortRepository(run.repository),
        branch: run.branch ?? null,
        holder: source.label,
        launchedBy: run.launchedBy ?? "GOAT",
        updatedAt: run.updatedAt,
      });
      byProvider.set(run.provider, list);
    }
  }
  return ORDER.flatMap((provider) => {
    const runs = byProvider.get(provider);
    if (runs === undefined) return [];
    const sorted = [...runs].sort(
      (left, right) =>
        Number(right.state === "running") - Number(left.state === "running") ||
        right.updatedAt.localeCompare(left.updatedAt) ||
        left.key.localeCompare(right.key),
    );
    return [
      {
        kind: "cloud-agent" as const,
        provider,
        label: LABELS[provider],
        running: sorted.filter((run) => run.state === "running").length,
        runs: sorted,
      },
    ];
  });
}

/** When the next shown run that is not running leaves Fleet, or null when none will. */
export function nextCloudRunExpiry(
  groups: ReadonlyArray<FleetCloudAgentGroup<string, string>>,
): number | null {
  let next: number | null = null;
  for (const group of groups) {
    for (const run of group.runs) {
      if (run.state === "running") continue;
      const until = shownUntil(run);
      if (next === null || until < next) next = until;
    }
  }
  return next;
}
