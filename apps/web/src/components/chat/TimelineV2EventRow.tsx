import { WorkLogBlock } from "./WorkLog";
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import { useAtomValue } from "@effect/atom-react";
import { environmentThreadDetails } from "../../state/threads";
import {
  subagentGroupSummary,
} from "@goat2/client/runtime/state/subagentDisplay";
import { memo, use, useState } from "react";
import ChatMarkdown from "../ChatMarkdown";
import { ChevronDownIcon } from "~/components/solar";
import { cn } from "~/lib/utils";
import { HandoffCard, V2ItemInspector } from "../../timeline/deferredTimelineParts";
import { Collapsible, CollapsibleTrigger, CollapsiblePanel } from "../ui/collapsible";
import {
  isV2LifecycleItem,
  EnvironmentSubagentAvatar,
  SubagentElapsed,
  V2LifecycleRow,
} from "./V2LifecycleRow";
import { SecretRequestCard } from "../../secrets/deferredSecretRequestCard.tsx";
import { TimelineRowCtx, type TimelineRow } from "./timelineRowContext";
import { v2EventPresentation, subagentGroupTiming } from "./TimelineV2EventRow.logic";
import "../../i18n/groups/threadView.ts";
import { subagentCountsText } from "../../timeline/threadStateText.ts";
import { useWebLocale, useWebT } from "../../i18n/index.ts";

export function usePersistedWorkExpanded(
  groupView: { readonly state: { readonly expandedEntries: Set<string> }; readonly onToggleEntry: (wasExpanded: boolean, id: string) => void } | null,
  fallbackState: { readonly expandedEntries: Set<string> },
  entryId: string,
  onToggleEntry: ((wasExpanded: boolean) => void) | undefined,
) {
  const viewState = groupView?.state ?? fallbackState;
  const [expanded, setExpanded] = useState(() => viewState.expandedEntries.has(entryId));
  const toggleExpanded = () => {
    const next = !expanded;
    if (groupView) groupView.onToggleEntry(!next, entryId);
    else onToggleEntry?.(!next);
    if (next) viewState.expandedEntries.add(entryId);
    else viewState.expandedEntries.delete(entryId);
    setExpanded(next);
  };
  return { viewState, expanded, toggleExpanded };
}

export function PersistedErrorLogDetails({
  log,
  entryKey,
  viewState,
  summaryLabel,
}: {
  readonly log: string;
  readonly entryKey: string;
  readonly viewState: { readonly expandedEntries: Set<string> };
  readonly summaryLabel: string;
}) {
  const [open, setOpen] = useState(() => viewState.expandedEntries.has(entryKey));
  return (
    <details
      open={open}
      onToggle={(e) => {
        const next = e.currentTarget.open;
        if (next === open) return;
        if (next) viewState.expandedEntries.add(entryKey);
        else viewState.expandedEntries.delete(entryKey);
        setOpen(next);
      }}
      className="ms-7 pb-1 text-xs text-muted-foreground"
    >
      <summary className="w-fit cursor-pointer rounded-sm -outline-offset-2 hover:text-foreground focus-visible:outline-2 focus-visible:outline-ring">{summaryLabel}</summary>
      <pre className="mt-1 max-h-60 overflow-auto whitespace-pre-wrap break-words rounded-lg border border-border bg-muted/40 p-2 font-mono text-xs">{log}</pre>
    </details>
  );
}

