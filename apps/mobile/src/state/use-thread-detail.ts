import { useAtomValue } from "@effect/atom-react";
import type { PendingThreadRequests } from "@goat2/client-runtime/state/thread-requests";
import type { EnvironmentThreadStructure } from "@goat2/client-runtime/state/shell";
import {
  EMPTY_ENVIRONMENT_THREAD_STATE,
  type EnvironmentThreadState,
} from "@goat2/client-runtime/state/threads";
import type { EnvironmentId, OrchestrationV2ThreadProjection, ThreadId } from "@goat2/contracts";
import * as Option from "effect/Option";
import { AsyncResult, Atom } from "effect/reactivity";

import {
  EMPTY_THREAD_DETAIL_META,
  selectThreadDetailMeta,
  type ThreadDetailMeta,
} from "./thread-detail-meta";
import { createdThreadStateAtom, environmentThreadDetails, useEnvironmentThread } from "./threads";
import { useThreadSelection } from "./use-thread-selection";
import { useFrameAtomValue } from "./use-frame-atom-value";

export type { ThreadDetailMeta } from "./thread-detail-meta";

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

const EMPTY_THREAD_DETAIL_META_ATOM = Atom.make<ThreadDetailMeta>(EMPTY_THREAD_DETAIL_META).pipe(
  Atom.withLabel("mobile-thread-detail-meta:empty"),
);

const threadDetailMetaAtom = Atom.family((key: string) => {
  const [environmentId, threadId] = JSON.parse(key) as [EnvironmentId, ThreadId];
  let previous: ThreadDetailMeta = EMPTY_THREAD_DETAIL_META;
  return Atom.make((get): ThreadDetailMeta => {
    const result = get(createdThreadStateAtom(environmentId, threadId));
    const state = Option.getOrElse(
      AsyncResult.value(result),
      () => EMPTY_ENVIRONMENT_THREAD_STATE,
    ) as EnvironmentThreadState;
    previous = selectThreadDetailMeta(state, previous);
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

export function useThreadProjection(
  target: ThreadDetailTarget,
): EnvironmentThreadStructure | null {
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

export function useThreadVisibleTurnItems(
  target: ThreadDetailTarget,
): OrchestrationV2ThreadProjection["visibleTurnItems"] {
  return useFrameAtomValue(
    target.environmentId === null || target.threadId === null
      ? EMPTY_VISIBLE_TURN_ITEMS_ATOM
      : environmentThreadDetails.visibleTurnItemsAtom({
          environmentId: target.environmentId,
          threadId: target.threadId,
        }),
  );
}

/** Visible turn items held through streamed assistant text; ThreadFeed reads live text per row. */
export function useSelectedThreadVisibleTurnItems(): OrchestrationV2ThreadProjection["visibleTurnItems"] {
  const { selectedThreadDetailRef } = useThreadSelection();
  return useFrameAtomValue(
    selectedThreadDetailRef === null
      ? EMPTY_VISIBLE_TURN_ITEMS_ATOM
      : environmentThreadDetails.timelineVisibleTurnItemsAtom(selectedThreadDetailRef),
  );
}

/**
 * Visible turn items held through reply text GOAT Bot's timeline does not read, so a plainly
 * streaming reply does not rebuild it; the reply's row reads its text with useGoatBotReplyText
 * (features/goat-bot/useGoatBotReplyText.ts).
 */
export function useGoatBotTimelineVisibleTurnItems(
  target: ThreadDetailTarget,
): OrchestrationV2ThreadProjection["visibleTurnItems"] {
  return useFrameAtomValue(
    target.environmentId === null || target.threadId === null
      ? EMPTY_VISIBLE_TURN_ITEMS_ATOM
      : environmentThreadDetails.goatBotTimelineVisibleTurnItemsAtom({
          environmentId: target.environmentId,
          threadId: target.threadId,
        }),
  );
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
