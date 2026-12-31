import { useState, useSyncExternalStore, type ReactNode } from "react";
import type { ServerProviderEntry } from "@goat2/contracts-rs";
import { getAgentProjectionStore } from "./projectionStore.ts";
import { usePanelThreadId } from "../rightPanel/panelThreadContext.ts";
import { rightPanelThreadRef } from "../rightPanel/rightPanelControls.ts";
import { useRightPanelStore } from "../rightPanelStore.ts";
import type { HostClient } from "../host/client.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { useLocalMachineName, useLocalNodeId } from "../fleet/fleetSnapshot.ts";
import { useWebT } from "../i18n/index.ts";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../components/ui/tooltip";
import { observeResize } from "../lib/observeResize";
import { V1AgentProviderIcon, V1AgentTimeLabel } from "../surfaces.ts";
import { agentLineageStatus, cardLineageStatus, lineageStatusLabel } from "./lineageStatus.ts";
import { cardNeedsYouCount } from "../requests/needsYouCount.ts";
import { cardAgent, isSubagent, workerTree, type WorkerNode } from "./workerTree.ts";
import type { AgentEntry } from "./model.ts";
import { AgentStopIcon } from "./AgentListRow.tsx";
import { agentName, agentTask } from "./agentTitle.ts";
import "./workerGraph.css";

interface Row {
  node: WorkerNode; parent: WorkerNode;
  status: string; children: Row[];
}

function title({ card, agent, key }: WorkerNode) {
  return card?.title.trim() || agent?.title?.trim() || agentTask(agent?.task ?? null) || (agent ? agentName(agent, 0) : key);
}

function graphRows(tree: WorkerNode) {
  const active: Row[] = [];
  const history: AgentEntry[] = [], liveDetails: AgentEntry[] = [];
  const owners = new Set([tree.key]);
  let launched = 0;
  function visit(parent: WorkerNode, visible: Row[]) {
    for (const node of parent.children) {
      const { card, agent } = node;
      if (card) owners.add(node.key);
      if (card?.archivedAt && !isSubagent(card)) { visit(node, visible); continue; }
      const entry = agent ?? (card && cardAgent(card, parent.key));
      if (!entry) continue;
      const status = card ? cardLineageStatus(card, agent) : agentLineageStatus(entry);
      const detail = status === "waiting" && !entry.needsYou ? { ...entry, waiting: true as const } : entry;
      history.push(detail);
      if (status !== "running" && status !== "waiting" && status !== "queued") {
        visit(node, visible);
        continue;
      }
      const row: Row = { node: { ...node, agent: detail }, parent, children: [], status };
      visible.push(row);
      if (isSubagent(card)) liveDetails.push(detail);
      else launched++;
      visit(node, row.children);
    }
  }
  function filterSubagents(rows: readonly Row[]): Row[] {
    return rows.flatMap(row => {
      const children = filterSubagents(row.children);
      return isSubagent(row.node.card) ? [{ ...row, children }] : children;
    });
  }
  visit(tree, active);
  return { active, subs: filterSubagents(active), launched, history, liveDetails, owners };
}

export function useWorkerGraph(client: HostClient, threadId: string, entries: readonly AgentEntry[]) {
  const store = getAgentProjectionStore(client, threadId);
  const owner = usePanelThreadId(threadId);
  const cards = useSyncExternalStore(store.subscribeGraphCards, store.getGraphCards);
  const local = useLocalNodeId();
  const machine = useLocalMachineName();
  const pager = client.projectPages;
  const launches = useSyncExternalStore(pager.subscribe, pager.getLaunchSnapshot);
  const subagents = useSyncExternalStore(pager.subscribe, pager.getSubagentSnapshot);
  const card = cards[threadId];
  if (!card) return undefined;
  const tree = workerTree(card, cards, entries, local);
  const graph = graphRows(tree);
  const held = [...subagents, ...launches].flatMap(page => {
    const id = page.parentThreadId;
    if (!page.remaining || !id) return [];
    const owner = threadKey(id, page.nodeId ? { nodeId: page.nodeId } : null);
    if (!graph.owners.has(owner)) return [];
    return [{ page, owner, name: cards[owner]?.title || id, load: () => pager.nextChildren(id, page.nodeId, Boolean(page.subagents)) }];
  });
  const setHistory = (show: boolean) => useRightPanelStore.getState().openAgents(
    rightPanelThreadRef(owner), undefined, owner === threadId ? undefined : threadId, show);
  return { ...graph, tree, machine, held, setHistory };
}

type Graph = NonNullable<ReturnType<typeof useWorkerGraph>>;

export function AgentStopButton({ graph, onStop }: { graph: Graph | undefined; onStop: () => void }) {
  const t = useWebT();
  const scoped = graph && (graph.launched > 0 || graph.liveDetails.some(entry => entry.parentThreadId !== graph.tree.key));
  const label = t(scoped ? "agents.graph.stopDirect" : "agents.stopAll");
  const button = <button type="button" aria-label={label} onClick={onStop}
    className="inline-flex size-[44px] shrink-0 items-center justify-center rounded-md text-muted-foreground hover:bg-accent hover:text-foreground focus-visible:ring-2">
    <AgentStopIcon size={12} />
  </button>;
  return scoped ? <Tooltip><TooltipTrigger render={button} /><TooltipPopup>{label}</TooltipPopup></Tooltip> : button;
}

