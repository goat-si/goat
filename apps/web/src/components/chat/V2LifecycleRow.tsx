import { previewPrefix } from "@goat2/client/goat-bot-preview-text";
import { useWebLocale, useWebT } from "../../i18n/index.ts";
import { localizeDurationText } from "../../durationText.ts";
// Seam (lane F / Wave 6-W5): replaces v1 apps/web/src/components/chat/V2LifecycleRow.tsx @916b5ccc1b2.
// Restores v1-faithful lifecycle timeline rows (run_interrupt_request, run_interrupt_result, compaction,
// handoff, fork, subagent, thread_created), EnvironmentSubagentAvatar, SubagentElapsed, and ModelSwitchRow
// using GOAT 2's provider/settings atoms (seam/state/server.ts) and lifted v1 UI primitives.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { useSyncExternalStore, type ReactNode } from "react";
import { secondTick } from "../../lib/clock.ts";
import { useAtomValue } from "@effect/atom-react";
import { Atom } from "effect/reactivity";
import * as DateTime from "effect/DateTime";
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import {
  resolveModelSwitchChange,
  type HandoffEndpoints,
  type HandoffTimelineRun,
} from "@goat2/client/runtime/handoff";
import {
  formatSubagentDisplayTitle,
  subagentCardDetail,
} from "@goat2/client/runtime/state/subagentDisplay";
import {
  ProviderDriverKind,
  type EnvironmentId,
  type ModelSelection,
  type NodeId,
  type OrchestrationV2ModelSwitch,
  type OrchestrationV2Notification,
  type OrchestrationV2Subagent,
  type OrchestrationV2TurnItem,
  type ProviderInstanceId,
  type ScopedThreadRef,
  type ServerProvider,
  type ThreadId,
} from "@goat2/contracts";
import type { TimestampFormat } from "@goat2/contracts/settings";
import { deriveSubagentElapsedMs, formatDuration } from "../../agents/agentDuration";
import {
  ArrowRightIcon,
  ArrowRightLeftIcon,
  BotIcon,
  ChevronRightIcon,
  GitForkIcon,
  MinusIcon,
  SquareIcon,
} from "../solar";
import { GoatWordmark } from "../GoatWordmark";
import { InlineButton } from "../ui/button";
import { MiddleTruncate } from "../ui/middle-truncate";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../ui/tooltip";
import { ProviderInstanceIcon, providerTextColor } from "./ProviderInstanceIcon";
import { getTriggerDisplayModelName } from "./providerIconUtils";
import { TimelineSystemDivider } from "./TimelineSystemDivider";
import { WorkLogRow } from "./WorkLog";
import { cn } from "../../lib/utils";
import {
  applyProviderInstanceSettings,
  brandProviderInstanceEntries,
  deriveProviderInstanceEntries,
  hasInstanceBadge,
  shouldShowInstanceBadge,
  type ProviderInstanceEntry,
} from "../../providerInstances";
import { formatShortTimestamp } from "../../timestampFormat";
import { EMPTY_SERVER_PROVIDERS, serverEnvironment } from "../../state/server.ts";
import { environmentThreadDetails } from "../../state/threads.ts";
import { openPanelTab } from "../../rightPanel/openPanelTab.ts";
import { rightPanelThreadRef } from "../../rightPanel/rightPanelControls.ts";
import { usePanelThreadId } from "../../rightPanel/panelThreadContext.ts";
import { useTimelineConversationLink, useTimelineThreadId } from "../../timeline/threadContext.ts";
import { HintTooltip } from "../../HintTooltip.tsx";

export type { HandoffTimelineRun } from "@goat2/client/runtime/handoff";

const LIFECYCLE_TYPES = new Set<OrchestrationV2TurnItem["type"]>([
  "run_interrupt_request",
  "run_interrupt_result",
  "compaction",
  "handoff",
  "fork",
  "subagent",
  "thread_created",
]);

const ACTIVE_SUBAGENT_STATUSES = new Set<OrchestrationV2TurnItem["status"]>([
  "pending",
  "running",
  "waiting",
]);

