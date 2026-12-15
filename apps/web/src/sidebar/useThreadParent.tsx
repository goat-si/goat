import { AuthOrchestrationOperateScope } from "@goat2/contracts";
import { lazy, Suspense, useState } from "react";
import type { HostClient } from "../host/client.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { webT } from "../i18n/index.ts";
import { localizeHostError } from "../i18n/hostErrors.ts";
import { useStableCallback } from "../lib/useLatest.ts";
import { readEnvironmentScope } from "../state/session.ts";
import { cardEnvironmentId, type Goat2SidebarCard as Card } from "./cardShell.ts";
import { canNestThread, isParentRow } from "./threadParent.ts";

const ThreadParentPicker = lazy(() => import("./ThreadParentPicker.tsx"));

export function useThreadParent(
  client: HostClient | null,
  cards: Readonly<Record<string, Card>>,
  rows: ReadonlyMap<string, Card>,
  localNodeId: string | null,
  onError: (message: string) => void,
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
      if (!result.ok) onError(result.error?.message ? localizeHostError(result.error.message) : webT("sidebar.move.failed"));
    } catch (error) {
      onError(error instanceof Error && error.message ? localizeHostError(error.message) : webT("sidebar.move.failed"));
    }
  });

  // The document sensor can outlive the row. Resolve both ends again on release, including
  // after scrolling, a card update, or an access change while the pointer was down.
  const drag = useStableCallback((key: string, parentKey: string, drop: boolean) => {
    const source = rows.get(key);
    const target = rows.get(parentKey);
    if (!source || !target || !allowed(source) || !accepts(source, target)) return false;
    if (drop) void move(key, parentKey);
    return true;
  });
  const source = picking === null ? undefined : rows.get(picking);
  return {
    drag,
    menu: (key: string, card: Card) => allowed(card) ? {
      choose: () => setPicking(key),
      top: () => void move(key, null),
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