export function HistoryPages({ graph }: { graph: Graph }) {
  const t = useWebT();
  if (!graph.held.length) return null;
  return <div className="max-h-28 shrink-0 overflow-auto border-b border-border px-3 py-1 text-xs">
    {graph.held.map(({ page, owner, name, load }) =>
      <button key={JSON.stringify([owner, page.subagents])} type="button" disabled={page.loading}
        className="block min-h-8 w-full truncate rounded-md px-2 text-start hover:bg-accent focus-visible:ring-2 focus-visible:ring-inset"
        onClick={event => {
          event.currentTarget.closest("section")?.querySelector<HTMLButtonElement>("[data-graph-back]")?.focus({ preventScroll: true });
          void load();
        }}>
        {name} · {t(page.subagents ? "chat.subagent" : "lineage.launched.title")} · {page.loading ? t("agents.surface.loading")
          : page.failed ? t("agents.surface.retryHistory") : t("lineage.showMore", { count: page.remaining })}
      </button>)}
  </div>;
}

// Measure the whole subtree of each child. Its card stays vertically centered even when siblings wrap.
function connectWorkers(svg: SVGSVGElement | null) {
  const list = svg?.nextElementSibling;
  if (!svg || !(list instanceof HTMLUListElement)) return;
  const rows = Array.from(list.children) as HTMLLIElement[];
  const draw = () => {
    const height = list.offsetHeight;
    if (!height) return;
    const ends = rows.map(row => (row.offsetTop + row.offsetHeight / 2) * 100 / height);
    ends.forEach((y, i) => svg.children[i]?.setAttribute("d", `M0 50 C48 50 52 ${y} 100 ${y}`));
  };
  draw();
  return observeResize(rows, draw);
}

interface Props {
  graph: Graph;
  providers: readonly ServerProviderEntry[];
  onSelect: (agent: AgentEntry) => void;
  onHistory: () => void;
  stop: ReactNode;
}

function WorkerCard({ row, root, providers, onSelect, graph, promoted }: Pick<Props, "graph" | "providers" | "onSelect"> & {
  row: Row; root: boolean; promoted: boolean;
}) {
  const t = useWebT();
  const { node, status, parent } = row;
  const { card, agent } = node;
  const sub = !root && isSubagent(card);
  const instance = card?.engine.providerInstanceId ?? agent?.providerInstanceId;
  const provider = providers.find(p => p.instanceId === instance) ?? null;
  const machine = card ? card.machine : graph.tree.card?.machine;
  const host = agent?.remotePeerLabel || (machine ? machine.name.trim() || machine.nodeId : graph.machine);
  const needs = status === "waiting" && (card ? cardNeedsYouCount(card) > 0 : agent?.needsYou);
  const kind = root ? t("agents.graph.root") : !sub ? t("lineage.launched.title")
    : card ? t("agents.detail.delegatedTask") : t("agents.detail.providerSubagent");
  const started = card?.activeRunStartedAt ? Date.parse(card.activeRunStartedAt) : agent?.createdAt ?? (status === "queued" && card?.createdAt ? Date.parse(card.createdAt) : null);
  const label = title(node);
  const content = <>
    <span className="flex flex-wrap items-center justify-between gap-1">
      <span className="inline-flex min-w-0 items-center gap-1.5">
        <span aria-hidden><V1AgentProviderIcon provider={provider} driver={provider?.driver ?? agent?.driver ?? instance ?? null} /></span>
        {sub && <span className="worker-sub">{t("agents.graph.badge")}</span>}
        <span>{kind}</span>
      </span>
      <span className="inline-flex items-center gap-1" data-worker-status={needs ? "needs" : status}>
        <i aria-hidden />{needs ? t("agents.status.needsYou") : lineageStatusLabel(status, t)}
      </span>
    </span>
    <span className="line-clamp-2 text-sm leading-snug font-semibold wrap-anywhere text-(--fg-primary)">{label}</span>
    {promoted && <span className="truncate">{t("lineage.labelTitle", { label: t("thread.parentFallbackTitle"), title: title(parent) })}</span>}
    {(host || started !== null || agent?.durationMs != null) && <span className="flex items-center gap-2">
      {host && <span className="min-w-0 truncate rounded bg-foreground/5 px-1.5 py-0.5">{host}</span>}
      <span className="ms-auto shrink-0 font-mono"><V1AgentTimeLabel startedAt={started ?? (agent?.durationMs != null ? 0 : null)}
        endedAt={started === null ? agent?.durationMs ?? null : null} live={status === "running" || status === "waiting" || status === "queued"} /></span>
    </span>}
  </>;
  if (root) return <div className="worker-card" data-worker="root">{content}</div>;
  if (!agent) return null;
  const button = <button type="button" className="worker-card" data-worker={sub ? "sub" : "launch"}
    aria-description={[kind, needs ? t("agents.status.needsYou") : lineageStatusLabel(status, t), host].filter(Boolean).join(" · ")}
    aria-label={sub ? t("agents.detailsFor", { name: label }) : t("lineage.launched.openAria", { title: label })}
    onClick={() => onSelect(agent)}>{content}</button>;
  return <Tooltip><TooltipTrigger render={button} /><TooltipPopup>{label}</TooltipPopup></Tooltip>;
}

