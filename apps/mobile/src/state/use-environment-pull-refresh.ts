import type { EnvironmentCheckOutcome } from "@goat2/client-runtime/state/connections";
import type { EnvironmentId } from "@goat2/contracts";
import { useEffect, useLayoutEffect, useState, useSyncExternalStore } from "react";
import { loadHaptics } from "../native/lazyNativeModules";

import { createPullRefreshController, type PullRefreshOutcome } from "./pullRefreshController";

export type { PullRefreshOutcome } from "./pullRefreshController";

export type PullRefreshRun = (signal: AbortSignal) => Promise<PullRefreshOutcome>;

/** What a scroll view needs for its refresh control. */
export interface PullRefreshBinding {
  readonly refreshing: boolean;
  readonly onRefresh: () => void;
}

export type ThreadCatchUpResult = "synchronized" | "unconfirmed" | "failed" | "unavailable" | "timeout";

/** The connection and thread calls a pull makes; tests stand in their own. */
export interface PullRefreshDeps {
  readonly viewedId: () => EnvironmentId | null;
  /** Machines in active demand (home and the focused one); null when every machine is. */
  readonly demandIds: () => Promise<ReadonlySet<EnvironmentId> | null>;
  /** Aborting the signal stops the check (probe and wait) at once. */
  readonly checkNow: (
    environmentId: EnvironmentId,
    signal: AbortSignal,
  ) => Promise<EnvironmentCheckOutcome>;
  readonly catchUp: (
    environmentId: EnvironmentId,
    threadId: string,
    options: { readonly signal: AbortSignal },
  ) => Promise<ThreadCatchUpResult>;
}

/** One light tap when a pull starts. Lazy-loaded so jsdom tests and unsupported devices never throw. */
export function triggerPullRefreshHaptic(): void {
  void loadHaptics()
    .then((Haptics) => Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light))
    .catch(() => {});
}

// Worst first: one machine that failed makes the pull a failure even if another answered.
const CHECK_RANK: ReadonlyArray<EnvironmentCheckOutcome> = [
  "failed",
  "timeout",
  "reconnected",
  "live",
  "skipped",
];

export function combineCheckOutcomes(
  outcomes: ReadonlyArray<EnvironmentCheckOutcome>,
): PullRefreshOutcome {
  for (const outcome of CHECK_RANK) {
    if (outcomes.includes(outcome)) return outcome;
  }
  return "unavailable";
}

/**
 * Home: check the machines the phone keeps connected (the viewed one and the entry host).
 * Sleeping machines are outside demand and answer "skipped"; their rows keep their own status.
 */
export async function runHomePullRefresh(
  deps: PullRefreshDeps,
  signal: AbortSignal,
): Promise<PullRefreshOutcome> {
  const ids = new Set<EnvironmentId>();
  const viewed = deps.viewedId();
  if (viewed !== null) ids.add(viewed);
  const demand = await deps.demandIds().catch(() => null);
  for (const id of demand ?? []) ids.add(id);
  if (ids.size === 0) return "unavailable";
  if (signal.aborted) return "timeout";
  const outcomes = await Promise.all(
    [...ids].map((id) => deps.checkNow(id, signal).catch((): EnvironmentCheckOutcome => "failed")),
  );
  return combineCheckOutcomes(outcomes);
}

/**
 * A chat: check its machine, then, only when a session answered, ask the open thread to catch
 * up. Only "synchronized" proves the messages caught up; anything else is not a success.
 */
export async function runThreadPullRefresh(
  deps: PullRefreshDeps,
  environmentId: EnvironmentId,
  threadId: string,
  signal: AbortSignal,
): Promise<PullRefreshOutcome> {
  const check = await deps
    .checkNow(environmentId, signal)
    .catch((): EnvironmentCheckOutcome => "failed");
  if (check !== "live" && check !== "reconnected") return check;
  if (signal.aborted) return "timeout";
  return deps
    .catchUp(environmentId, threadId, { signal })
    .catch((): ThreadCatchUpResult => "failed");
}

// Loaded on the first pull, so screens and their tests do not load the connection runtime for it.
const loadDeps = () =>
  import("./environment-pull-refresh-deps").then((module) => module.pullRefreshDeps);

const runHome: PullRefreshRun = async (signal) => runHomePullRefresh(await loadDeps(), signal);

/** One controller per screen, running whichever run the screen rendered last. */
function createScreenPullRefresh() {
  let latest: PullRefreshRun | null = null;
  const controller = createPullRefreshController({
    run: (signal) => latest?.(signal) ?? Promise.resolve("unavailable"),
    onStart: triggerPullRefreshHaptic,
  });
  return {
    controller,
    setRun: (run: PullRefreshRun | null) => {
      latest = run;
    },
  };
}

/** A refresh control binding for a run; null while there is nothing to refresh. */
export function usePullRefresh(run: PullRefreshRun | null): PullRefreshBinding | null {
  const [screen] = useState(createScreenPullRefresh);
  const { controller, setRun } = screen;
  useLayoutEffect(() => setRun(run), [setRun, run]);
  // Leaving the screen cancels the check; a remount pulls afresh with the same controller.
  useEffect(() => () => controller.dispose(), [controller]);
  const state = useSyncExternalStore(controller.subscribe, controller.getState, controller.getState);
  if (run === null) return null;
  return { refreshing: state.refreshing, onRefresh: controller.pull };
}

export function useHomePullRefresh(): PullRefreshBinding | null {
  return usePullRefresh(runHome);
}

export function useThreadPullRefresh(
  environmentId: EnvironmentId | null,
  threadId: string | null,
): PullRefreshBinding | null {
  return usePullRefresh(
    environmentId === null || threadId === null
      ? null
      : async (signal) =>
          runThreadPullRefresh(await loadDeps(), environmentId, threadId, signal),
  );
}

