import { useAtomValue } from "@effect/atom-react";
import type { EnvironmentThreadShell } from "@goat/client-runtime/state/shell";
import type { EnvironmentId, ScopedThreadRef } from "@goat/contracts";
import { Atom } from "effect/reactivity";

import * as ThreadsState from "../../state/threads";
import { useWorkspaceState } from "../../state/workspace";
import {
  buildFleetMachineSummaries,
  type FleetActivityInput,
  type FleetEnvironmentInput,
  type FleetMachineSummary,
  type FleetThreadActivityLike,
} from "./fleetModel";

interface InboxSummaryLike {
  readonly count?: number;
  readonly refs?: ReadonlyArray<ScopedThreadRef>;
}

const EMPTY_INBOX_SUMMARY_ATOM = Atom.make<InboxSummaryLike>({ count: 0, refs: [] }).pipe(
  Atom.withLabel("mobile-fleet:empty-inbox-summary"),
);

const EMPTY_THREAD_SHELLS_ATOM = Atom.make<ReadonlyArray<EnvironmentThreadShell>>([]).pipe(
  Atom.withLabel("mobile-fleet:empty-thread-shells"),
);

function resolveSummaryAtom(): Atom.Atom<InboxSummaryLike> {
  try {
    return (
      (ThreadsState.decisionInbox?.summaryAtom as Atom.Atom<InboxSummaryLike> | undefined) ??
      EMPTY_INBOX_SUMMARY_ATOM
    );
  } catch {
    return EMPTY_INBOX_SUMMARY_ATOM;
  }
}

function resolveThreadShellsAtom(): Atom.Atom<ReadonlyArray<EnvironmentThreadShell>> {
  try {
    return ThreadsState.environmentThreadShells?.threadShellsAtom ?? EMPTY_THREAD_SHELLS_ATOM;
  } catch {
    return EMPTY_THREAD_SHELLS_ATOM;
  }
}

/**
 * Reads live waiting refs from `decisionInbox.summaryAtom` (lightweight, never opens thread
 * detail subscriptions) and live thread shells from `environmentThreadShells.threadShellsAtom`
 * so every Fleet Switcher surface computes real `waitingCount` and `runningCount`.
 */
export function useFleetActivitySource(): {
  readonly inboxRefs: ReadonlyArray<ScopedThreadRef>;
  readonly threads: ReadonlyArray<EnvironmentThreadShell>;
} {
  const summaryAtom = resolveSummaryAtom();
  const threadShellsAtom = resolveThreadShellsAtom();

  const summary = useAtomValue(summaryAtom) as InboxSummaryLike | null | undefined;
  const rawThreads = useAtomValue(threadShellsAtom) as
    | ReadonlyArray<EnvironmentThreadShell>
    | null
    | undefined;

  return {
    inboxRefs: Array.isArray(summary?.refs) ? summary.refs : [],
    threads: Array.isArray(rawThreads) ? rawThreads : [],
  };
}

export interface UseFleetMachinesOptions {
  /** Override the environment list (defaults to `useWorkspaceState().environments`). */
  readonly environments?: ReadonlyArray<FleetEnvironmentInput>;
  /** Additional waiting refs (e.g. from Inbox's live queue or BotsTab's live items). */
  readonly extraInboxRefs?: ReadonlyArray<{
    readonly environmentId: EnvironmentId;
    readonly threadId: string;
  }>;
  /** Additional thread shells (e.g. from steady navigation shells). */
  readonly extraThreads?: ReadonlyArray<FleetThreadActivityLike>;
  /** Environments known to be unreachable in the current screen (forced to `"offline"`). */
  readonly offlineEnvironmentIds?: ReadonlySet<string>;
}

/**
 * Reusable Fleet Machine summary hook computing real `waitingCount` and `runningCount`
 * from `decisionInbox` + `environmentThreadShells.threadShellsAtom` across all machines.
 */
export function useFleetMachines(
  options?: UseFleetMachinesOptions,
): ReadonlyArray<FleetMachineSummary> {
  const workspace = useWorkspaceState();
  const source = useFleetActivitySource();

  const environments: ReadonlyArray<FleetEnvironmentInput> =
    options?.environments ??
    workspace.environments.map((env) => ({
      environmentId: env.environmentId,
      label: env.environmentLabel,
      connectionState: env.connectionState,
      isEnabled: env.isEnabled,
      displayUrl: env.displayUrl,
    }));

  const activity: FleetActivityInput = {
    inboxRefs: options?.extraInboxRefs
      ? [...source.inboxRefs, ...options.extraInboxRefs]
      : source.inboxRefs,
    threads: options?.extraThreads
      ? [...source.threads, ...options.extraThreads]
      : source.threads,
    offlineEnvironmentIds: options?.offlineEnvironmentIds,
  };

  return buildFleetMachineSummaries(environments, activity);
}
