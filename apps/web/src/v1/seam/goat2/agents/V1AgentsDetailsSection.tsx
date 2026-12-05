// GOAT 2 adaptation of v1 ThreadRelationshipsControl.tsx:108-274, 420-520, 624-708, 760-994
// and ThreadRelationshipIcon.tsx:11-107. Renders Lineage · N running, parent/launchedBy links,
// live running agents (clicking opens focused in right panel), split-action Previous agents
// (left opens right panel, right count + chevron toggles inline list with pagination), and
// a folded Launched row with running/needs-you status and paginated inline expansion.
import { useEffect, useId, useState, useSyncExternalStore } from "react";
import type { ServerProviderEntry, ThreadCard } from "@goat2/contracts-rs";
import { useRightPanelStore } from "../../../rightPanelStore";
import { rightPanelThreadRef } from "../rightPanel/V1ThreadRightPanel";
import { useCloseThreadDetails } from "../details/V1ThreadDetailsPopover";
import { useOptionalHostClient } from "../../../../host/HostProvider";
import { newId, type HostClient } from "../../../../host/client.ts";
import type { LogLine } from "../../../../host/wire.ts";
import { matchesThreadParent, resolveLauncherOwnerKey, threadKey } from "../../../../host/threadIdentity.ts";
import { useWebT, type WebTranslationKey } from "../../../../i18n/index.ts";

type Translate = ReturnType<typeof useWebT>;
import { useProviderEntries } from "../../../../providers/context";
import { useAgents } from "../../../../agents/useAgents";
import { agentName as agentTitleName } from "../../../../agents/agentTitle";
import type { AgentEntry } from "../../../../agents/model";
import { isFailedStartHold } from "../../../../host/cardSelectors.ts";
import { V1AgentProviderIcon } from "./V1AgentInlineRow";
import { V1AgentTimeLabel } from "./V1AgentTimeLabel";
import { ThreadDetailsSection } from "../../../components/chat/ThreadDetailsSection";
import { ThreadDetailsControl } from "../../../components/chat/ThreadDetailsControl";
import { SectionHeaderStatus } from "../../../components/ui/collapsible-section-header";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../../../components/ui/tooltip";
import {
  THREAD_DETAILS_PANEL_CHEVRON_CLASS,
  THREAD_DETAILS_PANEL_ICON_CLASS,
  THREAD_DETAILS_PANEL_LABEL_CLASS,
  THREAD_DETAILS_PANEL_ROW_CONTENT_CLASS,
  THREAD_DETAILS_PANEL_SPLIT_GROUP_CLASS,
  THREAD_DETAILS_PANEL_SPLIT_SEPARATOR_CLASS,
} from "../../../components/chat/threadDetailsPanelStyles";
import {
  ArrowRightIcon,
  BotIcon,
  ChevronRightIcon,
  CornerLeftUpIcon,
  PlusIcon,
  RocketIcon,
} from "../../../components/solar";
import { cn } from "../../../lib/utils";

const THREAD_LINEAGE_INITIAL_COUNT = 6;
const THREAD_LINEAGE_PAGE_COUNT = 12;
const NO_SUBSCRIBE = () => () => {};
const EMPTY_LINES: LogLine[] = [];
type MergeRequest = { requestId: string; target: string; runId: string };
const uncertainMerges = new WeakMap<HostClient, Map<string, MergeRequest>>();

function MergeBackControl({ threadId, card, onOpen }: {
  threadId: string;
  card: ThreadCard;
  onOpen: (id: string) => void;
}) {
  const client = useOptionalHostClient();
  const t = useWebT();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const view = useSyncExternalStore(
    client?.subscribe ?? NO_SUBSCRIBE,
    () => client?.getSnapshot().state.threads[threadId] ?? null,
    () => null,
  );
  const lines = view?.lines ?? EMPTY_LINES;
  const completed = lines.findLast(line => line.type === "run.finished" && line.outcome === "completed");
  const lastStarted = lines.findLast(line => line.type === "run.started");
  const running = card.activeRunId || (lastStarted?.type === "run.started" &&
    !lines.some(line => line.type === "run.finished" && line.runId === lastStarted.runId));
  const runId = !running && completed?.type === "run.finished" ? completed.runId : null;
  const target = card.forkedFrom ? threadKey(card.forkedFrom.threadId, card.machine) : null;
  const requestScope = JSON.stringify([threadId, card.epoch, target, card.forkedFrom?.epoch]);
  const pending = client && uncertainMerges.get(client)?.get(requestScope);

  useEffect(() => {
    if (client && !running && !completed && view?.caughtUp && view.hasOlder && !view.pageReqId && !view.pageError) {
      client.readOlder(threadId);
    }
  }, [client, completed, running, threadId, view?.caughtUp, view?.hasOlder, view?.pageReqId, view?.pageError]);

  if (!target) return null;
  const merge = async () => {
    if (!client || busy) return;
    const requests = uncertainMerges.get(client) ?? new Map<string, MergeRequest>();
    const prior = requests.get(requestScope);
    const request = prior ?? (runId ? { requestId: newId(), target, runId } : null);
    if (!request) return;
    requests.set(requestScope, request);
    uncertainMerges.set(client, requests);
    setBusy(true);
    setError(null);
    try {
      const result = await client.command({
        type: "merge_back", threadId, targetThreadId: request.target, runId: request.runId,
      }, request.requestId);
      if (result.ok) {
        requests.delete(requestScope);
        onOpen(request.target);
      } else {
        const uncertain = result.error?.code === "unknown_outcome" || result.error?.reason === "unknown_outcome";
        if (!uncertain && !(prior && result.error?.reason === "not_connected")) requests.delete(requestScope);
        setError(result.error?.message ?? t("lineage.mergeFailed"));
      }
    } catch {
      setError(t("lineage.mergeFailed"));
    } finally {
      setBusy(false);
    }
  };
  return <div>
    <ThreadDetailsControl size="sm" variant="ghost" part="row" disabled={busy || !client || (!runId && !pending)} onClick={() => void merge()}>
      {t("lineage.mergeBack")}
    </ThreadDetailsControl>
    {error && <p role="alert">{error}</p>}
  </div>;
}

