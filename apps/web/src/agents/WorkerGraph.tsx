import { useState, useSyncExternalStore, type ReactNode } from "react";
import type { ThreadCard } from "@goat2/contracts-rs";
import { ThreadDetailsControl } from "../components/chat/ThreadDetailsControl.tsx";
import { LayersIcon, MaximizeIcon } from "../components/solar";
import { Dialog, DialogHeader, DialogPopup, DialogTitle, DialogTrigger } from "../components/ui/dialog";
import { Spinner } from "../components/ui/spinner";
import { useCloseThreadDetails } from "../details/V1ThreadDetailsPopover.tsx";
import { useCardsSelector, useClient } from "../host/HostProvider.tsx";
import { useWebT } from "../i18n/index.ts";
import { observeResize } from "../lib/observeResize";
import { useProviderEntries } from "../providers/context";
import { rightPanelThreadRef } from "../rightPanel/rightPanelControls.ts";
import { useRightPanelStore } from "../rightPanelStore";
import { useLocalNodeId } from "../state/fleetSnapshot.ts";
import { V1AgentProviderIcon } from "./V1AgentInlineRow";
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
  const [open, setOpen] = useState(false);
  const closeDetails = useCloseThreadDetails();
  return <Dialog open={open} onOpenChange={setOpen}>
    <DialogTrigger render={<ThreadDetailsControl size="sm" variant="ghost" />}>
      <LayersIcon aria-hidden />
      <span className="flex-1 text-left">{t("lineage.workerGraph")}</span>
      <MaximizeIcon aria-hidden className="text-muted-foreground" />
    </DialogTrigger>
    <DialogPopup className="h-[min(82dvh,48rem)] max-w-6xl overflow-hidden max-sm:h-[calc(100dvh-3rem)]">
      <WorkerGraphBody key={props.threadId} {...props} onNavigate={() => { setOpen(false); closeDetails(); }} />
    </DialogPopup>
  </Dialog>;
}

function workerLabels({ agent, card, key }: WorkerNode, root: boolean, t: ReturnType<typeof useWebT>) {
  const title = card?.title.trim() || agent?.title?.trim() || card?.id || agent?.subagentId || key;
  const kind = root ? t("lineage.orchestrator")
    : !card ? t("agents.fallbackName")
    : card.parent || card.launchedBy?.via === "delegate_task" ? t("agents.detail.delegatedTask")
    : t("lineage.launched.title");
  const status = card ? cardLineageStatus(card, agent) : agent ? agentLineageStatus(agent) : "idle";
  const label = agent?.lifecycle === "unknown" && !card && !agent.needsYou
    ? t("agents.status.unavailable") : lineageStatusLabel(status, t);
  return { title, kind, status, label };
}

function HeldPages({ card, empty }: { card: ThreadCard; empty: boolean }) {
  const t = useWebT();
  const pager = useClient().projectPages;
  const nodeId = card.machine?.nodeId;
  const workers = useSyncExternalStore(pager.subscribe, () => pager.subagentPage(card.id, nodeId));
  const launches = useSyncExternalStore(pager.subscribe, () => pager.launchPage(card.id, nodeId));
  if (!workers?.remaining && !launches?.remaining) {
    return empty ? <p role="status" className="mt-2 text-center text-muted-foreground">{t("agents.surface.emptyTitle")}</p> : null;
  }
  return [workers, launches].map(page => {
    if (!page?.remaining) return null;
    const group = page.subagents ? t("agents.surfaceAria") : t("lineage.launched.title");
    const action = page.loading ? t("agents.surface.loading") : page.failed ? t("agents.detail.retry")
      : t("lineage.showMore", { count: page.remaining });
    return <div key={group} className="mt-1 text-center">
      {page.failed && <p role="alert">{page.subagents ? t("lineage.workerError") : t("lineage.launchError")}</p>}
      <button type="button" disabled={page.loading} aria-label={t("lineage.labelTitle", { label: card.title || card.id, title: group + " · " + action })}
        className="min-h-8 cursor-pointer rounded-(--radius-control) px-2 hover:bg-(--surface-row-hover) focus-visible:ring-2 focus-visible:ring-ring"
        onClick={() => void (page.subagents ? pager.loadSubagents(card.id, nodeId) : pager.nextChildren(card.id, nodeId))}>
        {group} · {action}
      </button>
    </div>;
  });
}

// Each child occupies the height of its entire subtree. Measure in layout space so popup scaling
// and canvas scrolling never shift a link away from its endpoints.
function connectWorkers(svg: SVGSVGElement | null) {
  const list = svg?.nextElementSibling;
  if (!svg || !(list instanceof HTMLUListElement)) return;
  const rows = Array.from(list.children) as HTMLLIElement[];
  const draw = () => {
    const height = list.offsetHeight;
    if (!height) return;
    const ends = rows.map(row => (row.offsetTop + row.offsetHeight / 2) * 100 / height);
    ends.forEach((y, index) => svg.children[index]?.setAttribute("d", `M0 50 C48 50 52 ${y} 100 ${y}`));
  };
  draw();
  return observeResize(rows, draw);
}