const SETTLED_SUBAGENT_STATUSES = new Set<OrchestrationV2TurnItem["status"]>([
  "completed",
  "failed",
  "cancelled",
  "interrupted",
]);

const STATUS_VISUALS: Record<
  OrchestrationV2TurnItem["status"],
  { readonly dotClass: string; readonly label: import("../../i18n/index.ts").WebTranslationKey }
> = {
  pending: { dotClass: "bg-info", label: "agents.status.queued" },
  running: { dotClass: "bg-info", label: "common.machinesCardRunning" },
  waiting: { dotClass: "bg-info", label: "chat.waiting" },
  idle: { dotClass: "bg-muted-foreground/50", label: "chat.subagentIdle" },
  completed: { dotClass: "bg-success", label: "agents.group.completed" },
  failed: { dotClass: "bg-destructive", label: "agents.status.failed" },
  cancelled: { dotClass: "bg-muted-foreground/60", label: "agents.status.stopped" },
  interrupted: { dotClass: "bg-muted-foreground/60", label: "agents.status.stopped" },
};

const NOTIFICATION_OUTCOME_STATUS: Record<
  OrchestrationV2Notification["outcome"],
  OrchestrationV2TurnItem["status"] | null
> = {
  completed: "completed",
  failed: "failed",
  cancelled: "cancelled",
  updated: null,
  unknown: null,
};

const NOTIFICATION_OUTCOME_LABEL: Record<OrchestrationV2Notification["outcome"], import("../../i18n/index.ts").WebTranslationKey> = {
  completed: "agents.status.finished",
  failed: "agents.status.failed",
  cancelled: "agents.status.stopped",
  updated: "fleetUpdates.dialog.statusUpdated",
  unknown: "agents.status.finished",
};

function subagentStatusVisual(status: OrchestrationV2TurnItem["status"]) {
  return STATUS_VISUALS[status];
}

function isoOrNull(value: DateTime.Utc | null | undefined): string | null {
  return value ? DateTime.formatIso(value) : null;
}

function subagentResumedSince(
  agent: {
    readonly status: OrchestrationV2TurnItem["status"];
    readonly startedAt: DateTime.Utc | null;
  },
  notifiedAt: string,
): boolean {
  if (ACTIVE_SUBAGENT_STATUSES.has(agent.status)) return true;
  if (agent.startedAt === null) return false;
  const notifiedAtMillis = Date.parse(notifiedAt);
  return (
    !Number.isNaN(notifiedAtMillis) && DateTime.toEpochMillis(agent.startedAt) > notifiedAtMillis
  );
}

export function isV2LifecycleItem(item: OrchestrationV2TurnItem): boolean {
  return LIFECYCLE_TYPES.has(item.type);
}

