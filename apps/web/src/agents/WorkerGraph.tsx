import { useId, useState, useSyncExternalStore, type ReactNode } from "react";
import type { ThreadCard } from "@goat2/contracts-rs";
import { ThreadDetailsSection } from "../components/chat/ThreadDetailsSection.tsx";
import { ThreadDetailsControl } from "../components/chat/ThreadDetailsControl.tsx";
import { ChevronRightIcon } from "../components/solar";
import { Spinner } from "../components/ui/spinner";
import { useCloseThreadDetails } from "../details/V1ThreadDetailsPopover.tsx";
import { useCardsSelector, useClient } from "../host/HostProvider.tsx";
import { threadKey } from "../host/threadIdentity.ts";
import { useWebT } from "../i18n/index.ts";
import { cn } from "../lib/utils";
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

const filters = ["lineage.all", "lineage.launched.title", "chat.subagent"] as const;
type Filter = typeof filters[number];
interface Row {
  node: WorkerNode;
  parent: WorkerNode;
  sub: boolean;
  status: string;
  children: Row[];
}

const title = ({ card, agent, key }: WorkerNode) => card?.title.trim() || agent?.title?.trim() || card?.id || agent?.subagentId || key;

function graphRows(tree: WorkerNode, filter: Filter) {
  const active: Row[] = [], previous: Row[] = [];
  const owners = new Set([tree.key]);
  const matches = (sub: boolean) => filter === filters[0] || filter === (sub ? filters[2] : filters[1]);
  function visit(parent: WorkerNode, visible: Row[]) {
    for (const node of parent.children) {
      const { card, agent } = node;
      if (card) owners.add(node.key);
      const sub = !card || !!card.parent || card.launchedBy?.via === "delegate_task";
      const status = card ? cardLineageStatus(card, agent) : agent ? agentLineageStatus(agent) : "idle";
      const live = status === "running" || status === "waiting" || status === "queued";
      const row: Row = { node, parent, sub, status, children: [] };
      const show = matches(sub);
      if (show) (live ? visible : previous).push(row);
      // A finished or filtered parent can still own a running worker. Keep the real parent for navigation.
      visit(node, live && show ? row.children : visible);
    }
  }
  visit(tree, active);
  return { active, previous, owners, matches };
}

function WorkerButton({ row, visibleParent, threadId, onOpenThread }: Pick<Props, "threadId" | "onOpenThread"> & {
  row: Row;
  visibleParent: WorkerNode;
}) {
  const t = useWebT();
  const closeDetails = useCloseThreadDetails();
  const providers = useProviderEntries();
  const { node, parent, sub, status } = row;
  const { agent, card: thread, key } = node;
  const instance = thread?.engine.providerInstanceId ?? agent?.providerInstanceId;
  const provider = providers?.find(entry => entry.instanceId === instance) ?? null;
  const kind = !sub ? t("lineage.launched.title") : thread ? t("agents.detail.delegatedTask") : t("agents.detail.providerSubagent");
  const label = agent?.lifecycle === "unknown" && !thread && !agent.needsYou ? t("agents.status.unavailable") : lineageStatusLabel(status, t);
  const open = () => {
    if (!sub) onOpenThread(key);
    else useRightPanelStore.getState().openAgents(rightPanelThreadRef(threadId), agent?.key ?? "thread:" + key,
      thread && parent.key !== threadId ? parent.key : undefined);
    closeDetails();
  };
  return <button type="button" disabled={!thread && !agent?.canOpenDetail} onClick={open} className={cn(
    "flex w-full min-w-0 cursor-pointer items-center gap-1.5 rounded-(--radius-control) px-2 text-left hover:bg-(--surface-row-hover) focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-inset",
    sub ? "min-h-8 bg-(--surface-code-well) py-1" : "min-h-10 border border-(--border-subtle) bg-(--surface-row-active) py-1.5")}>
    <span aria-hidden className="shrink-0"><V1AgentProviderIcon provider={provider} driver={provider?.driver ?? agent?.driver ?? instance ?? null} /></span>
    <span className="min-w-0 flex-1">
      <span className="block wrap-anywhere font-medium text-(--fg-primary)">{title(node)}</span>
      <span className="flex flex-wrap items-center gap-x-1 text-(--fg-muted)">
        {sub && <span aria-hidden className="rounded bg-(--surface-row-selected) px-1 font-semibold">{t("lineage.subBadge")}</span>}
        <span className={sub ? "sr-only" : undefined}>{kind}</span>
        {status === "running" && <Spinner size="xs" aria-hidden />}
        <span className={status === "waiting" ? "font-semibold text-(--signal-needs)" : undefined}>{label}</span>
        {thread?.machine && <span className="truncate">{thread.machine.name || thread.machine.nodeId}</span>}
      </span>
      {parent !== visibleParent && <span className="block truncate text-(--fg-muted)">
        {t("lineage.labelTitle", { label: t(parent.card ? "thread.parentFallbackTitle" : "lineage.orchestrator"), title: title(parent) })}
      </span>}
    </span>
  </button>;
}

