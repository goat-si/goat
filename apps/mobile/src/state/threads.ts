import { clearDeletedThreadDraft } from "./clearDeletedThreadDraft";
import { EnvironmentSupervisor } from "@goat/client-runtime/connection";
import { createDecisionInboxAtoms } from "@goat/client-runtime/state/decision-inbox";
import { createChildThreadApprovalsAtom } from "@goat/client-runtime/state/thread-requests";
import {
  createEnvironmentCommand,
  createRuntimeCommand,
} from "@goat/client-runtime/state/runtime";
import { useAtomValue } from "@effect/atom-react";
import { parseThreadKey, threadKey } from "@goat/client-runtime/state/entities";
import {
  createEnvironmentThreadDetailAtoms,
  createEnvironmentThreadShellAtoms,
  createEnvironmentThreadStateAtoms,
  EMPTY_ENVIRONMENT_THREAD_STATE,
  type EnvironmentThreadState,
  type LoadEarlierThreadHistoryInput,
  type ThreadHistoryLoadEarlierResult,
  createOlderSettledThreadAtoms,
  createThreadEnvironmentAtoms,
  createThreadFamilyAtoms,
} from "@goat/client-runtime/state/threads";
import type { EnvironmentId, ThreadId } from "@goat/contracts";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as SubscriptionRef from "effect/SubscriptionRef";
import { AsyncResult, Atom } from "effect/reactivity";

import { environmentCatalog } from "../connection/catalog";
import { hydrateCachedThreadTailPage } from "../connection/environment-cache-store";
import { connectionAtomRuntime } from "../connection/runtime";
import { channelEnvironment } from "./channels";
import {
  projectLaunchSubagentRows,
  type LaunchSubagentRow,
} from "../features/threads/threadListV2LaunchFold";
import { scopedThreadKey } from "../lib/scopedEntities";
import { mobileGoatBotHomeEnvironmentIdAtom } from "./goatBotHomeEnvironment";
import { environmentPresentations } from "./presentation";
import { serverEnvironment } from "./server";
import { appAtomRegistry } from "./atom-registry";
import {
  pendingThreadCreationOutcomesAtom,
  selectThreadCreationDetail,
} from "./pending-thread-creation";
import { environmentShell } from "./shell";
import {
  createScopedSteadyShellAtoms,
  focusedMachineIdAtom,
  MAX_LIVE_MACHINES,
  pinnedMachineIdsAtom,
  recentMachineIdsAtom,
  recordMachineFocus,
} from "./steadyShells";
import { threadOutboxManager } from "./thread-outbox";

export const threadFamilies = createThreadFamilyAtoms(
  connectionAtomRuntime,
  environmentShell.stateAtom,
);
export const olderSettledThreads = createOlderSettledThreadAtoms(
  connectionAtomRuntime,
  environmentShell.stateAtom,
);
const baseThreadEnvironment = createThreadEnvironmentAtoms(
  connectionAtomRuntime,
  threadFamilies.snapshotAtom,
  environmentShell.statusAtom,
);
const loadEarlierHistory = createEnvironmentCommand(connectionAtomRuntime, {
  label: baseThreadEnvironment.loadEarlierHistory.label,
  concurrency: {
    mode: "serial",
    key: ({
      environmentId,
      input,
    }: {
      readonly environmentId: EnvironmentId;
      readonly input: LoadEarlierThreadHistoryInput;
    }) => `history:${JSON.stringify([environmentId, input.threadId])}`,
  },
  execute: Effect.fn("MobileThreads.loadEarlierHistory")(function* (
    input: LoadEarlierThreadHistoryInput,
    registry,
    environmentId,
  ) {
    const supervisor = yield* EnvironmentSupervisor.EnvironmentSupervisor;
    if (supervisor.target._tag === "Goat2PenConnectionTarget") {
      const session = yield* SubscriptionRef.get(supervisor.session);
      if (Option.isNone(session)) {
        return {
          _tag: "error",
          message: "Environment is not connected.",
        } satisfies ThreadHistoryLoadEarlierResult;
      }
      const loadMethod = (
        session.value.client as unknown as Record<
          string,
          ((payload: unknown) => Effect.Effect<ThreadHistoryLoadEarlierResult, unknown>) | undefined
        >
      )["goat2.loadEarlierThreadHistory"];
      if (typeof loadMethod !== "function") {
        return {
          _tag: "error",
          message: "Earlier history loading is unavailable on this connection.",
        } satisfies ThreadHistoryLoadEarlierResult;
      }
      return yield* loadMethod({
        threadId: input.threadId,
        ...(input.throughEntryId !== undefined ? { throughEntryId: input.throughEntryId } : {}),
      }).pipe(
        Effect.catch((error) =>
          Effect.succeed({
            _tag: "error",
            message: error instanceof Error ? error.message : String(error),
          } satisfies ThreadHistoryLoadEarlierResult),
        ),
      );
    }
    const result = yield* Effect.promise(() =>
      baseThreadEnvironment.loadEarlierHistory.run(registry, { environmentId, input }),
    );
    if (result._tag === "Success") {
      return result.value;
    }
    return yield* Effect.failCause(result.cause);
  }),
});
export const threadEnvironment = {
  ...baseThreadEnvironment,
  loadEarlierHistory,
};
export const environmentThreads = createEnvironmentThreadStateAtoms(
  connectionAtomRuntime,
  (environmentId, threadId) => clearDeletedThreadDraft(scopedThreadKey(environmentId, threadId)),
);