export function V2LifecycleRow(props: {
  readonly item: OrchestrationV2TurnItem;
  readonly environmentId: EnvironmentId;
  readonly createdAt: string;
  readonly timestampFormat: TimestampFormat;
  readonly runs: ReadonlyArray<HandoffTimelineRun>;
  readonly onOpenThread: (threadId: ThreadId) => void;
}) {
  const t = useWebT();
  const { item } = props;
  if (item.type === "run_interrupt_request") {
    return (
      <div className="flex justify-end px-1 py-1" data-v2-item-type={item.type}>
        <div className="flex max-w-[80%] items-center gap-2 text-xs text-muted-foreground">
          <span aria-hidden="true" className="font-mono">
            ■
          </span>
          <span className="font-medium">{t("chat.interruptRequested")}</span>
          <span aria-hidden="true" className="opacity-50">
            ·
          </span>
          <span className="font-medium">{item.message}</span>
          <span className="text-3xs text-muted-foreground">
            {formatShortTimestamp(props.createdAt, props.timestampFormat)}
          </span>
        </div>
      </div>
    );
  }
  if (item.type === "run_interrupt_result") {
    return (
      <div data-v2-item-type={item.type}>
        <TimelineSystemDivider
          label={t("chat.runInterrupted")}
          detail={item.message}
          icon={SquareIcon}
          wrapDetail
        />
      </div>
    );
  }
  if (item.type === "compaction") {
    const tokenDetail =
      item.beforeTokenCount === undefined && item.afterTokenCount === undefined
        ? null
        : t(item.afterTokenCount === 1 ? "chat.tokenTransitionOne" : "chat.tokenTransitionOther", { before: item.beforeTokenCount ?? "?", after: item.afterTokenCount ?? "?" });
    const label =
      item.status === "failed"
        ? t("chat.contextCompactionFailed")
        : item.status === "cancelled" || item.status === "interrupted"
          ? t("chat.contextCompactionStopped")
          : item.status === "pending" || item.status === "running" || item.status === "waiting"
            ? t("chat.contextCompacting")
            : t("chat.contextCompacted");
    return (
      <div data-v2-item-type={item.type}>
        <TimelineSystemDivider
          label={label}
          detail={item.summary ?? tokenDetail}
          icon={MinusIcon}
          tone={item.status === "failed" ? "danger" : "neutral"}
        />
      </div>
    );
  }
  if (item.type === "handoff") {
    // G16 (owner wording): "Switched to <provider> · handed off N turns". The projection (goat2/timeline/projectThread.ts)
    // carries the turn count as the item title; v1 drew "Context handoff" with the from -> to endpoints (HandoffRow below).
    return (
      <div data-v2-item-type={item.type}>
        <ProviderSwitchRow
          environmentId={props.environmentId}
          toInstanceId={item.toProviderInstanceId}
          detail={item.title}
          pending={item.status === "running" || item.status === "pending"}
          failed={item.status === "failed"}
        />
      </div>
    );
  }
  if (item.type === "fork") {
    const relatedThreadId = item.source.type === "run" ? item.source.threadId : item.targetThreadId;
    return (
      <div data-v2-item-type={item.type}>
        <TimelineSystemDivider
          label={t(item.source.type === "run" ? "chat.forkedFromConversation" : "chat.conversationFork")}
          icon={GitForkIcon}
          actionLabel={t(item.source.type === "run" ? "chat.openSourceConversation" : "fork.open")}
          onAction={() => props.onOpenThread(relatedThreadId)}
        />
      </div>
    );
  }
  if (item.type === "thread_created") {
    return (
      <WorkLogRow
        data-v2-item-type={item.type}
        icon={<GoatWordmark className="size-4 text-icon-muted" aria-hidden />}
        label={item.title ? t("chat.createdThreadNamed", { title: item.title }) : t("chat.createdThread")}
        trailing={
          <InlineButton
            aria-label={item.title ? t("chat.openNamed", { name: item.title }) : t("chat.openCreatedThread")}
            onClick={() => props.onOpenThread(item.targetThreadId)}
          >
            {t("chat.openChat")}
          </InlineButton>
        }
      />
    );
  }
  if (item.type === "subagent") {
    return (
      <SubagentTimelineLink
        parentRef={scopeThreadRef(props.environmentId, item.threadId)}
        subagentId={item.subagentId}
        providerInstanceId={item.providerInstanceId}
        origin={item.origin}
        status={item.status}
        driver={item.driver}
        title={formatSubagentDisplayTitle(item.title ?? t("chat.subagent"))}
        result={item.result}
        progress={item.progress}
        startedAt={item.startedAt}
        completedAt={item.completedAt}
        threadId={item.childThreadId}
        onOpenThread={props.onOpenThread}
      />
    );
  }
  return null;
}

const NO_CLOCK_SUBSCRIBE = () => () => {};
const STATIC_CLOCK_SNAPSHOT = () => 0;