function centerOnRoot(viewport: HTMLDivElement | null) {
  if (viewport) viewport.scrollTop = (viewport.scrollHeight - viewport.clientHeight) / 2;
}

function WorkerGraphBody({ threadId, card, onOpenThread, onNavigate }: Props & { onNavigate: () => void }) {
  const t = useWebT();
  const client = useClient();
  const providers = useProviderEntries();
  const projection = useAgents(client, threadId);
  const { error, retry } = useAgentHistory(client, threadId);
  // ThreadMode's quiet card selection deliberately ignores updates to grandchildren.
  const cards = useCardsSelector(s => s.state.cards, Object.is);
  const tree = workerTree(cards[threadId] ?? card, cards, projection.entries, useLocalNodeId());

  function branch(node: WorkerNode): ReactNode {
    const { agent, card: thread, key, children } = node;
    const root = node === tree;
    const { title, kind, status, label } = workerLabels(node, root, t);
    const instanceId = thread?.engine.providerInstanceId ?? agent?.providerInstanceId;
    const provider = providers?.find(entry => entry.instanceId === instanceId) ?? null;
    const content = <>
      <span className="flex flex-wrap items-center justify-between gap-1 text-xs text-(--fg-muted)">
        <span className="flex items-center gap-1.5">
          <span aria-hidden><V1AgentProviderIcon provider={provider} driver={provider?.driver ?? agent?.driver ?? instanceId ?? null} /></span>
          <span>{kind}</span>
        </span>
        <span className={status === "waiting" ? "text-(--signal-needs) font-semibold" : "inline-flex items-center gap-1"}>
          {status === "running" && <Spinner size="xs" aria-hidden />}{label}
        </span>
      </span>
      <span className="block text-sm font-semibold">{title}</span>
      {thread?.machine && <span className="block text-xs text-(--fg-muted)">{thread.machine.name || thread.machine.nodeId}</span>}
    </>;
    const style = "block w-full space-y-2 rounded-(--radius-card) border border-(--border-subtle) px-4 py-3 text-left whitespace-normal text-(--fg-primary)";
    return <>
      <div className="w-64 shrink-0 wrap-anywhere">
        {root || (!thread && !agent?.canOpenDetail)
          ? <div className={style + " bg-(--surface-row-selected)"}>{content}</div>
          : <button type="button" title={title} className={style + " cursor-pointer bg-(--surface-row-active) hover:bg-(--surface-row-hover) focus-visible:ring-2 focus-visible:ring-ring"}
              onClick={() => {
                if (thread) onOpenThread(key);
                else useRightPanelStore.getState().openAgents(rightPanelThreadRef(threadId), key);
                onNavigate();
              }}>{content}</button>}
        {thread && <HeldPages card={thread} empty={root && !children.length && projection.complete && !projection.stale && !error} />}
      </div>
      {children.length > 0 && <div className="relative shrink-0 pl-20">
        <svg aria-hidden key={JSON.stringify(children.map(child => child.key))} ref={connectWorkers}
          className="pointer-events-none absolute top-0 left-0 h-full w-20 text-(--fg-faint)"
          viewBox="0 0 100 100" preserveAspectRatio="none" fill="none" stroke="currentColor" strokeWidth="1.5">
          {children.map(child => <path key={child.key} vectorEffect="non-scaling-stroke" />)}
        </svg>
        <ul role="list" aria-label={title} className="relative m-0 list-none p-0">
          {children.map(child => <li key={child.key} className="flex items-center py-2.5">{branch(child)}</li>)}
        </ul>
      </div>}
    </>;
  }

  return <>
    <DialogHeader className="shrink-0 pe-12">
      <DialogTitle>{t("lineage.workerGraph")}</DialogTitle>
      {error && <p role="alert" className="wrap-anywhere text-sm">{t("agents.surface.loadError", { message: error })}{" "}
        <button type="button" className="min-h-8 underline" onClick={retry}>{t("agents.surface.retryHistory")}</button>
      </p>}
      <div role="status" className="text-xs text-muted-foreground">
        {projection.stale && <p>{t("agents.surface.stale")}</p>}
        {projection.loading ? t("agents.surface.loading") : !error && !projection.complete && t("agents.surface.historyIncomplete")}
      </div>
    </DialogHeader>
    <div role="region" aria-label={t("lineage.workerGraph")} tabIndex={0} ref={centerOnRoot}
      className="min-h-0 flex-1 overflow-auto overscroll-contain bg-(--surface-code-well) text-xs focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-inset">
      <div className="flex min-h-full w-max min-w-full items-center justify-center p-6">{branch(tree)}</div>
    </div>
  </>;
}
