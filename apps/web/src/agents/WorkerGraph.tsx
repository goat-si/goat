import { useId, useState, type ReactNode } from "react";
import type { ThreadCard } from "@goat2/contracts-rs";
import { ThreadDetailsControl } from "../components/chat/ThreadDetailsControl.tsx";
import { ChevronRightIcon, LayersIcon } from "../components/solar";
import { useCloseThreadDetails } from "../details/V1ThreadDetailsPopover.tsx";
import { useCardsSelector, useClient } from "../host/HostProvider.tsx";
import { threadKey } from "../host/threadIdentity.ts";
import { useWebT } from "../i18n/index.ts";
import { rightPanelThreadRef } from "../rightPanel/rightPanelControls.ts";
import { useRightPanelStore } from "../rightPanelStore";
import { useLaunchPages } from "../sidebar/heldLaunches.ts";
import { useLocalNodeId } from "../state/fleetSnapshot.ts";
import { agentLineageStatus, cardLineageStatus, lineageStatusLabel } from "./lineageStatus.ts";
import { useAgentHistory } from "./useAgentHistory.ts";
import { useAgents } from "./useAgents.ts";
import { workerTree, type WorkerNode } from "./workerTree.ts";

interface Props {
  threadId: string;
  card: ThreadCard;
  onOpenThread: (key: string) => void;
}

export function WorkerGraph(props: Props) {
  const t = useWebT();
  const id = useId();
  const [expanded, setExpanded] = useState(false);
  return <div className="min-w-0">
    <ThreadDetailsControl size="sm" variant="ghost" aria-expanded={expanded}
      aria-controls={expanded ? id : undefined} onClick={() => setExpanded(!expanded)}>
      <LayersIcon aria-hidden />
      <span className="flex-1 truncate text-left">{t("lineage.workerGraph")}</span>
      <ChevronRightIcon aria-hidden className={expanded ? "rotate-90" : ""} />
    </ThreadDetailsControl>
    {expanded && <div id={id} role="region" aria-label={t("lineage.workerGraph")}
      tabIndex={0} className="max-h-[45dvh] overflow-auto rounded-lg p-1 text-xs focus-visible:ring-2 focus-visible:ring-ring">
      <WorkerGraphBody key={props.threadId} {...props} />
    </div>}
  </div>;
}

function WorkerGraphBody({ threadId, card, onOpenThread }: Props) {
  const t = useWebT();
  const client = useClient();
  const close = useCloseThreadDetails();
  const projection = useAgents(client, threadId);
  const { error, retry } = useAgentHistory(client, threadId);
  // The canvas deliberately ignores updates to grandchildren.
  const cards = useCardsSelector(s => s.state.cards, Object.is);
  const tree = workerTree(cards[threadId] ?? card, cards, projection.entries, useLocalNodeId());
  const pages = new Map(useLaunchPages(client.projectPages).flatMap(page => page.parentThreadId
    ? [[threadKey(page.parentThreadId, page.nodeId ? { nodeId: page.nodeId } : null), page] as const] : []));

  function branch(node: WorkerNode): ReactNode {
    const { agent, card: thread, key } = node;
    const root = node === tree;
    const title = thread?.title || thread?.id || agent?.title?.trim() || agent?.subagentId || key;
    const kind = root ? t("lineage.orchestrator")
      : !thread ? t("agents.fallbackName")
      : thread.parent || thread.launchedBy?.via === "delegate_task" ? t("agents.detail.delegatedTask")
      : t("lineage.launched.title");
    const cardStatus = thread && cardLineageStatus(thread);
    const status = agent && (!cardStatus || cardStatus === "idle") ? agentLineageStatus(agent) : cardStatus ?? "idle";
    const label = agent?.lifecycle === "unknown" && !thread && !agent.needsYou
      ? t("agents.status.unavailable") : lineageStatusLabel(status, t);
    const page = thread && pages.get(key);
    const content = <>
      <span className="min-w-0 flex-1">
        <span className="block truncate text-xs text-muted-foreground">
          {kind}{thread?.machine && ` · ${thread.machine.name || thread.machine.nodeId}`}
        </span>
        <span className="block truncate text-[13px] font-medium">{title}</span>
      </span>
      <span className={status === "failed" ? "text-destructive" : status === "waiting" ? "text-info" : "text-muted-foreground"}>{label}</span>
    </>;
    const style = "flex min-h-9 w-full min-w-0 flex-wrap items-center gap-1 rounded-lg border border-border px-2 py-1 text-left";
    return <>
      {root || (!thread && !agent?.canOpenDetail)
        ? <div className={style + " bg-(--surface-code-well)"} title={title}>{content}</div>
        : <button type="button" title={title} className={style + " cursor-pointer hover:bg-(--surface-row-hover) focus-visible:ring-2 focus-visible:ring-ring"}
            onClick={() => {
              if (thread) onOpenThread(key);
              else useRightPanelStore.getState().openAgents(rightPanelThreadRef(threadId), key);
              close();
            }}>{content}</button>}
      {node.children.length > 0 && <ul aria-label={title} className="m-0 list-none p-0">
        {node.children.map((child, index) => <li key={child.key} className="relative min-w-40 pl-4 pt-2">
          <span aria-hidden className="absolute left-2 top-0 h-[30px] w-2 rounded-bl-md border-b border-l border-(--fg-muted)" />
          {index < node.children.length - 1 && <span aria-hidden className="absolute bottom-0 left-2 top-0 border-l border-(--fg-muted)" />}
          {branch(child)}
        </li>)}
      </ul>}
      {thread && page && page.remaining > 0 && <>
        {page.failed && <p role="alert">{t("lineage.launchError")}</p>}
        <button type="button" className="min-h-8 px-2 underline" disabled={page.loading}
          onClick={() => void client.projectPages?.nextChildren(thread.id, thread.machine?.nodeId)}>
          {page.loading ? t("agents.surface.loading") : page.failed ? t("agents.detail.retry") : t("lineage.showMore", { count: page.remaining })}
        </button>
      </>}
    </>;
  }

  return <>
    {branch(tree)}
    {error && <p role="alert">{t("agents.surface.loadError", { message: error })}{" "}
      <button type="button" className="min-h-8 underline" onClick={retry}>{t("agents.surface.retryHistory")}</button>
    </p>}
    <div role="status" className="text-muted-foreground">
      {projection.stale && <p>{t("agents.surface.stale")}</p>}
      {projection.loading ? t("agents.surface.loading") : !error && (
        !projection.complete ? t("agents.surface.historyIncomplete")
          : !tree.children.length && !pages.get(tree.key)?.remaining && !projection.stale && t("agents.surface.emptyTitle")
      )}
    </div>
  </>;
}