const EMPTY_THREAD_STATE_RESULT = AsyncResult.success(EMPTY_ENVIRONMENT_THREAD_STATE);
// A thread whose creation is still queued or failed loads as not found, and that miss parks
// its stream as deleted, so every detail read waits until creation is delivered.
const awaitingCreationFamily = Atom.family((key: string) => {
  const ref = parseThreadKey(key);
  const outboxKey = scopedThreadKey(ref.environmentId, ref.threadId);
  return Atom.make(
    (get) =>
      selectThreadCreationDetail({
        threadRef: ref,
        threadKey: outboxKey,
        queuedMessagesByThreadKey: get(threadOutboxManager.queuedMessagesByThreadKeyAtom),
        outcomes: get(pendingThreadCreationOutcomesAtom),
      }).detailRef === null,
  ).pipe(Atom.setIdleTTL(0), Atom.withLabel(`mobile-thread-awaiting-creation:${key}`));
});
const createdThreadStateFamily = Atom.family((key: string) => {
  const ref = parseThreadKey(key);
  return Atom.make((get) =>
    get(awaitingCreationFamily(key))
      ? EMPTY_THREAD_STATE_RESULT
      : get(environmentThreads.stateAtom(ref.environmentId, ref.threadId)),
  ).pipe(Atom.setIdleTTL(0), Atom.withLabel(`mobile-created-thread-state:${key}`));
});
function createdThreadStateAtom(environmentId: EnvironmentId, threadId: ThreadId) {
  return createdThreadStateFamily(threadKey({ environmentId, threadId }));
}

export const environmentThreadDetails = createEnvironmentThreadDetailAtoms(createdThreadStateAtom);
export const environmentThreadShells = createEnvironmentThreadShellAtoms({
  catalogValueAtom: environmentCatalog.catalogValueAtom,
  snapshotAtom: threadEnvironment.snapshotAtom,
  goatBotListedWork: channelEnvironment.listedBotWork,
  goatBotHomeWork: channelEnvironment.homeCurrentOpenableWorkByEnvironment,
  goatBotHomeEnvironmentId: mobileGoatBotHomeEnvironmentIdAtom,
});
const steadyShells = createScopedSteadyShellAtoms({
  catalogValueAtom: environmentCatalog.catalogValueAtom,
  focusedIdAtom: focusedMachineIdAtom,
  pinnedIdsAtom: pinnedMachineIdsAtom,
  recentIdsAtom: recentMachineIdsAtom,
  snapshotAtom: threadEnvironment.snapshotAtom,
  shellStateAtom: environmentShell.stateValueAtom,
  rowActionsAtom: threadEnvironment.rowActionsAtom,
  connectionStateAtom: environmentCatalog.stateAtom,
  maxLiveMachines: MAX_LIVE_MACHINES,
});
/**
 * Live connection/focus window capped at MAX_LIVE_MACHINES = 3 (1 focused + <= 2 pinned/recent).
 * Used strictly for live connection/focus scoping rather than truncating displayed threads.
 */