export function SubagentElapsed({
  agent,
}: {
  readonly agent: {
    readonly status: OrchestrationV2TurnItem["status"];
    readonly startedAt: string | null;
    readonly completedAt: string | null;
  };
}) {
  const locale = useWebLocale();
  const active = ACTIVE_SUBAGENT_STATUSES.has(agent.status) && agent.startedAt !== null;
  const nowMs = useSyncExternalStore(
    active ? secondTick.subscribe : NO_CLOCK_SUBSCRIBE,
    active ? secondTick.getSnapshot : STATIC_CLOCK_SNAPSHOT,
    STATIC_CLOCK_SNAPSHOT,
  );

  const elapsedMs = deriveSubagentElapsedMs(agent, active ? nowMs : Date.now());
  if (elapsedMs === null) return null;
  return <span data-subagent-elapsed="">{localizeDurationText(formatDuration(elapsedMs), locale)}</span>;
}

function SubagentAvatar({
  driver,
  displayName,
  iconUrl,
  accentColor,
  showBadge,
  anyInstanceBadge,
  status,
  className,
}: {
  readonly driver?: ProviderDriverKind | undefined;
  readonly displayName?: string | undefined;
  readonly iconUrl?: string | undefined;
  readonly accentColor?: string | undefined;
  readonly showBadge: boolean;
  readonly anyInstanceBadge: boolean;
  readonly status?: OrchestrationV2TurnItem["status"] | undefined;
  readonly className?: string;
}) {
  return (
    <span
      aria-hidden
      data-subagent-avatar=""
      className={cn(
        "relative inline-flex size-6 shrink-0 items-center justify-center rounded-full border border-border/70 bg-muted ring-2 ring-background",
        className,
      )}
    >
      {driver ? (
        <ProviderInstanceIcon
          driverKind={driver}
          displayName={displayName ?? driver}
          accentColor={accentColor}
          acpRegistryIconUrl={iconUrl}
          showBadge={showBadge}
          size="compact"
          className="z-auto"
          iconClassName="size-3.5"
        />
      ) : (
        <BotIcon className="size-3.5 text-muted-foreground" />
      )}
      {status ? (
        <span
          data-subagent-status-dot={status}
          className={cn(
            "absolute -right-px size-2 rounded-full ring-2 ring-background",
            anyInstanceBadge ? "-top-px" : "-bottom-px",
            subagentStatusVisual(status).dotClass,
          )}
        />
      ) : null}
    </span>
  );
}

interface SubagentAvatarBranding {
  readonly displayName: string | undefined;
  readonly iconUrl: string | undefined;
  readonly accentColor: string | undefined;
  readonly showBadge: boolean;
  readonly anyInstanceBadge: boolean;
}

const subagentAvatarBrandingAtom = Atom.family((key: string) => {
  const [environmentId, providerInstanceId] = JSON.parse(key) as [
    EnvironmentId,
    ProviderInstanceId,
  ];
  return Atom.make((get): SubagentAvatarBranding => {
    const providers = get(serverEnvironment.providersIgnoringCheckedAtAtom(environmentId));
    const settings = get(serverEnvironment.settingsValueAtom(environmentId));
    const derived = deriveProviderInstanceEntries(providers ?? []);
    const entries = settings ? brandProviderInstanceEntries(derived, settings) : derived;
    const entry = entries.find((candidate) => candidate.instanceId === providerInstanceId);
    const showBadge = entry !== undefined && shouldShowInstanceBadge(entry, entries);
    const anyInstanceBadge = hasInstanceBadge(entries);
    const iconUrl =
      entry?.acpRegistryIconUrl ??
      providers?.find((provider) => provider.instanceId === providerInstanceId)?.iconUrl;
    return {
      displayName: entry?.displayName,
      iconUrl,
      accentColor: entry?.accentColor,
      showBadge,
      anyInstanceBadge,
    };
  }).pipe(
    Atom.withEquality(
      (a: SubagentAvatarBranding, b: SubagentAvatarBranding) =>
        a.displayName === b.displayName &&
        a.iconUrl === b.iconUrl &&
        a.accentColor === b.accentColor &&
        a.showBadge === b.showBadge &&
        a.anyInstanceBadge === b.anyInstanceBadge,
    ),
    Atom.withLabel(`v2-lifecycle:subagent-avatar:${environmentId}:${providerInstanceId}`),
  );
});

