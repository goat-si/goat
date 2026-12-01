// GOAT 2 adaptation of v1 ThreadRelationshipsControl.tsx:108-274, 420-520, 624-708, 760-994
// and ThreadRelationshipIcon.tsx:11-107. Renders Lineage · N running, parent/launchedBy links,
// live running agents (clicking opens focused in right panel), Previous agents (with failed/needs-you
// counts + chevron), and collapsible Launched ▾ threads with pagination.
import { useState } from "react";
import type { ServerProviderEntry, ThreadCard } from "@goat2/contracts-rs";
import { useRightPanelStore } from "../../../rightPanelStore";
import { rightPanelThreadRef } from "../rightPanel/V1ThreadRightPanel";
import { useCloseThreadDetails } from "../details/V1ThreadDetailsPopover";
import { useOptionalHostClient } from "../../../../host/HostProvider";
import { useProviderEntries } from "../../../../providers/context";
import { useAgents } from "../../../../agents/useAgents";
import { agentName as agentTitleName } from "../../../../agents/agentTitle";
import type { AgentEntry } from "../../../../agents/model";
import { V1AgentProviderIcon } from "./V1AgentInlineRow";
import { V1AgentTimeLabel } from "./V1AgentTimeLabel";
import { ThreadDetailsSection } from "../../../components/chat/ThreadDetailsSection";
import { ThreadDetailsControl } from "../../../components/chat/ThreadDetailsControl";
import { CollapsibleSectionHeader, SectionHeaderStatus } from "../../../components/ui/collapsible-section-header";
import {
  THREAD_DETAILS_PANEL_CHEVRON_CLASS,
  THREAD_DETAILS_PANEL_ICON_CLASS,
  THREAD_DETAILS_PANEL_LABEL_CLASS,
  THREAD_DETAILS_PANEL_ROW_CONTENT_CLASS,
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

/** Defensive shape for ThreadCard.launchedBy (added by a sibling lane without requiring a contract bump here). */
interface CardLaunchedBy {
  readonly threadId: string;
  readonly title?: string | null | undefined;
  readonly threadTitle?: string | null | undefined;
  readonly kind?: string | null | undefined;
  readonly via?: string | null | undefined;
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
}

function readLaunchedBy(card: ThreadCard): CardLaunchedBy | null {
  const raw = (card as ThreadCardWithLauncher).launchedBy;
  if (!raw || typeof raw.threadId !== "string" || raw.threadId.length === 0) return null;
  if (raw.via === "delegate_task") return null;
  return raw;
}

// GOAT 1 1:1 (launchFold.ts:74-95, threadLaunchState.ts:55-85): only a top-level thread whose launchedBy names this
// thread is "Launched"; a child with card.parent is a task.create subagent and counts under the agents rows instead.
function isLaunchedThreadOf(candidate: ThreadCard, parentThreadId: string): boolean {
  if (candidate.id === parentThreadId || candidate.archivedAt !== null) return false;
  const launchedBy = readLaunchedBy(candidate);
  if (launchedBy === null) return false;
  return (
    launchedBy.threadId === parentThreadId &&
    (launchedBy.kind === undefined || launchedBy.kind === null || launchedBy.kind === "launch")
  );
}

function cardLineageStatus(card: ThreadCard): string {
  if (card.fenced !== undefined && card.fenced !== null) return "failed";
  if (card.workspace?.preparation === "failed") return "failed";
  if (card.status === "failed") return "failed";
  if (card.activeRunId || card.status === "running") return "running";
  if (card.status === "needs_you") return "waiting";
  if (card.status === "queued") return "queued";
  if (card.latestRunOutcome === "failed") return "failed";
  if (card.latestRunOutcome === "interrupted") return "interrupted";
  if (card.latestRunOutcome === "completed" || card.latestAnswerExcerpt.length > 0) return "completed";
  return "idle";
}

function lineageStatusLabel(status: string): string {
  switch (status) {
    case "running":
      return "Running";
    case "queued":
      return "Queued";
    case "waiting":
      return "Waiting";
    case "completed":
      return "Done";
    case "failed":
      return "Failed";
    case "interrupted":
      return "Stopped";
    default:
      return "Idle";
  }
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
  return (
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
}

function ShowMoreRow({ hiddenCount, onShowMore }: { readonly hiddenCount: number; readonly onShowMore: () => void }) {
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
      <span>Show {Math.min(hiddenCount, THREAD_LINEAGE_PAGE_COUNT)} more</span>
    </button>
  );
}

function LaunchedThreadGroup({
  rows,
  onOpenThread,
}: {
  readonly rows: readonly LaunchedRow[];
  readonly onOpenThread: (threadId: string) => void;
}) {
  const [expanded, setExpanded] = useState(true);
  const [visibleCount, setVisibleCount] = useState(THREAD_LINEAGE_INITIAL_COUNT);
  if (rows.length === 0) return null;
  const visibleRows = rows.slice(0, visibleCount);
  const hiddenCount = rows.length - visibleRows.length;
  return (
    <div data-lineage-launched-group="">
      <CollapsibleSectionHeader expanded={expanded} onClick={() => setExpanded((prev) => !prev)}>
        Launched{!expanded && ` (${rows.length})`}
      </CollapsibleSectionHeader>
      {expanded ? (
        <>
          <ul
            aria-label="Launched threads"
            className="scrollbar-on-hover m-0 max-h-[13.5rem] list-none overflow-x-hidden overflow-y-auto p-0"
          >
            {visibleRows.map((row) => (
              <li key={row.threadId} className="group relative flex h-8 items-center rounded-lg">
                <ThreadDetailsControl
                  size="sm"
                  variant="ghost"
                  part="row"
                  aria-label={`Open launched thread: ${row.title}`}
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
                    {lineageStatusLabel(row.status)}
                  </span>
                </ThreadDetailsControl>
              </li>
            ))}
          </ul>
          <ShowMoreRow
            hiddenCount={hiddenCount}
            onShowMore={() => setVisibleCount((count) => count + THREAD_LINEAGE_PAGE_COUNT)}
          />
        </>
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

function ActiveAgentRow({
  agent,
  provider,
  onSelect,
}: {
  readonly agent: AgentEntry;
  readonly provider: ServerProviderEntry | null;
  readonly onSelect: () => void;
}) {
  const name = agentTitleName(agent, 0);
  const driver = provider?.driver ?? agent.driver ?? agent.providerInstanceId ?? null;
  const dotStatus = agent.needsYou ? "waiting" : agent.lifecycle === "queued" ? "queued" : "running";
  return (
    <li className="group relative flex h-8 items-center rounded-lg" data-lineage-active-agent={agent.key}>
      <ThreadDetailsControl
        size="sm"
        variant="ghost"
        part="row"
        aria-label={`Open running agent: ${name}`}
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
        <span className="min-w-0 flex-1">
          <span className="block truncate text-left text-sm font-medium leading-4 text-foreground/85">
            {name}
          </span>
        </span>
        {agent.needsYou ? (
          <span className="inline-flex shrink-0 items-center gap-1 text-2xs text-info">
            <NeedsYouDot />
            <span>Needs you</span>
          </span>
        ) : agent.lifecycle === "running" && agent.createdAt !== null ? (
          <span className="shrink-0 text-2xs font-normal tabular-nums text-muted-foreground">
            <V1AgentTimeLabel startedAt={agent.createdAt} live />
          </span>
        ) : (
          <span className="shrink-0 text-2xs text-muted-foreground">
            {agent.lifecycle === "queued" ? "Queued" : "Running"}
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
  const client = useOptionalHostClient();
  const providers = useProviderEntries();
  const projection = useAgents(client, threadId);
  const [activeVisibleCount, setActiveVisibleCount] = useState(THREAD_LINEAGE_INITIAL_COUNT);

  const launchedRows: LaunchedRow[] = Object.values(cards)
    .filter((candidate) => isLaunchedThreadOf(candidate, threadId))
    .map((candidate) => ({
      threadId: candidate.id,
      title: candidate.title || candidate.id,
      status: cardLineageStatus(candidate),
      updatedAt: candidate.updatedAt,
    }))
    .sort((a, b) => Date.parse(b.updatedAt) - Date.parse(a.updatedAt));

  const launchedIds = new Set(launchedRows.map((row) => row.threadId));

  const subagentEntries = projection.entries.filter(
    (entry) => !(entry.childThreadId !== null && launchedIds.has(entry.childThreadId)),
  );
  const activeAgents = client
    ? subagentEntries.filter((entry) => entry.lifecycle === "running" || entry.lifecycle === "queued")
    : [];
  const previousAgents = client
    ? subagentEntries.filter((entry) => entry.lifecycle !== "running" && entry.lifecycle !== "queued")
    : [];

  const nonLaunchedChildren = Object.values(cards).filter(
    (child) => child.parent?.threadId === threadId && !launchedIds.has(child.id),
  );
  const fallbackRunningCount = nonLaunchedChildren.filter(
    (child) => Boolean(child.activeRunId) || child.status === "running",
  ).length;
  const fallbackTotalCount = Math.max(card.children.total - launchedIds.size, nonLaunchedChildren.length);
  const fallbackFailedCount = nonLaunchedChildren.filter(
    (child) => child.status === "failed" || child.latestRunOutcome === "failed",
  ).length;
  const fallbackNeedsYouCount = nonLaunchedChildren.filter(
    (child) => child.needsYou !== null || child.status === "needs_you",
  ).length;

  const runningCount = client
    ? activeAgents.filter((entry) => entry.lifecycle === "running").length
    : fallbackRunningCount;
  const previousCount = client
    ? Math.max(previousAgents.length, projection.counts.total - launchedIds.size - activeAgents.length)
    : Math.max(0, fallbackTotalCount - fallbackRunningCount);
  const failedCount = client
    ? previousAgents.filter((entry) => entry.lifecycle === "failed").length
    : fallbackFailedCount;
  const needsYouCount = client
    ? subagentEntries.filter((entry) => entry.needsYou).length
    : fallbackNeedsYouCount;

  const parentRef = card.parent;
  const parentCard = parentRef ? cards[parentRef.threadId] : undefined;
  const launchedBy = readLaunchedBy(card);
  const showLaunchedBy = launchedBy !== null && launchedBy.threadId !== parentRef?.threadId;
  const launcherCard = launchedBy ? cards[launchedBy.threadId] : undefined;
  const launcherTitle =
    launcherCard?.title ?? launchedBy?.title ?? launchedBy?.threadTitle ?? launchedBy?.threadId ?? "";
  const LauncherIcon = launchedBy?.kind === "promotion" ? CornerLeftUpIcon : RocketIcon;
  const launcherLabel = launchedBy?.kind === "promotion" ? "Promoted from" : "Launched by";

  const visibleActiveAgents = activeAgents.slice(0, activeVisibleCount);
  const hiddenActiveCount = activeAgents.length - visibleActiveAgents.length;

  const openThreadAndClose = (targetThreadId: string) => {
    onOpenThread(targetThreadId);
    close();
  };

  const openAgentAndClose = (agentKey?: string) => {
    useRightPanelStore.getState().openAgents(rightPanelThreadRef(threadId), agentKey);
    close();
  };

  return (
    <ThreadDetailsSection
      headingId="thread-details-lineage-heading"
      title={runningCount > 0 ? `Lineage · ${runningCount} running` : "Lineage"}
      data-thread-relationships-panel=""
    >
      {showLaunchedBy && launchedBy ? (
        <ul aria-label="Launcher thread" className="m-0 list-none p-0">
          <li className="group relative flex items-center rounded-lg">
            <ThreadDetailsControl
              size="sm"
              variant="ghost"
              part="row"
              multiline
              aria-label={`${launcherLabel}: ${launcherTitle}`}
              onClick={() => openThreadAndClose(launchedBy.threadId)}
            >
              <LauncherIcon aria-hidden className={THREAD_DETAILS_PANEL_ICON_CLASS} />
              <span className="min-w-0 flex-1 text-left">
                <span className="block text-2xs text-muted-foreground">{launcherLabel}</span>
                <span className="block truncate text-sm font-medium leading-4 text-foreground/85">
                  {launcherTitle}
                </span>
                {launchedBy.environmentLabel ? (
                  <span className="block truncate text-2xs text-muted-foreground">
                    {launchedBy.environmentLabel}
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
        <ul aria-label="Parent thread" className="m-0 list-none p-0">
          <li className="group relative flex h-8 items-center rounded-lg">
            <ThreadDetailsControl
              size="sm"
              variant="ghost"
              part="row"
              aria-label={`Open parent thread: ${parentCard?.title ?? "Parent thread"}`}
              onClick={() => openThreadAndClose(parentRef.threadId)}
            >
              <StatusBadgedIcon
                icon={CornerLeftUpIcon}
                status={parentCard ? cardLineageStatus(parentCard) : null}
              />
              <span className="min-w-0 flex-1">
                <span className="block truncate text-left text-sm font-medium leading-4 text-foreground/85">
                  {parentCard?.title ?? "Parent thread"}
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
            aria-label="Running agents"
            className="scrollbar-on-hover m-0 max-h-[13.5rem] list-none overflow-x-hidden overflow-y-auto p-0"
          >
            {visibleActiveAgents.map((agent) => (
              <ActiveAgentRow
                key={agent.key}
                agent={agent}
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

      <ThreadDetailsControl
        size="sm"
        variant="ghost"
        part="row"
        onClick={() => openAgentAndClose()}
      >
        <BotIcon aria-hidden className={THREAD_DETAILS_PANEL_ICON_CLASS} />
        <span className={cn(THREAD_DETAILS_PANEL_LABEL_CLASS, "min-w-0 flex-1 truncate")}>
          Previous agents
        </span>
        {failedCount > 0 ? <SectionHeaderStatus>{failedCount} failed</SectionHeaderStatus> : null}
        {needsYouCount > 0 ? (
          <span className="inline-flex shrink-0 items-center gap-1 text-2xs tabular-nums text-info">
            <NeedsYouDot />
            <span>{needsYouCount} need you</span>
          </span>
        ) : null}
        <span className="shrink-0 text-xs font-normal tabular-nums text-muted-foreground">
          {previousCount}
        </span>
        <ChevronRightIcon aria-hidden className={THREAD_DETAILS_PANEL_CHEVRON_CLASS} />
      </ThreadDetailsControl>

      <LaunchedThreadGroup rows={launchedRows} onOpenThread={openThreadAndClose} />
    </ThreadDetailsSection>
  );
}
