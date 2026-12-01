import { useAtomValue } from "@effect/atom-react";
import type { PendingThreadRequests } from "@goat/client-runtime/state/thread-requests";
import type { EnvironmentThreadStructure } from "@goat/client-runtime/state/shell";
import {
  EMPTY_ENVIRONMENT_THREAD_STATE,
  type EnvironmentThreadState,
} from "@goat/client-runtime/state/threads";
import type { EnvironmentId, OrchestrationV2ThreadProjection, ThreadId } from "@goat/contracts";
import * as Option from "effect/Option";
import { Atom } from "effect/reactivity";

import { environmentThreadDetails, useEnvironmentThread } from "./threads";
import { useThreadSelection } from "./use-thread-selection";

const EMPTY_THREAD_PROJECTION_ATOM = Atom.make<EnvironmentThreadStructure | null>(null).pipe(
  Atom.withLabel("mobile-thread-projection:empty"),
);
const EMPTY_VISIBLE_TURN_ITEMS_ATOM = Atom.make<
  OrchestrationV2ThreadProjection["visibleTurnItems"]
>(Object.freeze([])).pipe(Atom.withLabel("mobile-thread-visible-turn-items:empty"));

export interface ThreadDetailTarget {
  readonly environmentId: EnvironmentId | null;
  readonly threadId: ThreadId | null;
}

export interface ThreadDetailMeta {
  readonly hasDetail: boolean;
  readonly cacheRead: boolean;
  readonly status: EnvironmentThreadState["status"];
  readonly error: EnvironmentThreadState["error"];
  readonly history: EnvironmentThreadState["history"];
}

const EMPTY_THREAD_DETAIL_META: ThreadDetailMeta = {
  hasDetail: false,
  cacheRead: false,
  status: EMPTY_ENVIRONMENT_THREAD_STATE.status,
  error: EMPTY_ENVIRONMENT_THREAD_STATE.error,
  history: EMPTY_ENVIRONMENT_THREAD_STATE.history,
};

const EMPTY_THREAD_DETAIL_META_ATOM = Atom.make<ThreadDetailMeta>(EMPTY_THREAD_DETAIL_META).pipe(
  Atom.withLabel("mobile-thread-detail-meta:empty"),
);

const threadDetailMetaAtom = Atom.family((key: string) => {
  const [environmentId, threadId] = JSON.parse(key) as [EnvironmentId, ThreadId];
  const ref = { environmentId, threadId };
  let previous: ThreadDetailMeta = EMPTY_THREAD_DETAIL_META;
  return Atom.make((get): ThreadDetailMeta => {
    const status = get(environmentThreadDetails.statusAtom(ref));
    const error = Option.fromNullishOr(get(environmentThreadDetails.errorAtom(ref)));
    const history = get(environmentThreadDetails.historyAtom(ref));
    const hasDetail = get(environmentThreadDetails.quietThreadAtom(ref)) !== null;
    const cacheRead = hasDetail || status !== "empty" || Option.isSome(error);
    if (
      previous.hasDetail === hasDetail &&
      previous.cacheRead === cacheRead &&
      previous.status === status &&
      Option.getOrNull(previous.error) === Option.getOrNull(error) &&
      previous.history === history
    ) {
      return previous;
    }
    previous = { hasDetail, cacheRead, status, error, history };
    return previous;
  }).pipe(Atom.setIdleTTL(0), Atom.withLabel(`mobile-thread-detail-meta:${key}`));
});

export function useThreadDetail(target: ThreadDetailTarget) {
  return useEnvironmentThread(target.environmentId, target.threadId);
}

export function useSelectedThreadDetailState() {
  const { selectedThreadDetailRef } = useThreadSelection();
  return useEnvironmentThread(
    selectedThreadDetailRef?.environmentId ?? null,
    selectedThreadDetailRef?.threadId ?? null,
  );
}

/** Narrow thread sync/history metadata that holds identity while assistant text streams. */
export function useSelectedThreadDetailMeta(): ThreadDetailMeta {
  const { selectedThreadDetailRef } = useThreadSelection();
  return useAtomValue(
    selectedThreadDetailRef === null
      ? EMPTY_THREAD_DETAIL_META_ATOM
      : threadDetailMetaAtom(
          JSON.stringify([selectedThreadDetailRef.environmentId, selectedThreadDetailRef.threadId]),
        ),
  );
}

export function useThreadProjection(target: ThreadDetailTarget): EnvironmentThreadStructure | null {
  return useAtomValue(
    target.environmentId === null || target.threadId === null
      ? EMPTY_THREAD_PROJECTION_ATOM
      : environmentThreadDetails.quietThreadAtom({
          environmentId: target.environmentId,
          threadId: target.threadId,
        }),
  );
}

export function useSelectedThreadProjection(): EnvironmentThreadStructure | null {
  const { selectedThreadDetailRef } = useThreadSelection();
  return useThreadProjection({
    environmentId: selectedThreadDetailRef?.environmentId ?? null,
    threadId: selectedThreadDetailRef?.threadId ?? null,
  });
}

/** Visible turn items held through streamed assistant text; streaming rows read useAssistantMessageText. */
export function useThreadVisibleTurnItems(
  target: ThreadDetailTarget,
): OrchestrationV2ThreadProjection["visibleTurnItems"] {
  return useAtomValue(
    target.environmentId === null || target.threadId === null
      ? EMPTY_VISIBLE_TURN_ITEMS_ATOM
      : environmentThreadDetails.timelineVisibleTurnItemsAtom({
          environmentId: target.environmentId,
          threadId: target.threadId,
        }),
  );
}

export function useSelectedThreadVisibleTurnItems(): OrchestrationV2ThreadProjection["visibleTurnItems"] {
  const { selectedThreadDetailRef } = useThreadSelection();
  return useThreadVisibleTurnItems({
    environmentId: selectedThreadDetailRef?.environmentId ?? null,
    threadId: selectedThreadDetailRef?.threadId ?? null,
  });
}

const EMPTY_WORKTREE_PATH_ATOM = Atom.make<string | null>(null);
const EMPTY_PENDING_REQUESTS_ATOM = Atom.make<PendingThreadRequests | null>(null);

export function useSelectedThreadWorktreePath() {
  const { selectedThreadDetailRef } = useThreadSelection();
  return useAtomValue(
    selectedThreadDetailRef === null
      ? EMPTY_WORKTREE_PATH_ATOM
      : environmentThreadDetails.worktreePathAtom(selectedThreadDetailRef),
  );
}

export function useSelectedThreadPendingRequests() {
  const { selectedThreadDetailRef } = useThreadSelection();
  return useAtomValue(
    selectedThreadDetailRef === null
      ? EMPTY_PENDING_REQUESTS_ATOM
      : environmentThreadDetails.pendingRequestsAtom(selectedThreadDetailRef),
  );
}