const providerSwitchDisplayNameAtom = Atom.family((key: string) => {
  const [environmentId, toInstanceId] = JSON.parse(key) as [EnvironmentId, ProviderInstanceId];
  return Atom.make((get): string => {
    const providers =
      get(serverEnvironment.providersIgnoringCheckedAtAtom(environmentId)) ??
      EMPTY_SERVER_PROVIDERS;
    const settings = get(serverEnvironment.settingsValueAtom(environmentId));
    const derived = deriveProviderInstanceEntries(providers);
    const entries = settings ? applyProviderInstanceSettings(derived, settings, null) : derived;
    return entries.find((entry) => entry.instanceId === toInstanceId)?.displayName ?? toInstanceId;
  }).pipe(Atom.withLabel(`v2-lifecycle:provider-switch-name:${environmentId}:${toInstanceId}`));
});

const modelSwitchProvidersAtom = Atom.family((key: string) => {
  const [environmentId, fromInstanceId, toInstanceId] = JSON.parse(key) as [
    EnvironmentId,
    ProviderInstanceId,
    ProviderInstanceId,
  ];
  return Atom.make((get): ReadonlyArray<ServerProvider> => {
    const providers =
      get(serverEnvironment.providersIgnoringCheckedAtAtom(environmentId)) ??
      EMPTY_SERVER_PROVIDERS;
    const fromProvider = providers.find((candidate) => candidate.instanceId === fromInstanceId);
    const toProvider =
      toInstanceId === fromInstanceId
        ? fromProvider
        : providers.find((candidate) => candidate.instanceId === toInstanceId);
    if (fromProvider === undefined) {
      return toProvider === undefined ? EMPTY_SERVER_PROVIDERS : [toProvider];
    }
    if (toProvider === undefined || fromProvider === toProvider) return [fromProvider];
    return [fromProvider, toProvider];
  }).pipe(
    Atom.withEquality(
      (a: ReadonlyArray<ServerProvider>, b: ReadonlyArray<ServerProvider>) =>
        a === b ||
        (a.length === b.length && a.every((provider, index) => provider === b[index])),
    ),
    Atom.withLabel(
      `v2-lifecycle:model-switch-providers:${environmentId}:${fromInstanceId}:${toInstanceId}`,
    ),
  );
});

export function EnvironmentSubagentAvatar({
  environmentId,
  providerInstanceId,
  ...props
}: {
  readonly environmentId: EnvironmentId;
  readonly providerInstanceId: ProviderInstanceId;
  readonly driver?: ProviderDriverKind | undefined;
  readonly status?: OrchestrationV2TurnItem["status"] | undefined;
}) {
  const branding = useAtomValue(
    subagentAvatarBrandingAtom(JSON.stringify([environmentId, providerInstanceId])),
  );
  return (
    <SubagentAvatar
      {...props}
      displayName={branding.displayName}
      iconUrl={branding.iconUrl}
      accentColor={branding.accentColor}
      showBadge={branding.showBadge}
      anyInstanceBadge={branding.anyInstanceBadge}
    />
  );
}