export const steadyLiveMachineIdsAtom = steadyShells.liveMachineIdsAtom;
export const steadyShellsHoldingAtom = steadyShells.holdingAtom;
/**
 * The threads that lists arrange across ALL enabled environments so cached threads from
 * machines 4..30 stay visible in Home, BotsTab, and Machine Pill filtering while live
 * anti-flicker steady-shell tracking stays scoped to MAX_LIVE_MACHINES.
 */
export const steadyNavigationThreadShellsAtom = createEnvironmentThreadShellAtoms({
  catalogValueAtom: environmentCatalog.catalogValueAtom,
  snapshotAtom: steadyShells.snapshotAtom,
}).navigationThreadShellsAtom;

/**
 * Loads a bounded L2 SQLite tail page (default LIMIT 50) of cached thread detail snapshots
 * for fast lazy cache hydration.
 */
export const loadCachedThreadTailPage = createRuntimeCommand(connectionAtomRuntime, {
  label: "mobile:threads:load-cached-tail-page",
  execute: hydrateCachedThreadTailPage,
});
export const childThreadApprovalsAtom = createChildThreadApprovalsAtom({
  childThreadInputsAtom: environmentThreadShells.childThreadInputsAtom,
  pendingRequestsAtom: environmentThreadDetails.pendingRequestsAtom,
});

let previousLaunchSubagentRows: ReadonlyArray<LaunchSubagentRow> = [];
/** Subagents, for folding work they launched under the row that owns them. */
export const launchSubagentRowsAtom = Atom.make((get) => {
  previousLaunchSubagentRows = projectLaunchSubagentRows(
    previousLaunchSubagentRows,
    get(environmentThreadShells.threadShellsAtom),
  );
  return previousLaunchSubagentRows;
}).pipe(Atom.withLabel("mobile-launch-subagent-rows"));

export const decisionInbox = createDecisionInboxAtoms({
  catalogValueAtom: environmentCatalog.catalogValueAtom,
  threadShellsAtom: environmentThreadShells.threadShellsAtom,
  presentationAtom: environmentPresentations.presentationAtom,
  details: environmentThreadDetails,
  feedAtom: serverEnvironment.decisionFeed,
});
// Long enough for the opened screen to subscribe; its subscription keeps the thread after this.
const OPENING_THREAD_HOLD_MS = 3_000;

/**
 * Starts loading a thread being opened before its screen renders and subscribes, which
 * otherwise waits for navigation to commit.
 */
export function startOpeningEnvironmentThread(environmentId: EnvironmentId, threadId: ThreadId) {
  recordMachineFocus(appAtomRegistry, environmentId);
  // A thread whose creation is still queued would load as not found and stay deleted;
  // the opened screen loads it once creation is delivered.
  const { detailRef } = selectThreadCreationDetail({
    threadRef: { environmentId, threadId },
    threadKey: scopedThreadKey(environmentId, threadId),
    queuedMessagesByThreadKey: appAtomRegistry.get(
      threadOutboxManager.queuedMessagesByThreadKeyAtom,
    ),
    outcomes: appAtomRegistry.get(pendingThreadCreationOutcomesAtom),
  });
  if (detailRef === null) return;
  const release = appAtomRegistry.mount(
    environmentThreads.stateAtom(detailRef.environmentId, detailRef.threadId),
  );
  setTimeout(release, OPENING_THREAD_HOLD_MS);
}

const EMPTY_THREAD_STATE_ATOM = Atom.make(AsyncResult.success(EMPTY_ENVIRONMENT_THREAD_STATE)).pipe(
  Atom.withLabel("mobile-environment-thread:empty"),
);

export function useEnvironmentThread(
  environmentId: EnvironmentId | null,
  threadId: ThreadId | null,
): EnvironmentThreadState {
  const result = useAtomValue(
    environmentId !== null && threadId !== null
      ? createdThreadStateAtom(environmentId, threadId)
      : EMPTY_THREAD_STATE_ATOM,
  );
  const state = Option.getOrElse(
    AsyncResult.value(result),
    () => EMPTY_ENVIRONMENT_THREAD_STATE,
  ) as EnvironmentThreadState;
  return state;
}

/** Whether this app is live on that environment now; a prepared connection may still be opening. */
export function useEnvironmentLive(environmentId: EnvironmentId | null, fallback: EnvironmentId) {
  const status = useAtomValue(environmentShell.stateValueAtom(environmentId ?? fallback)).status;
  return environmentId !== null && status === "live";
}