export function WorkerGraph({ graph, providers, onSelect, onHistory, stop }: Props) {
  const t = useWebT();
  const [onlySubs, setOnlySubs] = useState(false);
  const { tree, launched, history, held } = graph, subs = graph.liveDetails.length;
  const count = launched + subs;
  const hidden = history.length - count + held.reduce((sum, { page }) => sum + page.remaining, 0);
  const rows = onlySubs ? graph.subs : graph.active;
  function branch(row: Row, visibleParent: WorkerNode): ReactNode {
    const { node, children } = row;
    return <>
      <WorkerCard row={row} graph={graph} providers={providers} onSelect={onSelect} root={node === tree} promoted={row.parent.key !== visibleParent.key} />
      {children.length > 0 && <div className="worker-branches">
        <svg aria-hidden key={JSON.stringify(children.map(child => child.node.key))} ref={connectWorkers}
          viewBox="0 0 100 100" preserveAspectRatio="none" fill="none" stroke="currentColor" strokeWidth="1.5">
          {children.map(child => <path key={child.node.key} opacity={child.parent.key === node.key ? 1 : 0.45} vectorEffect="non-scaling-stroke"
            {...(isSubagent(child.node.card) ? { stroke: "var(--signal-unread)", strokeDasharray: "5 4" } : {})} />)}
        </svg>
        <ul aria-label={title(node)} className="relative m-0 list-none p-0">
          {children.map(child => <li key={child.node.key} className="flex items-center py-2">{branch(child, node)}</li>)}
        </ul>
      </div>}
    </>;
  }
  return <div data-worker-graph="" className="flex h-full min-h-0 min-w-0 flex-col text-xs text-(--fg-muted)">
    <header className="flex flex-wrap items-center justify-between gap-2 border-b border-border px-3 py-2">
      <div className="flex flex-wrap items-center gap-x-2 gap-y-1" role="status">
        <span className="inline-flex items-center gap-1.5 font-semibold text-(--fg-primary)">
          <i aria-hidden className="worker-live" />{t("agents.graph.live")}
          <span className="worker-count rounded px-1.5 py-0.5 tabular-nums">{count}</span>
        </span>
        <span className="tabular-nums">{t("agents.graph.breakdown", { launched, subs })}</span>
      </div>
      <div className="flex min-w-0 items-center gap-1">
        <div role="group" aria-label={t("agents.filterAria")} className="goat2-segmented" data-size="lg">
          <button type="button" className="goat2-segment" aria-pressed={!onlySubs} onClick={() => setOnlySubs(false)}>{t("agents.graph.all")}</button>
          <button type="button" className="goat2-segment" aria-pressed={onlySubs} onClick={() => setOnlySubs(true)}>{t("agents.graph.subs")}</button>
        </div>
        {stop}
      </div>
    </header>
    <div className="flex flex-wrap items-center gap-x-4 gap-y-1 border-b border-border px-3 py-1.5">
      <span className="inline-flex items-center gap-1.5"><i aria-hidden className="worker-line" />{t("agents.graph.launch")}</span>
      <span className="inline-flex items-center gap-1.5"><i aria-hidden className="worker-line worker-dashed" />{t("agents.graph.legend")}</span>
      <button type="button" data-worker-history="" className="ms-auto min-h-8 rounded-md px-1 tabular-nums hover:bg-accent focus-visible:ring-2" onClick={onHistory}>
        {hidden > 0 ? t("agents.graph.hidden", { count: hidden }) : t("agents.graph.history")} ›
      </button>
    </div>
    <div className="worker-well min-h-0 flex-1 overflow-auto overscroll-contain p-3" tabIndex={0} aria-label={t("agents.graph.live")}>
      {rows.length > 0 ? <div className="mx-auto flex min-h-full w-max items-center">
        {branch({ node: tree, parent: tree, status: tree.card ? cardLineageStatus(tree.card) : "idle", children: rows }, tree)}
      </div> : <div className="flex min-h-full flex-col items-center justify-center gap-3 text-center">
        <p role="status">{t(onlySubs ? "agents.graph.noSubs" : "agents.graph.empty")}</p>
        <button type="button" className="min-h-9 rounded-(--radius-control) bg-(--surface-row-active) px-3 font-medium text-(--fg-primary) hover:bg-accent focus-visible:ring-2" onClick={onHistory}>{t("agents.graph.history")}</button>
      </div>}
    </div>
  </div>;
}