// Owner 2026-12-04 (docs/parity/failed-marks.md): failed rows sink to the bottom and the "N failed" counts name only
// failures the person has not read. GOAT 1 orders lineage newest first with no status rank (threadRelationships.ts:230-255)
// and keeps running agents in their own list above Previous agents (ThreadRelationshipsControl.tsx:478-505).
function previousAgentRank(agent: AgentEntry): number {
  if (agent.needsYou) return 0;
  return agent.lifecycle === "failed" ? 2 : 1;
}

/** Previous agents: needs you, then done and stopped, then failed; newest first within each. */
function comparePreviousAgents(a: AgentEntry, b: AgentEntry): number {
  const rank = previousAgentRank(a) - previousAgentRank(b);
  if (rank !== 0) return rank;
  const time = (b.updatedAt ?? -Infinity) - (a.updatedAt ?? -Infinity);
  if (time) return time;
  return a.key < b.key ? -1 : a.key > b.key ? 1 : 0;
}

/** Running agents: needs you first, then running before queued, oldest start first (as the Agents list). */
function compareActiveAgents(a: AgentEntry, b: AgentEntry): number {
  const rank = (agent: AgentEntry) => (agent.needsYou ? 0 : agent.lifecycle === "running" ? 1 : 2);
  const diff = rank(a) - rank(b);
  if (diff !== 0) return diff;
  const time = (a.createdAt ?? Infinity) - (b.createdAt ?? Infinity);
  if (time) return time;
  return a.key < b.key ? -1 : a.key > b.key ? 1 : 0;
}

/** Defensive shape for ThreadCard.launchedBy (added by a sibling lane without requiring a contract bump here). */
interface CardLaunchedBy {
  readonly threadId: string;
  readonly title?: string | null | undefined;
  readonly threadTitle?: string | null | undefined;
  readonly kind?: string | null | undefined;
  readonly via?: string | null | undefined;
  readonly environmentId?: string | null | undefined;
  readonly environmentLabel?: string | null | undefined;
}

type ThreadCardWithLauncher = ThreadCard & {
  readonly launchedBy?: CardLaunchedBy | null | undefined;
};

interface LaunchedRow {
  readonly threadId: string;
  readonly title: string;
  readonly status: string;
  readonly updatedAt: string;
  /** The person has not read this thread (host card.unread): a failure still counts in the header. */
  readonly unread: boolean;
}

function readRawLaunchedBy(card: ThreadCard): CardLaunchedBy | null {
  const raw = (card as ThreadCardWithLauncher).launchedBy;
  if (!raw || typeof raw.threadId !== "string" || raw.threadId.length === 0) return null;
  return raw;
}

function readLaunchedBy(card: ThreadCard): CardLaunchedBy | null {
  const raw = readRawLaunchedBy(card);
  if (!raw || raw.via === "delegate_task") return null;
  return raw;
}

function readDelegatedFrom(card: ThreadCard): CardLaunchedBy | null {
  if (card.parent !== null) return null;
  const raw = readRawLaunchedBy(card);
  if (!raw || raw.via !== "delegate_task") return null;
  if (raw.kind !== undefined && raw.kind !== null && raw.kind !== "launch") return null;
  return raw;
}

function isChildOfCard(candidate: ThreadCard, parentThreadId: string, parentCard: ThreadCard, cards: Readonly<Record<string, ThreadCard>>): boolean {
  return matchesThreadParent(candidate, parentThreadId, cards, { parentCard, matchMode: "direct_or_delegated" });
}

function peerLabelOf(card: ThreadCard): string | null {
  const name = card.machine?.name?.trim();
  if (name) return name;
  const nodeId = card.machine?.nodeId?.trim();
  return nodeId || null;
}

// GOAT 1 1:1 (launchFold.ts:74-95, threadLaunchState.ts:55-85): only a top-level thread whose launchedBy names this
// thread is "Launched"; a child with card.parent is a task.create subagent and counts under the agents rows instead.
function isLaunchedThreadOf(candidate: ThreadCard, parentThreadId: string, parentCard: ThreadCard, cards: Readonly<Record<string, ThreadCard>>): boolean {
  return candidate.archivedAt === null && matchesThreadParent(candidate, parentThreadId, cards, { parentCard, matchMode: "launched_non_delegated" });
}

function cardLineageStatus(card: ThreadCard): string {
  if (card.fenced !== undefined && card.fenced !== null) return "failed";
  if (card.workspace?.preparation === "failed") return "failed";
  if (card.status === "failed") return "failed";
  if (isFailedStartHold(card)) return "failed";
  if (card.status === "needs_you" || card.needsYou !== null) return "waiting";
  if (card.activeRunId || card.status === "running") return "running";
  if (card.status === "queued") return "queued";
  if (card.latestRunOutcome === "failed") return "failed";
  if (card.latestRunOutcome === "interrupted") return "interrupted";
  if (card.latestRunOutcome === "completed" || card.latestAnswerExcerpt.length > 0) return "completed";
  return "idle";
}