export function SubagentNotificationLink(props: {
  readonly parentRef: ScopedThreadRef;
  readonly childThreadId: ThreadId;
  readonly taskIds?: ReadonlyArray<NodeId> | undefined;
  readonly outcome: OrchestrationV2Notification["outcome"];
  readonly createdAt: string;
  readonly timestampFormat: TimestampFormat;
  readonly onOpenThread: (threadId: ThreadId) => void;
  readonly fallback: ReactNode;
}) {
  const t = useWebT();
  const thread = useAtomValue(environmentThreadDetails.threadAtom(props.parentRef));
  const subagents = thread?.projection.subagents as ReadonlyArray<OrchestrationV2Subagent> | undefined;
  const agent =
    subagents?.find((candidate) =>
      props.taskIds === undefined
        ? candidate.childThreadId === props.childThreadId
        : props.taskIds.includes(candidate.id),
    ) ?? null;
  if (agent === null) return props.fallback;
  const resumed =
    NOTIFICATION_OUTCOME_STATUS[props.outcome] !== null &&
    subagentResumedSince(agent, props.createdAt);
  return (
    <SubagentTimelineLink
      parentRef={props.parentRef}
      subagentId={agent.id}
      providerInstanceId={agent.providerInstanceId}
      origin={agent.origin}
      status={agent.status}
      driver={agent.driver}
      title={formatSubagentDisplayTitle(agent.title ?? t("chat.subagent"))}
      result={agent.result}
      progress={agent.progress}
      startedAt={agent.startedAt}
      completedAt={agent.completedAt}
      threadId={props.childThreadId}
      onOpenThread={props.onOpenThread}
      {...(resumed
        ? {}
        : {
            event: {
              status: NOTIFICATION_OUTCOME_STATUS[props.outcome],
              label: t(NOTIFICATION_OUTCOME_LABEL[props.outcome]),
              timestamp: formatShortTimestamp(props.createdAt, props.timestampFormat),
            },
          })}
    />
  );
}

function SubagentTimelineLink(props: {
  readonly parentRef: ScopedThreadRef;
  readonly subagentId: NodeId;
  readonly providerInstanceId: ProviderInstanceId;
  readonly origin: OrchestrationV2Subagent["origin"];
  readonly driver: ProviderDriverKind;
  readonly title: string;
  readonly result: string | null;
  readonly progress: string | undefined;
  readonly status: OrchestrationV2TurnItem["status"];
  readonly startedAt: DateTime.Utc | null;
  readonly completedAt: DateTime.Utc | null;
  readonly threadId: ThreadId | null;
  readonly onOpenThread: (threadId: ThreadId) => void;
  readonly event?: {
    readonly status: OrchestrationV2TurnItem["status"] | null;
    readonly label: string;
    readonly timestamp: string;
  };
}) {
  const t = useWebT();
  const threadId = props.threadId;
  const conversationLinks = useTimelineConversationLink();
  const ownThreadId = useTimelineThreadId() ?? props.parentRef.threadId;
  const panelThreadId = usePanelThreadId(ownThreadId) ?? ownThreadId;
  const liveStatus = props.status;
  const status = props.event ? props.event.status : liveStatus;
  const statusLabel = props.event?.label ?? t(subagentStatusVisual(liveStatus).label);
  const result = previewPrefix(props.result ?? "").trim();
  const progress = previewPrefix(props.progress ?? "").trim();
  const settled = SETTLED_SUBAGENT_STATUSES.has(status ?? liveStatus);
  const rawDetail = settled ? result || progress : progress || result;
  const detail = subagentCardDetail(rawDetail ?? null);
  const failed = status === "failed";
  const timing = {
    status: liveStatus,
    startedAt: isoOrNull(props.startedAt),
    completedAt: isoOrNull(props.completedAt),
  };
  const handleClick = () => {
    if (threadId !== null) {
      props.onOpenThread(threadId);
      return;
    }
    const matched = conversationLinks?.subagents.find(
      (entry) =>
        entry.subagentId === props.subagentId &&
        (!entry.driver || entry.driver === props.driver),
    );
    const agentKey =
      matched?.key ?? `native:${props.parentRef.threadId}:${props.driver}:${props.subagentId}`;
    if (conversationLinks?.onOpenAgentsPanel) {
      conversationLinks.onOpenAgentsPanel(agentKey);
    } else {
      const panelRef = rightPanelThreadRef(panelThreadId);
      // A native agent's transcript has a made-up thread id; its own agents are listed with the panel's thread.
      const sourceThreadId = panelThreadId === ownThreadId || ownThreadId.startsWith("native:") ? undefined : ownThreadId;
      openPanelTab(panelRef, (store) => store.openAgents(panelRef, agentKey, sourceThreadId));
    }
  };
  const content = (
    <>
      <EnvironmentSubagentAvatar
        environmentId={props.parentRef.environmentId}
        providerInstanceId={props.providerInstanceId}
        driver={props.driver}
        status={status ?? undefined}
      />
      <span className="min-w-0 flex-1">
        <span className="block truncate text-xs font-medium text-foreground">{props.title}</span>
        <span
          className={cn(
            "block text-2xs leading-relaxed",
            failed ? "text-destructive" : "text-muted-foreground",
          )}
        >
          {detail === null ? (
            statusLabel
          ) : detail.includes("/") && !detail.includes(" ") ? (
            <MiddleTruncate value={detail} showTitle={false} className="flex" />
          ) : (
            <span className="block truncate">{detail}</span>
          )}
        </span>
      </span>
      {detail !== null && (props.event !== undefined || status !== "completed") ? (
        <span
          className={cn("shrink-0 text-xs", failed ? "text-destructive" : "text-muted-foreground")}
        >
          {statusLabel}
        </span>
      ) : null}
      <span className="shrink-0 text-xs text-muted-foreground tabular-nums">
        {props.event ? props.event.timestamp : <SubagentElapsed agent={timing} />}
      </span>
      <ChevronRightIcon
        aria-hidden
        className="size-3.5 shrink-0 text-muted-foreground/60 transition-colors group-hover/subagent:text-foreground"
      />
    </>
  );
  const className =
    "group/subagent flex w-full min-w-0 items-center gap-2.5 rounded-md px-2 py-1.5 text-left";
  return (
    <HintTooltip label={detail ? `${props.title} — ${detail}` : props.title}>
      <button
        type="button"
        data-v2-item-type="subagent"
        aria-label={t("chat.openNamed", { name: props.title })}
        aria-description={statusLabel}
        onClick={handleClick}
        className={cn(
          className,
          "cursor-pointer transition-colors hover:bg-accent/20 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/70",
        )}
      >
        {content}
      </button>
    </HintTooltip>
  );
}