export function V2EventTimelineRow({ row }: { row: Extract<TimelineRow, { kind: "event" }> }) {
  const t = useWebT();
  const locale = useWebLocale();
  const ctx = use(TimelineRowCtx);
  const { item, visibility, sourceThreadId } = row.projectedItem;
  if (item.type === "subagent" && (row.subagents?.length ?? 1) > 1) {
    return <V2SubagentGroup key={row.id} row={row} />;
  }
  if (item.type === "human_handoff")
    return (
      <HandoffCard
        environmentId={ctx.activeThreadEnvironmentId}
        handoff={item.handoff}
        inherited={visibility !== "local"}
      />
    );
  if (item.type === "secret_request") {
    return (
      <SecretRequestCard
        environmentId={ctx.activeThreadEnvironmentId}
        item={item}
        visibility={visibility}
      />
    );
  }
  if (isV2LifecycleItem(item)) {
    return (
      <V2LifecycleRow
        environmentId={ctx.activeThreadEnvironmentId}
        item={item}
        createdAt={row.createdAt}
        timestampFormat={ctx.timestampFormat}
        runs={ctx.runs}
        onOpenThread={ctx.onOpenThread}
      />
    );
  }
  const presentation = v2EventPresentation(item, locale);
  if (item.type === "error") {
    return <V2ErrorEventDisclosure row={row} presentation={presentation} />;
  }
  const Icon = presentation.icon;
  return (
    <section
      className={cn(
        "rounded-lg border px-3 py-2",
        presentation.tone === "warning" && "border-warning/25 bg-warning/5",
        presentation.tone === "danger" && "border-destructive/25 bg-destructive/5",
        presentation.tone === "success" && "border-success/20 bg-success/5",
        presentation.tone === "muted" && "border-border/60 bg-card/30",
      )}
      data-v2-item-type={item.type}
      data-v2-item-visibility={visibility}
    >
      <div className="flex items-start gap-2.5">
        <Icon
          className={cn(
            "mt-0.5 size-3.5 shrink-0",
            presentation.tone === "warning" && "text-warning",
            presentation.tone === "danger" && "text-destructive",
            presentation.tone === "success" && "text-success",
            presentation.tone === "muted" && "text-muted-foreground",
          )}
        />
        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-center gap-x-2 gap-y-1">
            <span className="text-xs font-medium text-foreground/90">{presentation.label}</span>
            {item.status !== "completed" ? (
              <span
                className={cn(
                  "rounded-full border px-1.5 py-0.5 font-mono text-3xs",
                  item.status === "failed"
                    ? "border-destructive/40 text-destructive"
                    : "border-border/70 text-muted-foreground",
                )}
              >
                {item.status}
              </span>
            ) : null}
            {visibility !== "local" ? (
              <span className="rounded-full bg-muted px-1.5 py-0.5 text-3xs text-muted-foreground">
                {t(visibility === "inherited" ? "threadView.inherited" : "threadView.synthetic")}
              </span>
            ) : null}
          </div>
          {presentation.detail ? (
            <div className="mt-1 text-xs leading-relaxed text-muted-foreground">
              <ChatMarkdown
                text={presentation.detail}
                cwd={ctx.markdownCwd}
                threadRef={ctx.threadRef ?? undefined}
                panelThreadRef={ctx.panelThreadRef ?? undefined}
                skills={ctx.skills}
                lineBreaks
              />
            </div>
          ) : null}
          {visibility === "inherited" ? (
            <p className="mt-1 font-mono text-3xs text-secondary-label">
              {t("threadView.fromThread", { thread: sourceThreadId })}
            </p>
          ) : null}
          <div className="mt-2">
            <V2ItemInspector
              projectedItem={row.projectedItem}
              environmentId={ctx.activeThreadEnvironmentId}
              cwd={ctx.markdownCwd}
              workspaceRoot={ctx.workspaceRoot}
              onOpenThread={ctx.onOpenThread}
              onOpenTurnDiff={ctx.onOpenTurnDiff}
              onRollbackCheckpoint={ctx.onRollbackCheckpoint}
              onImageExpand={ctx.onImageExpand}
              source={ctx.turnItemSource}
            />
          </div>
        </div>
      </div>
    </section>
  );
}