function lineageStatusLabel(status: string, t: Translate): string {
  const key: WebTranslationKey = status === "running" ? "lineage.status.running"
    : status === "queued" ? "agents.status.queued"
    : status === "waiting" ? "agents.row.status.waiting"
    : status === "completed" ? "lineage.status.done"
    : status === "failed" ? "agents.status.failed"
    : status === "interrupted" ? "agents.status.stopped"
    : "agents.row.status.idle";
  return t(key);
}

function lineageStatusDotClass(status: string): string {
  if (status === "running" || status === "queued" || status === "waiting") return "bg-info";
  if (status === "failed") return "bg-destructive";
  if (status === "completed") return "bg-success";
  return "bg-muted-foreground/45";
}

function StatusBadgedIcon({
  icon: Icon,
  status,
}: {
  readonly icon: typeof RocketIcon;
  readonly status: string | null;
}) {
  const t = useWebT();
  const badge = (
    <span className="relative inline-flex size-4 shrink-0 items-center justify-center">
      <Icon aria-hidden className={THREAD_DETAILS_PANEL_ICON_CLASS} />
      {status !== null ? (
        <span
          aria-hidden="true"
          data-lineage-status-dot={status}
          className={cn(
            "absolute -right-1 -bottom-1 size-2 rounded-full border-2 border-card",
            lineageStatusDotClass(status),
          )}
        />
      ) : null}
    </span>
  );
  if (status === null) return badge;
  // The status dot names itself on hover (owner 2026-12-04: every colored mark says what it is).
  return (
    <Tooltip>
      <TooltipTrigger delay={200} render={badge} />
      <TooltipPopup side="top">{lineageStatusLabel(status, t)}</TooltipPopup>
    </Tooltip>
  );
}

function ShowMoreRow({ hiddenCount, onShowMore }: { readonly hiddenCount: number; readonly onShowMore: () => void }) {
  const t = useWebT();
  if (hiddenCount <= 0) return null;
  return (
    <button
      type="button"
      onClick={onShowMore}
      className={cn(
        "flex h-8 w-full cursor-pointer items-center rounded-lg text-sm font-medium text-muted-foreground/70 hover:bg-black/[0.055] hover:text-foreground/80 dark:hover:bg-white/[0.075]",
        THREAD_DETAILS_PANEL_ROW_CONTENT_CLASS,
      )}
    >
      <PlusIcon aria-hidden className="size-4 shrink-0" />
      <span>{t("lineage.showMore", { count: Math.min(hiddenCount, THREAD_LINEAGE_PAGE_COUNT) })}</span>
    </button>
  );
}

function launchedRowPriority(status: string): number {
  if (status === "waiting") return 0;
  if (status === "running") return 1;
  if (status === "queued") return 2;
  // Failed launched threads sink to the bottom (owner 2026-12-04).
  if (status === "failed") return 4;
  return 3;
}

function compareLaunchedRows(a: LaunchedRow, b: LaunchedRow): number {
  const rankDiff = launchedRowPriority(a.status) - launchedRowPriority(b.status);
  if (rankDiff !== 0) return rankDiff;
  return Date.parse(b.updatedAt) - Date.parse(a.updatedAt);
}