/** A provider switch's handoff row (G16): the provider the thread moved to, and how many turns went with it. */
function ProviderSwitchRow(props: {
  readonly environmentId: EnvironmentId;
  readonly toInstanceId: ProviderInstanceId;
  readonly detail: string | null;
  readonly pending: boolean;
  readonly failed: boolean;
}) {
  const t = useWebT();
  // The projection writes the count into an English title (timeline/projectThread.ts).
  const turns = /^handed off (\d+) turns?$/.exec(props.detail ?? "")?.[1];
  const detail =
    turns === undefined ? props.detail : t(turns === "1" ? "chat.handedOffOne" : "chat.handedOffOther", { count: turns });
  const name = useAtomValue(
    providerSwitchDisplayNameAtom(JSON.stringify([props.environmentId, props.toInstanceId])),
  );

  return (
    <TimelineSystemDivider
      label={t(props.failed ? "chat.switchFailed" : props.pending ? "chat.switchPending" : "chat.switchDone", { provider: name })}
      icon={ArrowRightLeftIcon}
      tone={props.failed ? "danger" : "neutral"}
      detail={detail}
    />
  );
}

/** A same-harness model or effort change. Shows only what changed. */
export function ModelSwitchRow(props: {
  readonly environmentId: EnvironmentId;
  readonly modelSwitch: OrchestrationV2ModelSwitch;
}) {
  const { from, to } = props.modelSwitch;
  const providers = useAtomValue(
    modelSwitchProvidersAtom(JSON.stringify([props.environmentId, from.instanceId, to.instanceId])),
  );
  const change = resolveModelSwitchChange(props.modelSwitch, providers);
  if (change === null) return null;
  const describe = (selection: ModelSelection, effort: string | undefined) => {
    const provider = providers.find((candidate) => candidate.instanceId === selection.instanceId);
    const model = provider?.models.find((candidate) => candidate.slug === selection.model);
    const modelName = model ? getTriggerDisplayModelName(model, provider?.driver) : selection.model;
    return [change.modelChanged ? modelName : null, effort].filter(Boolean).join(" ");
  };
  return (
    <div data-v2-item-type="model_switch">
      <TimelineSystemDivider
        label={`${describe(from, change.effort?.from)} → ${describe(to, change.effort?.to)}`}
      />
    </div>
  );
}