export function WorkerGraph({ threadId, card, onOpenThread }: Props) {
  const t = useWebT();
  const client = useClient();
  const projection = useAgents(client, threadId);
  const { error, retry } = useAgentHistory(client, threadId);
  const cards = useCardsSelector(s => s.state.cards, Object.is);
  const tree = workerTree(cards[threadId] ?? card, cards, projection.entries, useLocalNodeId());
  const [filter, setFilter] = useState<Filter>(filters[0]);
  const [limit, setLimit] = useState(0);
  const id = useId();
  const { active, previous, owners, matches } = graphRows(tree, filter);
  const pager = client.projectPages;
  const launches = useSyncExternalStore(pager.subscribe, pager.getLaunchSnapshot);
  const subagents = useSyncExternalStore(pager.subscribe, pager.getSubagentSnapshot);
  const held = [...subagents, ...launches].flatMap(page => {
    const parent = page.parentThreadId;
    if (!page.remaining || !parent || !matches(!!page.subagents)) return [];
    const ownerKey = threadKey(parent, page.nodeId ? { nodeId: page.nodeId } : null);
    return owners.has(ownerKey) ? [{ page, parent, owner: cards[ownerKey] }] : [];
  });
  const count = previous.length + held.reduce((total, { page }) => total + page.remaining, 0);
  if (!tree.children.length && !count && !error && filter === filters[0]) return null;

  const worker = (row: Row, visibleParent = tree) =>
    <WorkerButton row={row} visibleParent={visibleParent} threadId={threadId} onOpenThread={onOpenThread} />;
  function branches(rows: Row[], parent: WorkerNode, depth = 0): ReactNode {
    if (!rows.length) return null;
    return <ul aria-label={title(parent)} className={cn("m-0 min-w-0 list-none p-0", depth < 3 ? "ps-1.5" : "-ms-3")}>
      {rows.map((row, i) => <li key={row.node.key} className="relative min-w-0 ps-3 pt-1">
        <span aria-hidden className={cn("pointer-events-none absolute start-0 top-0 h-6 w-3 rounded-es-md border-b border-s border-(--fg-faint)", row.sub && "border-dashed")} />
        {i + 1 < rows.length && <span aria-hidden className={cn("absolute start-0 top-5 bottom-0 border-s border-(--fg-faint)", row.sub && "border-dashed")} />}
        {worker(row, parent)}
        {branches(row.children, row.node, depth + 1)}
      </li>)}
    </ul>;
  }

  return <ThreadDetailsSection data-thread-relationships-panel="workers" headingId={id} title={t("lineage.workerGraph")}>
    <div className="min-w-0 space-y-1 px-1 text-xs wrap-anywhere">
      <div role="group" aria-label={t("agents.filterAria")} className="flex flex-wrap items-center gap-0.5">
        {filters.map(value => <button key={value} type="button" aria-pressed={filter === value} onClick={() => { setFilter(value); setLimit(0); }}
          className="min-h-7 min-w-0 flex-auto cursor-pointer rounded-(--radius-control) px-1.5 text-(--fg-muted) hover:bg-(--surface-row-hover) focus-visible:ring-2 focus-visible:ring-ring aria-pressed:bg-(--surface-row-selected) aria-pressed:font-medium aria-pressed:text-(--fg-primary)">
          {t(value)}
        </button>)}
      </div>
      <div className="truncate font-medium">{t("lineage.labelTitle", { label: t("lineage.orchestrator"), title: title(tree) })}</div>
      {projection.stale && <p role="status">{t("agents.surface.stale")}</p>}
      {!error && !projection.loading && !projection.complete && (projection.nativeAgentsTruncated || !held.length) &&
        <p role="status" className="text-(--fg-muted)">{t("agents.surface.historyIncomplete")}</p>}
      {error && <p role="alert">{t("agents.surface.loadError", { message: error })} <button type="button" className="min-h-8 underline" onClick={retry}>{t("agents.surface.retryHistory")}</button></p>}
      {branches(active, tree) ?? <p role="status" className="py-1 text-(--fg-muted)">{t(projection.loading ? "agents.surface.loading" : "lineage.noActive")}</p>}
      {count > 0 && <ThreadDetailsControl size="sm" variant="ghost" tone="muted" aria-expanded={!!limit} aria-controls={limit ? id + "-past" : undefined} onClick={() => setLimit(limit ? 0 : 6)}>
        <ChevronRightIcon aria-hidden className={limit ? "rotate-90" : undefined} />
        <span className="min-w-0 truncate">{t("lineage.previousAgents")}</span>
        <span className="ms-auto tabular-nums">{count}</span>
      </ThreadDetailsControl>}
      {limit > 0 && count > 0 && <div id={id + "-past"} className="space-y-1">
        {previous.slice(0, limit).map(row => <div key={row.node.key}>{worker(row)}</div>)}
        {previous.length > limit && <ThreadDetailsControl size="sm" variant="ghost" onClick={() => setLimit(limit + 12)}>
          {t("lineage.showMore", { count: Math.min(12, previous.length - limit) })}
        </ThreadDetailsControl>}
        {held.map(({ page, parent, owner }) => {
          const group = page.subagents ? t("chat.subagent") : t("lineage.launched.title");
          const action = page.loading ? t("agents.surface.loading") : page.failed ? t("agents.detail.retry") : t("lineage.showMore", { count: page.remaining });
          const name = t("lineage.labelTitle", { label: owner?.title || parent, title: group + " · " + action });
          return <div key={JSON.stringify([page.nodeId, parent, page.subagents])}>
            {page.failed && <p role="alert">{t(page.subagents ? "lineage.workerError" : "lineage.launchError")}</p>}
            <ThreadDetailsControl size="sm" variant="ghost" aria-label={name} multiline className="whitespace-normal text-left"
              disabled={page.loading} onClick={() => void (page.subagents ? pager.loadSubagents(parent, page.nodeId) : pager.nextChildren(parent, page.nodeId))}>
              {name}
            </ThreadDetailsControl>
          </div>;
        })}
      </div>}
    </div>
  </ThreadDetailsSection>;
}