function LaunchedThreadGroup({
  threadId,
  rows,
  onOpenThread,
}: {
  readonly threadId: string;
  readonly rows: readonly LaunchedRow[];
  readonly onOpenThread: (threadId: string) => void;
}) {
  const launchedListId = useId();
  const t = useWebT();
  const [prevThreadId, setPrevThreadId] = useState(threadId);
  const [expanded, setExpanded] = useState(false);
  const [visibleCount, setVisibleCount] = useState(THREAD_LINEAGE_INITIAL_COUNT);
  if (threadId !== prevThreadId) {
    setPrevThreadId(threadId);
    setExpanded(false);
    setVisibleCount(THREAD_LINEAGE_INITIAL_COUNT);
  }
  if (rows.length === 0) return null;
  const waitingCount = rows.filter((row) => row.status === "waiting").length;
  const runningCount = rows.filter((row) => row.status === "running" || row.status === "queued").length;
  // Only failures not read yet: once read they stay listed (at the bottom, labelled Failed) without a red count.
  const failedCount = rows.filter((row) => row.status === "failed" && row.unread).length;
  const doneCount = rows.filter((row) => row.status === "completed").length;
  const summaryDotStatus =
    waitingCount > 0 ? "waiting" : runningCount > 0 ? "running" : failedCount > 0 ? "failed" : null;
  const showDoneBadge = doneCount > 0 && waitingCount === 0 && failedCount === 0;
  const summaryParts: string[] = [];
  if (waitingCount > 0) summaryParts.push(t("agents.chip.needYou", { count: waitingCount }));
  if (runningCount > 0) summaryParts.push(t("agents.chip.running", { count: runningCount }));
  if (failedCount > 0) summaryParts.push(t("agents.summary.failed", { count: failedCount }));
  if (showDoneBadge) summaryParts.push(t("lineage.doneCount", { count: doneCount }));
  summaryParts.push(t("lineage.totalCount", { count: rows.length }));
  const summarySuffix = summaryParts.join(", ");
  const visibleRows = rows.slice(0, visibleCount);
  const hiddenCount = rows.length - visibleRows.length;
  return (
    <div data-lineage-launched-group="">
      <ThreadDetailsControl
        size="sm"
        variant="ghost"
        part="row"
        aria-expanded={expanded}
        aria-controls={expanded ? launchedListId : undefined}
        aria-label={
          expanded
            ? t("lineage.launched.collapseAria", { summary: summarySuffix })
            : t("lineage.launched.expandAria", { summary: summarySuffix })
        }
        data-lineage-launched-toggle=""
        className={cn(expanded && "bg-black/[0.035] dark:bg-white/[0.08]")}
        onClick={() => setExpanded((prev) => !prev)}
      >
        <StatusBadgedIcon icon={RocketIcon} status={summaryDotStatus} />
        <span className={cn(THREAD_DETAILS_PANEL_LABEL_CLASS, "min-w-0 flex-1 truncate")}>
          {t("lineage.launched.title")}
        </span>
        {waitingCount > 0 ? (
          <span className="inline-flex shrink-0 items-center gap-1 text-2xs tabular-nums text-info">
            <NeedsYouDot />
            <span>{t("agents.chip.needYou", { count: waitingCount })}</span>
          </span>
        ) : null}
        {runningCount > 0 ? (
          <span className="shrink-0 text-2xs tabular-nums text-info">
            {t("agents.chip.running", { count: runningCount })}
          </span>
        ) : null}
        {failedCount > 0 ? <SectionHeaderStatus>{t("agents.summary.failed", { count: failedCount })}</SectionHeaderStatus> : null}
        {showDoneBadge ? (
          <span className="shrink-0 text-2xs tabular-nums text-muted-foreground">
            {t("lineage.doneCount", { count: doneCount })}
          </span>
        ) : null}
        <span className="shrink-0 text-xs font-normal tabular-nums text-muted-foreground">
          {rows.length}
        </span>
        <ChevronRightIcon
          aria-hidden
          className={cn(
            THREAD_DETAILS_PANEL_CHEVRON_CLASS,
            "transition-transform duration-150 motion-reduce:transition-none",
            expanded && "rotate-90",
          )}
        />
      </ThreadDetailsControl>
      {expanded ? (
        <div id={launchedListId} data-lineage-launched-list="" className="mt-0.5 pl-2">
          <ul
            aria-label={t("sidebar.launch.listAria")}
            className="scrollbar-on-hover m-0 max-h-[13.5rem] list-none overflow-x-hidden overflow-y-auto p-0"
          >
            {visibleRows.map((row) => (
              <li key={row.threadId} className="group relative flex h-8 items-center rounded-lg">
                <ThreadDetailsControl
                  size="sm"
                  variant="ghost"
                  part="row"
                  aria-label={t("lineage.launched.openAria", { title: row.title })}
                  onClick={() => onOpenThread(row.threadId)}
                >
                  <StatusBadgedIcon icon={RocketIcon} status={row.status} />
                  <span className="min-w-0 flex-1">
                    <span className="block truncate text-left text-sm font-medium leading-4 text-foreground/85">
                      {row.title}
                    </span>
                  </span>
                  <ArrowRightIcon
                    aria-hidden
                    className="size-3 shrink-0 text-muted-foreground opacity-0 transition-opacity group-hover:opacity-100"
                  />
                  <span
                    className={cn(
                      "shrink-0 text-2xs",
                      row.status === "failed" ? "text-destructive" : "text-muted-foreground",
                    )}
                  >
                    {lineageStatusLabel(row.status, t)}
                  </span>
                </ThreadDetailsControl>
              </li>
            ))}
          </ul>
          <ShowMoreRow
            hiddenCount={hiddenCount}
            onShowMore={() => setVisibleCount((count) => count + THREAD_LINEAGE_PAGE_COUNT)}
          />
        </div>
      ) : null}
    </div>
  );
}

function NeedsYouDot() {
  return (
    <span
      aria-hidden="true"
      data-needs-you-dot=""
      className="inline-block size-1.5 shrink-0 rounded-full bg-info"
    />
  );
}

function agentLineageStatus(agent: AgentEntry): string {
  if (agent.needsYou) return "waiting";
  switch (agent.lifecycle) {
    case "running":
      return "running";
    case "queued":
      return "queued";
    case "done":
      return "completed";
    case "failed":
      return "failed";
    case "interrupted":
      return "interrupted";
    default:
      return "idle";
  }
}

function cardToFallbackAgentEntry(child: ThreadCard, parentThreadId: string): AgentEntry {
  const archived = child.archivedAt !== null;
  const activeRunId = child.activeRunId ?? null;
  const failedStart = !archived && isFailedStartHold(child);
  const status = archived
    ? child.latestRunOutcome ?? "unknown"
    : activeRunId
      ? "running"
      : failedStart
        ? "failed"
        : child.status === "needs_you"
          ? "unknown"
          : child.status === "idle"
            ? child.latestRunOutcome ?? "unknown"
            : child.status;
  let lifecycle: AgentEntry["lifecycle"];
  switch (status) {
    case "queued":
      lifecycle = "queued";
      break;
    case "pending":
    case "running":
    case "waiting":
    case "needs_you":
      lifecycle = "running";
      break;
    case "completed":
      lifecycle = "done";
      break;
    case "failed":
      lifecycle = "failed";
      break;
    case "cancelled":
    case "interrupted":
    case "interrupted_by_restart":
    case "stopped_by_person":
      lifecycle = "interrupted";
      break;
    default:
      lifecycle = "unknown";
      break;
  }
  const updatedMs = Date.parse(child.updatedAt);
  const remotePeerLabel = readDelegatedFrom(child) !== null ? peerLabelOf(child) : null;
  return {
    key: `thread:${threadKey(child.id, child.machine)}`,
    origin: "app_owned",
    parentThreadId,
    childThreadId: child.id,
    viewThreadId: threadKey(child.id, child.machine),
    itemId: null,
    runId: activeRunId,
    driver: child.engine.providerInstanceId || null,
    subagentId: null,
    title: child.title,
    task: null,
    providerInstanceId: child.engine.providerInstanceId,
    model: child.engine.modelSelection.model,
    effort: null,
    lifecycle,
    needsYou: !archived && !failedStart && (child.needsYou !== null || child.status === "needs_you"),
    createdAt: null,
    updatedAt: Number.isFinite(updatedMs) ? updatedMs : null,
    summary: child.latestAnswerExcerpt || null,
    canOpen: true,
    canStop: !archived && !child.fenced && Boolean(activeRunId),
    canOpenDetail: true,
    ...(remotePeerLabel ? { remotePeerLabel } : {}),
  };
}

