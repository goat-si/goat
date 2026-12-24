import { AuthOrchestrationOperateScope } from "@goat2/contracts";
import { lazy, Suspense, useState } from "react";
import { loadJoinBoardOffer } from "../board/lazy.ts";
import { openThreadBoard } from "../board/boardPanel.ts";
import type { HostClient } from "../host/client.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { webT } from "../i18n/index.ts";
import { localizeHostError } from "../i18n/hostErrors.ts";
import { useStableCallback } from "../lib/useLatest.ts";
import { readEnvironmentScope } from "../state/session.ts";
import { cardEnvironmentId, type Goat2SidebarCard as Card } from "./cardShell.ts";
import { canDetachThread, canNestThread, detachThreadFrame, hasDisplayParent, isParentRow } from "./threadParent.ts";

const ThreadParentPicker = lazy(() => import("./ThreadParentPicker.tsx"));

export function useThreadParent(
  client: HostClient | null,
  cards: Readonly<Record<string, Card>>,
  rows: ReadonlyMap<string, Card>,
  localNodeId: string | null,
  onError: (message: string) => void,
  /** Opens a thread by its sidebar key; the join toast's Open board opens the new parent this way. */
  onOpenThread?: (threadKey: string) => void,
) {
  const [picking, setPicking] = useState<string | null>(null);
  const allowed = (source: Card) => client && isParentRow(source)
    && readEnvironmentScope(cardEnvironmentId(source), AuthOrchestrationOperateScope);
  // Only the walk may pass through hidden subagents. Both endpoints must be sidebar rows.
  const accepts = (source: Card, target: Card) =>
    canNestThread(source, target, (id) => cards[threadKey(id, source.machine)], localNodeId);

  const move = useStableCallback(async (key: string, parentKey: string | null) => {
    const source = rows.get(key);
    const target = parentKey === null ? null : rows.get(parentKey);
    if (!client || !source || !allowed(source) || target === undefined || (target && !accepts(source, target))) {
      onError(webT("sidebar.move.failed"));
      return;
    }
    try {
      const result = await client.command({
        type: "set_thread_parent", threadId: source.id, parentThreadId: target?.id ?? null,
        ...(source.machine ? { machine: source.machine } : {}),
      });
      if (!result.ok) {
        onError(result.error?.message ? localizeHostError(result.error.message) : webT("sidebar.move.failed"));
        return;
      }
      // A move never joins a board by itself: when the host serves boards (board_ws/1, checked in the lazy offer) and
      // the new parent has one, the person is offered Join.
      if (target && source.machine?.nodeId === target.machine?.nodeId) {
        // The move succeeded either way: a failed offer (chunk load, host refusal) shows nothing.
        void loadJoinBoardOffer()
          .then((offer) => offer({
            source: client, ...(target.machine && { machine: target.machine }), parentThreadId: target.id, parentTitle: target.title, threadId: source.id,
            // Rows are keyed by environment-scoped keys; opening a thread and its panel takes the thread's own key.
            ...(onOpenThread ? { openBoard: () => { const parent = threadKey(target.id, target.machine); openThreadBoard(parent); onOpenThread(parent); } } : {}),
          }))
          .catch(() => false);
      }
    } catch (error) {
      onError(error instanceof Error && error.message ? localizeHostError(error.message) : webT("sidebar.move.failed"));
    }
  });

  const detach = useStableCallback(async (key: string) => {
    const source = rows.get(key);
    if (!client || !source || !allowed(source)) {
      onError(webT("sidebar.move.detachFailed"));
      return;
    }
    try {
      const result = await client.command(detachThreadFrame(source));
      if (!result.ok) onError(result.error?.message ? localizeHostError(result.error.message) : webT("sidebar.move.detachFailed"));
    } catch (error) {
      onError(error instanceof Error && error.message ? localizeHostError(error.message) : webT("sidebar.move.detachFailed"));
    }
  });

  // The document sensor can outlive the row. Resolve both ends again on release, including
  // after scrolling, a card update, or an access change while the pointer was down.
  const drag = useStableCallback((key: string, parentKey: string | null, drop: boolean) => {
    const source = rows.get(key);
    if (!source || !allowed(source)) return false;
    if (parentKey === null) {
      if (!hasDisplayParent(source)) return false;
    } else {
      const target = rows.get(parentKey);
      if (!target || !accepts(source, target)) return false;
    }
    if (drop) void move(key, parentKey);
    return true;
  });
  const source = picking === null ? undefined : rows.get(picking);
  return {
    drag,
    menu: (key: string, card: Card) => allowed(card) ? {
      choose: () => setPicking(key),
      top: () => void move(key, null),
      ...(canDetachThread(card) ? { detach: () => void detach(key) } : {}),
    } : undefined,
    picker: picking !== null && source && allowed(source) ? (
      <Suspense fallback={null}>
        <ThreadParentPicker rows={rows} source={source} accepts={accepts}
          onClose={() => setPicking(null)}
          onPick={(key) => { setPicking(null); void move(picking, key); }} />
      </Suspense>
    ) : null,
  };
}