export function HandoffRow(props: {
  readonly environmentId: EnvironmentId;
  readonly endpoints: HandoffEndpoints;
  readonly providers: ReadonlyArray<ServerProvider>;
  readonly pending?: boolean;
  readonly failed?: boolean;
}) {
  const t = useWebT();
  const { from: fromEndpoints, to } = props.endpoints;
  const settings = useAtomValue(serverEnvironment.settingsValueAtom(props.environmentId));
  const derived = deriveProviderInstanceEntries(props.providers);
  const entries = settings ? applyProviderInstanceSettings(derived, settings, null) : derived;
  return (
    <TimelineSystemDivider
      label={t(props.pending ? "chat.handoffPending" : "chat.handoff")}
      icon={ArrowRightLeftIcon}
      showDetailSeparator={false}
      tone={props.failed ? "danger" : "neutral"}
      detail={
        <span className="inline-flex min-w-0 flex-wrap items-center justify-center gap-1.5">
          {fromEndpoints.map((endpoint, index) => (
            <span
              key={`${endpoint.instanceId}:${endpoint.model ?? ""}`}
              className="inline-flex min-w-0 items-center"
            >
              <HandoffEndpoint
                entries={entries}
                instanceId={endpoint.instanceId}
                model={endpoint.model}
              />
              {index < fromEndpoints.length - 1 ? (
                <span aria-hidden="true" className="ml-0.5">
                  ,
                </span>
              ) : null}
            </span>
          ))}
          {fromEndpoints.length > 0 ? (
            <ArrowRightIcon aria-hidden="true" className="size-3 shrink-0" />
          ) : null}
          <HandoffEndpoint entries={entries} instanceId={to.instanceId} model={to.model} />
        </span>
      }
    />
  );
}

function HandoffEndpoint(props: {
  readonly entries: ReadonlyArray<ProviderInstanceEntry>;
  readonly instanceId: ProviderInstanceId;
  readonly model?: string | undefined;
}) {
  const entry = props.entries.find((candidate) => candidate.instanceId === props.instanceId);
  const showBadge = entry !== undefined && shouldShowInstanceBadge(entry, props.entries);
  const model = props.model?.trim();
  const providerModel =
    model === undefined || model.length === 0
      ? undefined
      : entry?.models.find((candidate) => candidate.slug === model);
  const label =
    providerModel !== undefined
      ? getTriggerDisplayModelName(providerModel, entry?.driverKind)
      : model !== undefined && model.length > 0
        ? model
        : (entry?.displayName ?? props.instanceId);
  const labelColor = providerTextColor(
    entry?.driverKind ?? ProviderDriverKind.make(props.instanceId),
  );
  return (
    <Tooltip>
      <TooltipTrigger
        render={
          <span
            tabIndex={0}
            className="inline-flex min-w-0 items-center gap-1.5 rounded-sm focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"
          >
            <ProviderInstanceIcon
              driverKind={entry?.driverKind ?? ProviderDriverKind.make(props.instanceId)}
              displayName={entry?.displayName ?? props.instanceId}
              accentColor={entry?.accentColor}
              acpRegistryAgentId={entry?.acpRegistryAgentId}
              acpRegistryIconUrl={entry?.acpRegistryIconUrl}
              showBadge={showBadge}
              size="compact"
              iconClassName={cn(showBadge && "opacity-60")}
              indicatorBackground="var(--background)"
            />
            <span
              className={cn("truncate font-medium", labelColor.className)}
              style={labelColor.style}
            >
              {label}
            </span>
          </span>
        }
      />
      <TooltipPopup>
        {entry?.displayName ?? props.instanceId} · {label}
      </TooltipPopup>
    </Tooltip>
  );
}