function AgentPeerPill({ label }: { readonly label: string | null | undefined }) {
  if (!label) return null;
  return (
    <span
      data-agent-peer-pill=""
      className="inline-flex max-w-24 shrink-0 items-center truncate rounded-full border border-border/60 bg-muted/50 px-1.5 py-0.5 text-[10px] font-normal leading-none text-muted-foreground"
    >
      {label}
    </span>
  );
}

function ActiveAgentRow({
  agent,
  index,
  provider,
  onSelect,
}: {
  readonly agent: AgentEntry;
  readonly index: number;
  readonly provider: ServerProviderEntry | null;
  readonly onSelect: () => void;
}) {
  const t = useWebT();
  const name = agentTitleName(agent, index);
  const driver = provider?.driver ?? agent.driver ?? agent.providerInstanceId ?? null;
  const dotStatus = agent.needsYou ? "waiting" : agent.lifecycle === "queued" ? "queued" : "running";
  return (
    <li className="group relative flex h-8 items-center rounded-lg" data-lineage-active-agent={agent.key}>
      <ThreadDetailsControl
        size="sm"
        variant="ghost"
        part="row"
        aria-label={t("lineage.openRunningAgentAria", { name })}
        onClick={onSelect}
      >
        <span className="relative inline-flex size-4 shrink-0 items-center justify-center">
          <V1AgentProviderIcon provider={provider} driver={driver} />
          <span
            aria-hidden="true"
            data-lineage-status-dot={dotStatus}
            className="absolute -right-1 -bottom-1 size-2 rounded-full border-2 border-card bg-info"
          />
        </span>
        <span className="flex min-w-0 flex-1 items-center gap-1.5">
          <span className="min-w-0 truncate text-left text-sm font-medium leading-4 text-foreground/85">
            {name}
          </span>
          <AgentPeerPill label={agent.remotePeerLabel} />
        </span>
        {agent.needsYou ? (
          <span className="inline-flex shrink-0 items-center gap-1 text-2xs text-info">
            <NeedsYouDot />
            <span>{t("agents.status.needsYou")}</span>
          </span>
        ) : agent.lifecycle === "running" && agent.createdAt !== null ? (
          <span className="shrink-0 text-2xs font-normal tabular-nums text-muted-foreground">
            <V1AgentTimeLabel startedAt={agent.createdAt} live />
          </span>
        ) : (
          <span className="shrink-0 text-2xs text-muted-foreground">
            {t(agent.lifecycle === "queued" ? "agents.status.queued" : "lineage.status.running")}
          </span>
        )}
      </ThreadDetailsControl>
    </li>
  );
}

function PreviousAgentRow({
  agent,
  index,
  provider,
  onSelect,
}: {
  readonly agent: AgentEntry;
  readonly index: number;
  readonly provider: ServerProviderEntry | null;
  readonly onSelect: () => void;
}) {
  const t = useWebT();
  const name = agentTitleName(agent, index);
  const driver = provider?.driver ?? agent.driver ?? agent.providerInstanceId ?? null;
  const dotStatus = agentLineageStatus(agent);
  return (
    <li className="group relative flex h-8 items-center rounded-lg" data-lineage-previous-agent={agent.key}>
      <ThreadDetailsControl
        size="sm"
        variant="ghost"
        part="row"
        aria-label={t("lineage.openPreviousAgentAria", { name })}
        onClick={onSelect}
      >
        <span className="relative inline-flex size-4 shrink-0 items-center justify-center">
          <V1AgentProviderIcon provider={provider} driver={driver} />
          <span
            aria-hidden="true"
            data-lineage-status-dot={dotStatus}
            className={cn(
              "absolute -right-1 -bottom-1 size-2 rounded-full border-2 border-card",
              lineageStatusDotClass(dotStatus),
            )}
          />
        </span>
        <span className="flex min-w-0 flex-1 items-center gap-1.5">
          <span className="min-w-0 truncate text-left text-sm font-medium leading-4 text-foreground/85">
            {name}
          </span>
          <AgentPeerPill label={agent.remotePeerLabel} />
        </span>
        <ArrowRightIcon
          aria-hidden
          className="size-3 shrink-0 text-muted-foreground opacity-0 transition-opacity group-hover:opacity-100 group-focus-within:opacity-100"
        />
        {agent.needsYou ? (
          <span className="inline-flex shrink-0 items-center gap-1 text-2xs text-info">
            <NeedsYouDot />
            <span>{t("agents.status.needsYou")}</span>
          </span>
        ) : (
          <span
            className={cn(
              "shrink-0 text-2xs",
              agent.lifecycle === "failed" ? "text-destructive" : "text-muted-foreground",
            )}
          >
            {lineageStatusLabel(dotStatus, t)}
          </span>
        )}
      </ThreadDetailsControl>
    </li>
  );
}