const V2ErrorEventDisclosure = memo(function V2ErrorEventDisclosure({
  row,
  presentation,
}: {
  readonly row: Extract<TimelineRow, { kind: "event" }>;
  readonly presentation: ReturnType<typeof v2EventPresentation>;
}) {
  const t = useWebT();
  const ctx = use(TimelineRowCtx);
  const { item, visibility, sourceThreadId } = row.projectedItem;
  const entryKey = `v2-event:${row.id}`;
  const [expanded, setExpanded] = useState(() =>
    ctx.workGroupViewState.expandedEntries.has(entryKey),
  );
  const Icon = presentation.icon;
  return (
    <details
      open={expanded}
      onToggle={(event) => {
        const next = event.currentTarget.open;
        if (next === expanded) return;
        ctx.onToggleWorkEntry(row.id, !next);
        if (next) ctx.workGroupViewState.expandedEntries.add(entryKey);
        else ctx.workGroupViewState.expandedEntries.delete(entryKey);
        setExpanded(next);
      }}
      className={cn(
        "group rounded-md border",
        presentation.tone === "warning" && "border-warning/25 bg-warning/5",
        presentation.tone === "danger" && "border-destructive/25 bg-destructive/5",
        presentation.tone === "success" && "border-success/20 bg-success/5",
      )}
      data-v2-item-type={item.type}
      data-v2-item-visibility={visibility}
      data-v2-event-disclosure="true"
    >
      <summary className="flex min-w-0 cursor-pointer list-none items-center gap-2 px-2.5 py-1.5 text-xs [&::-webkit-details-marker]:hidden">
        <Icon
          className={cn(
            "size-3.5 shrink-0",
            presentation.tone === "warning" && "text-warning",
            presentation.tone === "danger" && "text-destructive",
            presentation.tone === "success" && "text-success",
          )}
        />
        <span className="shrink-0 font-medium text-foreground/90">{presentation.label}</span>
        {item.status !== "completed" ? (
          <span
            className={cn(
              "shrink-0 rounded-full border px-1.5 py-0.5 font-mono text-3xs",
              item.status === "failed"
                ? "border-destructive/40 text-destructive"
                : "border-border/70 text-muted-foreground",
            )}
          >
            {item.status}
          </span>
        ) : null}
        {presentation.detail ? (
          <span className="min-w-0 flex-1 truncate text-secondary-label">
            {presentation.detail}
          </span>
        ) : null}
        {visibility !== "local" ? (
          <span className="shrink-0 rounded-full bg-muted px-1.5 py-0.5 text-3xs text-muted-foreground">
            {t(visibility === "inherited" ? "threadView.inherited" : "threadView.synthetic")}
          </span>
        ) : null}
        <ChevronDownIcon className="size-3 shrink-0 text-muted-foreground/60 transition-transform group-open:rotate-180" />
      </summary>
      <div className="border-t border-border/45 px-3 py-2 ps-8">
        {presentation.detail ? (
          <div className="text-xs leading-relaxed text-muted-foreground">
            <ChatMarkdown
              text={presentation.detail}
              cwd={ctx.markdownCwd}
              threadRef={ctx.threadRef ?? undefined}
              panelThreadRef={ctx.panelThreadRef ?? undefined}
              skills={ctx.skills}
              lineBreaks
            />
          </div>
        ) : null}
        {visibility === "inherited" ? (
          <p className="mt-1 font-mono text-3xs text-secondary-label">
            {t("threadView.fromThread", { thread: sourceThreadId })}
          </p>
        ) : null}
        <div className={presentation.detail ? "mt-2" : undefined}>
          <V2ItemInspector
            projectedItem={row.projectedItem}
            environmentId={ctx.activeThreadEnvironmentId}
            cwd={ctx.markdownCwd}
            workspaceRoot={ctx.workspaceRoot}
            onOpenThread={ctx.onOpenThread}
            onOpenTurnDiff={ctx.onOpenTurnDiff}
            onRollbackCheckpoint={ctx.onRollbackCheckpoint}
            onImageExpand={ctx.onImageExpand}
            source={ctx.turnItemSource}
          />
        </div>
      </div>
    </details>
  );
});

const V2SubagentGroup = memo(function V2SubagentGroup({
  row,
}: {
  row: Extract<TimelineRow, { kind: "event" }>;
}) {
  const t = useWebT();
  const locale = useWebLocale();
  const ctx = use(TimelineRowCtx);
  const groupId = `subagent-group:${row.id}`;
  const [expanded, setExpanded] = useState(() =>
    ctx.workGroupViewState.expandedEntries.has(groupId),
  );
  const members = (row.subagents ?? [row.projectedItem]).flatMap(({ item }) =>
    item.type === "subagent" ? [item] : [],
  );
  const liveAgents = useAtomValue(
    environmentThreadDetails.threadAtom(
      scopeThreadRef(ctx.activeThreadEnvironmentId, row.projectedItem.item.threadId),
    ),
    (thread) => thread?.projection.subagents,
  );
  const agents = members.map((item) => {
    const live = liveAgents?.find((agent) => agent.id === item.subagentId);
    return {
      item,
      status: live?.status ?? item.status,
      startedAt: live?.startedAt ?? item.startedAt,
      completedAt: live?.completedAt ?? item.completedAt,
    };
  });
  const summary = subagentGroupSummary(agents);
  // GOAT 2: apply v1 agentSpawnSummary.ts:34-38 wording to this inline group (916b5ccc1b2).
  const label = t(
    summary.active
      ? members.length === 1
        ? "threadView.agentsStartedOne"
        : "threadView.agentsStartedOther"
      : members.length === 1
        ? "threadView.agentsRanOne"
        : "threadView.agentsRanOther",
    { count: members.length },
  );
  const statusSummary = subagentCountsText(agents.map(({ status }) => status), locale);
  const toggleExpanded = (open: boolean) => {
    ctx.onToggleWorkEntry(row.id, expanded);
    if (open) ctx.workGroupViewState.expandedEntries.add(groupId);
    else ctx.workGroupViewState.expandedEntries.delete(groupId);
    setExpanded(open);
  };
  return (
    <WorkLogBlock continues={row.continuesWorkLog}>
      <Collapsible open={expanded} onOpenChange={toggleExpanded} data-subagent-group>
        {/* pr-3.25 matches the panel border, padding, and row inset so the times line up. */}
        <CollapsibleTrigger
          aria-label={label}
          aria-description={statusSummary}
          className={cn(
            "flex w-full min-w-0 items-center gap-2.5 py-2 pr-3.25 text-left transition-opacity hover:opacity-100",
            expanded || summary.active
              ? "text-foreground opacity-100"
              : "text-muted-foreground opacity-55",
          )}
        >
          <span className="flex shrink-0 items-center -space-x-1.5" aria-hidden>
            {agents.slice(0, 3).map(({ item, status }) => (
              <EnvironmentSubagentAvatar
                key={item.id}
                environmentId={ctx.activeThreadEnvironmentId}
                providerInstanceId={item.providerInstanceId}
                driver={item.driver}
                status={agents.length === 1 ? status : undefined}
              />
            ))}
            {agents.length > 3 ? (
              <span className="relative inline-flex size-6 items-center justify-center rounded-full bg-muted text-3xs font-medium text-muted-foreground ring-2 ring-background">
                +{agents.length - 3}
              </span>
            ) : null}
          </span>
          <span className="min-w-0 flex-1">
            <span className="block text-xs font-semibold">{label}</span>
            <span
              className={cn(
                "block truncate text-3xs text-muted-foreground",
                summary.active ? "text-info" : summary.failed && "text-destructive",
              )}
            >
              {statusSummary}
            </span>
          </span>
          <span className="shrink-0 text-xs text-muted-foreground tabular-nums">
            <SubagentElapsed agent={subagentGroupTiming(agents)} />
          </span>
          <ChevronDownIcon
            aria-hidden
            className={cn(
              "size-3.5 shrink-0 text-muted-foreground transition-transform",
              expanded && "rotate-180",
            )}
          />
        </CollapsibleTrigger>
        {/* Virtualized rows must settle before disclosure scroll anchoring resumes. */}
        <CollapsiblePanel animate={false}>
          {expanded ? (
            <div className="mt-1 mb-1 rounded-lg border border-border/60 bg-card/30 p-1">
              {members.map((item) => (
                <V2LifecycleRow
                  environmentId={ctx.activeThreadEnvironmentId}
                  key={item.id}
                  item={item}
                  createdAt={row.createdAt}
                  timestampFormat={ctx.timestampFormat}
                  runs={ctx.runs}
                  onOpenThread={ctx.onOpenThread}
                />
              ))}
            </div>
          ) : null}
        </CollapsiblePanel>
      </Collapsible>
    </WorkLogBlock>
  );
});