export function V1AgentsDetailsSection({
  threadId,
  card,
  cards,
  onOpenThread,
  onClose,
}: {
  readonly threadId: string;
  readonly card: ThreadCard;
  readonly cards: Readonly<Record<string, ThreadCard>>;
  readonly onOpenThread: (threadId: string) => void;
  readonly onClose?: () => void;
}) {
  const closePopover = useCloseThreadDetails();
  const close = () => {
    onClose?.();
    closePopover();
  };
  const webT = useWebT();
  const client = useOptionalHostClient();
  const providers = useProviderEntries();
  const projection = useAgents(client, threadId);
  const previousListId = useId();
  const [prevThreadId, setPrevThreadId] = useState(threadId);
  const [activeVisibleCount, setActiveVisibleCount] = useState(THREAD_LINEAGE_INITIAL_COUNT);
  const [previousExpanded, setPreviousExpanded] = useState(false);
  const [previousVisibleCount, setPreviousVisibleCount] = useState(THREAD_LINEAGE_INITIAL_COUNT);
  if (threadId !== prevThreadId) {
    setPrevThreadId(threadId);
    setActiveVisibleCount(THREAD_LINEAGE_INITIAL_COUNT);
    setPreviousExpanded(false);
    setPreviousVisibleCount(THREAD_LINEAGE_INITIAL_COUNT);
  }

  const launchedRows: LaunchedRow[] = Object.values(cards)
    .filter((candidate) => isLaunchedThreadOf(candidate, threadId, card, cards))
    .map((candidate) => ({
      threadId: threadKey(candidate.id, candidate.machine),
      title: candidate.title || candidate.id,
      status: cardLineageStatus(candidate),
      updatedAt: candidate.updatedAt,
      unread: candidate.unread === true,
    }))
    .sort(compareLaunchedRows);

  const launchedIds = new Set(launchedRows.map((row) => row.threadId));

  const subagentEntries: AgentEntry[] = client
    ? projection.entries.filter((entry) => {
        const key = entry.viewThreadId ?? entry.childThreadId;
        return !(key !== null && launchedIds.has(key));
      })
    : [];
  const projectedChildIds = new Set(
    subagentEntries.map((entry) => entry.viewThreadId ?? entry.childThreadId).filter(Boolean),
  );
  for (const child of Object.values(cards)) {
    const childKey = threadKey(child.id, child.machine);
    if (
      isChildOfCard(child, threadId, card, cards) &&
      !launchedIds.has(childKey) &&
      !projectedChildIds.has(childKey)
    ) {
      subagentEntries.push(cardToFallbackAgentEntry(child, threadId));
      projectedChildIds.add(childKey);
    }
  }

  const activeAgents = subagentEntries
    .filter((entry) => entry.lifecycle === "running" || entry.lifecycle === "queued")
    .sort(compareActiveAgents);
  const previousAgents = subagentEntries
    .filter((entry) => entry.lifecycle !== "running" && entry.lifecycle !== "queued")
    .sort(comparePreviousAgents);

  const runningCount = activeAgents.filter((entry) => entry.lifecycle === "running").length;
  const previousCount = previousAgents.length;
  // A failure the person has read no longer shouts: an agent with its own thread follows that thread's read state, one
  // without (a native subagent) follows this thread's.
  const failureUnread = (entry: AgentEntry) => {
    const own = (entry.viewThreadId ? cards[entry.viewThreadId] : undefined) ?? (entry.childThreadId !== null ? cards[entry.childThreadId] : undefined);
    return (own ?? card).unread === true;
  };
  const failedCount = previousAgents.filter((entry) => entry.lifecycle === "failed" && failureUnread(entry)).length;
  const needsYouCount = previousAgents.filter((entry) => entry.needsYou).length;

  const parentRef = card.parent;
  const parentCardKey = parentRef ? threadKey(parentRef.threadId, card.machine) : null;
  const parentCard = parentCardKey ? cards[parentCardKey] : undefined;
  const delegatedFrom = readDelegatedFrom(card);
  const delegatedFromKey = delegatedFrom ? resolveLauncherOwnerKey(card, delegatedFrom, cards) : null;
  const delegatedFromCard = delegatedFromKey ? cards[delegatedFromKey] : undefined;
  const delegatedFromTitle =
    delegatedFromCard?.title ??
    delegatedFrom?.title ??
    delegatedFrom?.threadTitle ??
    delegatedFrom?.threadId ??
    "";
  const launchedBy = readLaunchedBy(card);
  const launchedByKey = launchedBy ? resolveLauncherOwnerKey(card, launchedBy, cards) : null;
  const showLaunchedBy = launchedByKey !== null && launchedByKey !== parentCardKey;
  const launcherCard = launchedByKey ? cards[launchedByKey] : undefined;
  const launcherTitle =
    launcherCard?.title ?? launchedBy?.title ?? launchedBy?.threadTitle ?? launchedBy?.threadId ?? "";
  const LauncherIcon = launchedBy?.kind === "promotion" ? CornerLeftUpIcon : RocketIcon;
  const launcherLabel = webT(launchedBy?.kind === "promotion" ? "lineage.promotedFrom" : "lineage.launchedBy");

  const visibleActiveAgents = activeAgents.slice(0, activeVisibleCount);
  const hiddenActiveCount = activeAgents.length - visibleActiveAgents.length;
  const visiblePreviousAgents = previousAgents.slice(0, previousVisibleCount);
  const hiddenPreviousCount = previousAgents.length - visiblePreviousAgents.length;

  const openThreadAndClose = (targetThreadId: string) => {
    onOpenThread(targetThreadId);
    close();
  };

  const openAgentAndClose = (agentKey?: string) => {
    useRightPanelStore.getState().openAgents(rightPanelThreadRef(threadId), agentKey);
    close();
  };

  if (!delegatedFrom && !showLaunchedBy && !parentRef && !card.forkedFrom && activeAgents.length === 0 && previousAgents.length === 0 && launchedRows.length === 0) return null;

  return (
    <ThreadDetailsSection
      headingId="thread-details-lineage-heading"
      title={runningCount > 0 ? webT("lineage.titleRunning", { count: runningCount }) : webT("lineage.title")}
      actions={
        subagentEntries.length > 0 ? (
          <button
            type="button"
            data-lineage-open-agents=""
            aria-label={webT("lineage.openAgentsAria")}
            onClick={() => openAgentAndClose()}
            className="inline-flex cursor-pointer items-center gap-1 rounded px-1.5 py-0.5 text-2xs font-medium text-muted-foreground hover:bg-black/[0.055] hover:text-foreground dark:hover:bg-white/[0.075]"
          >
            {webT("agents.surfaceAria")}
          </button>
        ) : undefined
      }
      data-thread-relationships-panel=""
    >
      {card.forkedFrom && <MergeBackControl threadId={threadId} card={card} onOpen={openThreadAndClose} />}
      {delegatedFrom ? (
        <ul aria-label={webT("agents.delegatedFromFallback")} data-lineage-delegated-from="" className="m-0 list-none p-0">
          <li className="group relative flex items-center rounded-lg">
            <ThreadDetailsControl
              size="sm"
              variant="ghost"
              part="row"
              multiline
              disabled={!delegatedFromCard}
              title={!delegatedFromCard ? webT("lineage.relatedUnavailable") : undefined}
              aria-label={delegatedFromCard ? webT("agents.delegatedFromAria", { title: delegatedFromTitle }) : webT("lineage.unavailableAria", { label: webT("agents.delegatedFromAria", { title: delegatedFromTitle }) })}
              onClick={() => delegatedFromCard && openThreadAndClose(threadKey(delegatedFromCard.id, delegatedFromCard.machine))}
            >
              <StatusBadgedIcon
                icon={CornerLeftUpIcon}
                status={delegatedFromCard ? cardLineageStatus(delegatedFromCard) : null}
              />
              <span className="min-w-0 flex-1 text-left">
                <span className="block text-2xs text-muted-foreground">{webT("agents.delegatedFrom")}</span>
                <span className="block truncate text-sm font-medium leading-4 text-foreground/85">
                  {delegatedFromTitle}
                </span>
                {delegatedFrom.environmentLabel ? (
                  <span className="block truncate text-2xs text-muted-foreground">
                    {delegatedFrom.environmentLabel}
                  </span>
                ) : null}
              </span>
              <ArrowRightIcon
                aria-hidden
                className="size-3 shrink-0 text-muted-foreground opacity-0 transition-opacity group-hover:opacity-100"
              />
            </ThreadDetailsControl>
          </li>
        </ul>
      ) : null}

      {showLaunchedBy && launchedBy ? (
        <ul aria-label={webT("lineage.launcherAria")} className="m-0 list-none p-0">
          <li className="group relative flex items-center rounded-lg">
            <ThreadDetailsControl
              size="sm"
              variant="ghost"
              part="row"
              multiline
              disabled={!launcherCard}
              title={!launcherCard ? webT("lineage.relatedUnavailable") : undefined}
              aria-label={launcherCard ? webT("lineage.labelTitle", { label: launcherLabel, title: launcherTitle }) : webT("lineage.unavailableAria", { label: webT("lineage.labelTitle", { label: launcherLabel, title: launcherTitle }) })}
              onClick={() => launcherCard && openThreadAndClose(threadKey(launcherCard.id, launcherCard.machine))}
            >
              <LauncherIcon aria-hidden className={THREAD_DETAILS_PANEL_ICON_CLASS} />
              <span className="min-w-0 flex-1 text-left">
                <span className="block text-2xs text-muted-foreground">{launcherLabel}</span>
                <span className="block truncate text-sm font-medium leading-4 text-foreground/85">
                  {launcherTitle}
                </span>
                {(launchedBy.environmentLabel ?? (launcherCard ? peerLabelOf(launcherCard) : null)) ? (
                  <span className="block truncate text-2xs text-muted-foreground">
                    {launchedBy.environmentLabel ?? (launcherCard ? peerLabelOf(launcherCard) : null)}
                  </span>
                ) : null}
              </span>
              <ArrowRightIcon
                aria-hidden
                className="size-3 shrink-0 text-muted-foreground opacity-0 transition-opacity group-hover:opacity-100"
              />
            </ThreadDetailsControl>
          </li>
        </ul>
      ) : null}

      {parentRef ? (
        <ul aria-label={webT("thread.parentFallbackTitle")} className="m-0 list-none p-0">
          <li className="group relative flex h-8 items-center rounded-lg">
            <ThreadDetailsControl
              size="sm"
              variant="ghost"
              part="row"
              disabled={!parentCard}
              title={!parentCard ? webT("lineage.relatedUnavailable") : undefined}
              aria-label={parentCard ? webT("lineage.openParentAria", { title: parentCard.title }) : webT("lineage.unavailableAria", { label: webT("lineage.openParentAria", { title: webT("thread.parentFallbackTitle") }) })}
              onClick={() => parentCardKey && openThreadAndClose(parentCardKey)}
            >
              <StatusBadgedIcon
                icon={CornerLeftUpIcon}
                status={parentCard ? cardLineageStatus(parentCard) : null}
              />
              <span className="min-w-0 flex-1">
                <span className="block truncate text-left text-sm font-medium leading-4 text-foreground/85">
                  {parentCard?.title ?? webT("thread.parentFallbackTitle")}
                </span>
              </span>
              <ArrowRightIcon
                aria-hidden
                className="size-3 shrink-0 text-muted-foreground opacity-0 transition-opacity group-hover:opacity-100"
              />
            </ThreadDetailsControl>
          </li>
        </ul>
      ) : null}

      {activeAgents.length > 0 ? (
        <div data-lineage-active-agents="">
          <ul
            aria-label={webT("lineage.runningAgents")}
            className="scrollbar-on-hover m-0 max-h-[13.5rem] list-none overflow-x-hidden overflow-y-auto p-0"
          >
            {visibleActiveAgents.map((agent, index) => (
              <ActiveAgentRow
                key={agent.key}
                agent={agent}
                index={index}
                provider={
                  providers?.find((candidate) => candidate.instanceId === agent.providerInstanceId) ??
                  null
                }
                onSelect={() => openAgentAndClose(agent.key)}
              />
            ))}
          </ul>
          <ShowMoreRow
            hiddenCount={hiddenActiveCount}
            onShowMore={() => setActiveVisibleCount((count) => count + THREAD_LINEAGE_PAGE_COUNT)}
          />
        </div>
      ) : null}

      {previousAgents.length > 0 ? <div data-lineage-previous-group="">
        <div
          role="group"
          aria-label={webT("lineage.previousAgents")}
          className={cn(
            THREAD_DETAILS_PANEL_SPLIT_GROUP_CLASS,
            previousExpanded && "bg-black/[0.035] dark:bg-white/[0.08]",
          )}
        >
          <ThreadDetailsControl
            size="sm"
            variant="ghost"
            part="primary"
            aria-label={webT("lineage.openPreviousAria")}
            data-lineage-previous-open=""
            onClick={() => openAgentAndClose()}
          >
            <BotIcon aria-hidden className={THREAD_DETAILS_PANEL_ICON_CLASS} />
            <span className={cn(THREAD_DETAILS_PANEL_LABEL_CLASS, "min-w-0 flex-1 truncate")}>
              {webT("lineage.previousAgents")}
            </span>
            {failedCount > 0 ? <SectionHeaderStatus>{webT("agents.summary.failed", { count: failedCount })}</SectionHeaderStatus> : null}
            {needsYouCount > 0 ? (
              <span className="inline-flex shrink-0 items-center gap-1 text-2xs tabular-nums text-info">
                <NeedsYouDot />
                <span>{webT("agents.chip.needYou", { count: needsYouCount })}</span>
              </span>
            ) : null}
          </ThreadDetailsControl>
          <span
            aria-hidden="true"
            className={cn(
              THREAD_DETAILS_PANEL_SPLIT_SEPARATOR_CLASS,
              "group-focus-within/details-split:bg-border/65",
              previousExpanded && "bg-border/65",
            )}
          />
          <ThreadDetailsControl
            size="sm"
            variant="ghost"
            part="secondary"
            aria-expanded={previousExpanded}
            aria-controls={previousExpanded ? previousListId : undefined}
            aria-label={
              webT(previousExpanded ? "lineage.collapsePreviousAria" : "lineage.expandPreviousAria")
            }
            data-lineage-previous-toggle=""
            className={cn(
              "w-auto min-w-8 gap-1 px-2",
              previousExpanded && "!bg-black/[0.035] dark:!bg-white/[0.08]",
            )}
            onClick={() => setPreviousExpanded((prev) => !prev)}
          >
            <span className="shrink-0 text-xs font-normal tabular-nums text-muted-foreground">
              {previousCount}
            </span>
            <ChevronRightIcon
              aria-hidden
              className={cn(
                THREAD_DETAILS_PANEL_CHEVRON_CLASS,
                "transition-transform duration-150 motion-reduce:transition-none",
                previousExpanded && "rotate-90",
              )}
            />
          </ThreadDetailsControl>
        </div>
        {previousExpanded ? (
          <div id={previousListId} data-lineage-previous-agents="" className="mt-0.5 pl-2">
            {previousAgents.length > 0 ? (
              <>
                <ul
                  aria-label={webT("lineage.previousListAria")}
                  className="scrollbar-on-hover m-0 max-h-[13.5rem] list-none overflow-x-hidden overflow-y-auto p-0"
                >
                  {visiblePreviousAgents.map((agent, index) => (
                    <PreviousAgentRow
                      key={agent.key}
                      agent={agent}
                      index={index}
                      provider={
                        providers?.find(
                          (candidate) => candidate.instanceId === agent.providerInstanceId,
                        ) ?? null
                      }
                      onSelect={() => openAgentAndClose(agent.key)}
                    />
                  ))}
                </ul>
                <ShowMoreRow
                  hiddenCount={hiddenPreviousCount}
                  onShowMore={() =>
                    setPreviousVisibleCount((count) => count + THREAD_LINEAGE_PAGE_COUNT)
                  }
                />
              </>
            ) : (
              <p
                data-lineage-previous-empty=""
                className="px-2.5 py-1.5 text-xs text-muted-foreground"
              >
                {webT("lineage.noPrevious")}
              </p>
            )}
          </div>
        ) : null}
      </div> : null}

      <LaunchedThreadGroup threadId={threadId} rows={launchedRows} onOpenThread={openThreadAndClose} />
    </ThreadDetailsSection>
  );
}
