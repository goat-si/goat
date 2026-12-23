// Main floating detail well for the selected Inbox item: watches the selected thread for full
// live request data, renders header with thread/machine/project context + Open thread button,
// delegates to DecisionCardBody / ApprovalCardBody / QuestionCardBody, and auto-advances on resolve.
import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { useAtomValue } from "@effect/atom-react";
import {
  orderDecisionQueue,
  type DecisionItem,
} from "../lib/decisionInboxAtoms";
import { Button } from "../components/ui/button";
import { CheckIcon, ChevronRightIcon } from "../components/solar";
import {
  deriveThreadCached,
  useOptionalHostClient,
  useOptionalHostNow,
} from "../host/HostProvider.tsx";
import type { HostClient } from "../host/client.ts";
import { isOwnerOnlyRequestId } from "@goat2/client/inbox-requests";
import { cardProjectLabel } from "@goat2/contracts-rs";
import { effectiveThreadCwd } from "../host/threadCwd.ts";
import { setActiveInboxThreadId } from "./inboxSelection.ts";
import type { ThreadCard } from "../host/wire.ts";
import { useWebT } from "../i18n/index.ts";
import { useLatestRef } from "../lib/useLatest.ts";
import { decisionInbox } from "../state/decisionInbox";
import { useThreadShell } from "../state/entities";
import { dockRequests } from "../dock/requests.ts";
import { inboxCardRows, type InboxCardRow } from "./feed";
import { DecisionCardBody } from "./InboxDecisionCard";
import { ApprovalCardBody, HandoffCardBody, QuestionCardBody } from "./InboxRequestCards";
import { CodexHooksInboxPanel, codexHooksInboxTarget } from "../codexHooks/CodexHooksInboxPanel.tsx";
import {
  buildInboxEntries,
  decisionAge,
  extractDecisionView,
  itemKindLabel,
  liveRequestForItem,
  nextSelectionAfterResolve,
  resolveInboxItemMeta,
  resolveInboxSubmission,
  type InboxFilter,
} from "./inboxModel";
import { inboxSourceAtom } from "./source";
import { releaseHeldAnswers } from "./uncertainAnswers";
import { InboxDetailLoadingSkeleton, humanizeInboxReason } from "./InboxStates";
import "./inbox.css";
import "../motion/microMotion.css";

const NOOP_SUBSCRIBE = () => () => {};

function useLiveHostThread(hostClient: HostClient | null, threadId: string | null) {
  // One subscribe pair per host client: React Compiler keeps these functions while hostClient stays the same.
  const subscribe = hostClient ? (cb: () => void) => hostClient.subscribe(cb) : NOOP_SUBSCRIBE;
  const subscribeStatus =
    hostClient && typeof hostClient.watchHostStatus === "function"
      ? (cb: () => void) => hostClient.watchHostStatus(() => cb())
      : NOOP_SUBSCRIBE;

  // ratchet-allow react-effect-hooks -- subscribes to the selected inbox thread to load full request options and approval context
  useEffect(() => {
    if (!hostClient || !threadId || typeof hostClient.watchThread !== "function") return;
    return hostClient.watchThread(threadId);
  }, [hostClient, threadId]);

  const threadView = useSyncExternalStore(
    subscribe,
    () => (hostClient && threadId ? hostClient.getSnapshot().state.threads[threadId] : undefined),
    () => undefined,
  );
  const card = useSyncExternalStore(
    subscribe,
    () => (hostClient && threadId ? hostClient.getSnapshot().state.cards[threadId] : undefined),
    () => undefined,
  );
  const decisionFreeText = useSyncExternalStore(
    subscribeStatus,
    () =>
      hostClient && typeof hostClient.decisionFreeText === "function"
        ? hostClient.decisionFreeText()
        : null,
    () => null,
  );
  const derived = deriveThreadCached(threadView?.caughtUp ? threadView : undefined);
  const hasOlder = threadView?.hasOlder === true;
  const itemCount = threadView?.lines.length ?? 0;
  const openDock =
    derived.openRequests.length > 0
      ? dockRequests(
          derived.openRequests.filter((r) => r.kind !== "usage_limit"),
          derived.requestItems,
          { decisionFreeText: decisionFreeText !== false },
        )
      : null;
  const unloadedKey =
    openDock && openDock.unloaded.size > 0 ? [...openDock.unloaded].sort().join(",") : "";
  const lastReadOlderRef = useRef<string | null>(null);

  // ratchet-allow react-effect-hooks -- pages older lines once per unloaded request set if an open request's waiting item is outside the tail window
  useEffect(() => {
    if (!unloadedKey || !hasOlder || !hostClient || !threadId) return;
    const requestKey = `${threadId}\0${unloadedKey}\0${itemCount}`;
    if (lastReadOlderRef.current === requestKey) return;
    lastReadOlderRef.current = requestKey;
    hostClient.readOlder(threadId);
  }, [hasOlder, hostClient, itemCount, threadId, unloadedKey]);

  return { derived, card, decisionFreeText, openDock };
}

function SelectedItemDetail({
  item,
  onOpenThread,
  onSkip,
  onResolved,
  onOpenComputerUseSettings,
}: {
  readonly item: DecisionItem;
  readonly onOpenThread: (threadId: string) => void;
  readonly onSkip: (id: string) => void;
  readonly onResolved: (id: string) => void;
  readonly onOpenComputerUseSettings?: (() => void) | undefined;
}) {
  const t = useWebT();
  const hostClient = useOptionalHostClient();
  const now = useOptionalHostNow();
  const nowMs = now().getTime();
  const source = useAtomValue(inboxSourceAtom);
  const meta = resolveInboxItemMeta(item, source);
  const shell = useThreadShell(item.ref);
  const parentShell = useThreadShell(item.routing.parentRef ?? null);
  const live = useLiveHostThread(hostClient, meta.threadId);
  const [submitting, setSubmitting] = useState(false);
  const [failure, setFailure] = useState<{ readonly requestId: string; readonly message: string } | null>(null);
  // The request this card shows, kept while it is open: a newer ask of the same thread never replaces it mid-answer.
  const [shownRequestId, setShownRequestId] = useState<string | null>(null);
  const mountedRef = useRef(true);
  const itemThreadId = meta.threadId;
  // ratchet-allow react-effect-hooks -- guards async submission state updates if the user switches away mid-request, and lets a reopened card answer afresh
  useEffect(() => {
    mountedRef.current = true;
    releaseHeldAnswers(itemThreadId);
    return () => {
      mountedRef.current = false;
    };
  }, [itemThreadId]);

  const card: ThreadCard | undefined = live.card ?? source.cards[meta.threadId];
  const title = shell?.title || card?.title || item.routing.threadTitle || t("inbox.untitledThread");
  const parentTitle = parentShell?.title || item.routing.parentTitle;
  const machineName = meta.machine ? meta.machine.name || meta.machine.nodeId : null;
  const threadCwd = effectiveThreadCwd(card) ?? undefined;
  const projectLabel = card ? cardProjectLabel(card) : null;
  const kindLabel = itemKindLabel(item, t);

  const sourceThread = source.threads[meta.threadId];
  const liveOpen =
    liveRequestForItem(item, meta, live.derived.openRequests, shownRequestId) ??
    liveRequestForItem(item, meta, sourceThread?.open ?? [], shownRequestId);
  const requestId = liveOpen?.requestId ?? shownRequestId ?? meta.requestId;
  if (liveOpen !== null && liveOpen.requestId !== shownRequestId) setShownRequestId(liveOpen.requestId);
  const error = failure?.requestId === requestId ? failure.message : null;
  // The other machine refuses this answer from anywhere but its own app: show what it asks, with no live controls.
  const ownerOnlyMachine = machineName !== null && isOwnerOnlyRequestId(requestId) ? machineName : null;

  const effectiveDock =
    live.openDock ??
    (sourceThread
      ? dockRequests(
          sourceThread.open.filter((r) => r.kind !== "usage_limit"),
          sourceThread.items,
          { decisionFreeText: live.decisionFreeText !== false },
        )
      : null);

  const decisionView = extractDecisionView({
    item,
    meta,
    liveOpen,
    decisionFreeText: live.decisionFreeText !== false,
  });

  const codexHooks =
    item.kind === "approval"
      ? codexHooksInboxTarget({
          threadId: meta.threadId,
          machine: meta.machine,
          card,
          requestId,
          hostRequestKind: meta.hostItem?.pending?.approval?.kind,
          liveApprovals: effectiveDock?.approvals ?? [],
          summary: item.request.detail ?? meta.hostItem?.title,
          truncated: meta.truncated,
        })
      : null;

  const submitToHost = async (
    body:
      | { readonly outcome: string }
      | { readonly outcome: "answered"; readonly answers: Record<string, string | string[]> }
      | { readonly outcome: "answered"; readonly text: string }
      | { readonly outcome: "decided"; readonly optionId: string },
    requestIdOverride?: string,
  ) => {
    if (submitting || ownerOnlyMachine !== null) return;
    const hostHasAuthRequestId =
      meta.hostItem === undefined ||
      Boolean(meta.hostItem.pending?.requestId?.trim()) ||
      Boolean(meta.hostItem.dock?.requestId?.trim());
    if (
      requestIdOverride === undefined &&
      (decisionView === null || decisionView.truncated) &&
      liveOpen === null &&
      (meta.truncated || !hostHasAuthRequestId)
    ) {
      return;
    }
    setSubmitting(true);
    setFailure(null);
    const result = await resolveInboxSubmission({
      threadId: meta.threadId,
      requestId: requestIdOverride ?? decisionView?.requestId ?? requestId,
      machine: meta.machine,
      body,
      hostClient,
      t,
    });
    if (mountedRef.current) {
      setSubmitting(false);
      if (!result.ok) {
        setFailure({ requestId, message: result.message });
        return;
      }
    } else if (!result.ok) {
      return;
    }
    onResolved(item.id);
  };

  const disabled = !source.connected || ownerOnlyMachine !== null;
  // A choice belongs to one request: another machine's item keeps its id when its thread asks again.
  const requestKey = item.id + "\0" + requestId;
  // Preserve #6023 offline isolation: never render cached private request details while disconnected.
  if (!source.connected) {
    return (
      <div data-inbox-detail={item.id} className="goat2-inbox-detail">
        <div className="goat2-inbox-empty-well">
          <div
            role="status"
            data-inbox-offline=""
            className="flex max-w-md flex-col items-center gap-2 rounded-xl border border-[var(--border-subtle)] bg-[var(--surface-code-well)] px-5 py-4 text-center"
          >
            <p className="m-0 text-[max(12px,0.875rem)] font-medium text-foreground">{t("context.offline")}</p>
            <p className="m-0 text-[max(12px,0.75rem)] leading-relaxed text-muted-foreground">
              {t("inbox.error.notConnected")}
            </p>
          </div>
        </div>
      </div>
    );
  }

  return (
    <div data-inbox-detail={item.id} data-goat-view-enter="" className="goat2-inbox-detail">
      <header className="goat2-inbox-detail-header">
        <div className="goat2-inbox-detail-header-meta">
          <h1 className="goat2-inbox-detail-title">{title}</h1>
          <div className="goat2-inbox-detail-subline">
            <span>{kindLabel}</span>
            {machineName ? (
              <>
                <span aria-hidden="true">·</span>
                <span>{t("inbox.onMachine", { machine: machineName })}</span>
              </>
            ) : null}
            {projectLabel ? (
              <>
                <span aria-hidden="true">·</span>
                <span>{projectLabel}</span>
              </>
            ) : null}
            {parentTitle ? (
              <>
                <span aria-hidden="true">·</span>
                <span>{t("inbox.askedByAgentIn", { parent: parentTitle })}</span>
              </>
            ) : null}
          </div>
        </div>
        <Button
          type="button"
          size="sm"
          variant="outline"
          data-inbox-open-thread=""
          onClick={() => onOpenThread(meta.threadId)}
          className="shrink-0"
        >
          <span>{t("inbox.openThread")}</span>
          <ChevronRightIcon className="size-3.5" aria-hidden />
        </Button>
      </header>

      <div className="goat2-inbox-detail-scroll">
        <div className="goat2-inbox-detail-inner">
          {item.routing.escalation ? (
            <div
              data-inbox-escalation=""
              className="rounded-xl border border-[var(--border-subtle)] bg-[var(--surface-code-well)] px-3.5 py-2.5 text-[max(12px,0.75rem)] text-foreground/85"
            >
              {t("inbox.escalatedBy", {
                by: item.routing.escalation.by,
                reason: humanizeInboxReason(item.routing.escalation.reason),
              })}
            </div>
          ) : null}

          {item.routing.routedTo === "parent" ? (
            <div
              data-inbox-parent-handling=""
              className="rounded-xl border border-[var(--border-subtle)] bg-[var(--surface-code-well)] px-3.5 py-2.5 text-[max(12px,0.75rem)] text-muted-foreground"
            >
              {t("inbox.parentHandling", {
                parent: parentTitle || t("inbox.parentFallback"),
              })}
            </div>
          ) : null}

          {error ? (
            <div
              role="alert"
              data-inbox-error=""
              className="rounded-xl border border-[var(--goat2-danger-border,var(--signal-danger))] bg-[color-mix(in_srgb,var(--signal-danger)_8%,var(--surface-well))] px-3.5 py-2.5 text-[max(12px,0.75rem)] text-[var(--goat2-danger,var(--signal-danger))]"
            >
              {error}
            </div>
          ) : null}

          {ownerOnlyMachine !== null ? (
            <div
              role="status"
              data-inbox-owner-only=""
              className="rounded-xl border border-[var(--border-subtle)] bg-[var(--surface-code-well)] px-3.5 py-2.5 text-[max(12px,0.75rem)] text-foreground/85"
            >
              {t("inbox.answerOnMachine", { machine: ownerOnlyMachine })}
            </div>
          ) : null}

          {decisionView ? (
            <DecisionCardBody
              key={requestKey}
              decision={decisionView}
              threadId={meta.threadId}
              cwd={threadCwd}
              createdAt={item.createdAt}
              nowMs={nowMs}
              disabled={disabled}
              submitting={submitting}
              onSubmit={(body) => submitToHost(body)}
              onSkip={() => onSkip(item.id)}
              onOpenThread={() => onOpenThread(meta.threadId)}
            />
          ) : item.kind === "approval" && codexHooks ? (
            <CodexHooksInboxPanel
              key={item.id}
              target={codexHooks}
              requestId={codexHooks.requestId ?? requestId}
              createdAt={item.createdAt}
              nowMs={nowMs}
              submitting={submitting}
              onDecline={() => {
                if (codexHooks.requestId !== null) void submitToHost({ outcome: "decline" }, codexHooks.requestId);
              }}
            />
          ) : item.kind === "approval" ? (
            <ApprovalCardBody
              key={requestKey}
              item={item}
              requestId={requestId}
              threadId={meta.threadId}
              liveDock={effectiveDock}
              createdAt={item.createdAt}
              nowMs={nowMs}
              disabled={disabled}
              submitting={submitting}
              onRespond={(decision) => submitToHost({ outcome: decision })}
              onSkip={() => onSkip(item.id)}
              onOpenComputerUseSettings={onOpenComputerUseSettings}
            />
          ) : item.kind === "user_input" ? (
            <QuestionCardBody
              key={requestKey}
              item={item}
              requestId={requestId}
              threadId={meta.threadId}
              machine={meta.machine}
              cwd={threadCwd}
              liveDock={effectiveDock}
              hostClient={hostClient}
              createdAt={item.createdAt}
              nowMs={nowMs}
              disabled={disabled}
              submitting={submitting}
              onSubmitBody={(body) => submitToHost(body)}
              onResolved={() => onResolved(item.id)}
              onSkip={() => onSkip(item.id)}
              onOpenThread={() => onOpenThread(meta.threadId)}
            />
          ) : item.kind === "handoff" ? (
            <HandoffCardBody
              key={item.id}
              requestId={meta.requestId}
              threadId={meta.threadId}
              machine={meta.machine}
              liveDock={effectiveDock}
              hostClient={hostClient}
              disabled={disabled}
              submitting={submitting}
              onResolve={(outcome) => submitToHost({ outcome })}
              onOpenThread={() => onOpenThread(meta.threadId)}
            />
          ) : null}
        </div>
      </div>
    </div>
  );
}

function SelectedCardRowDetail({
  row,
  onOpenThread,
}: {
  readonly row: InboxCardRow;
  readonly onOpenThread: (threadId: string) => void;
}) {
  const t = useWebT();
  const now = useOptionalHostNow();
  const title = row.title || t("inbox.untitledThread");
  const summary = row.summary || t("inbox.needsYouFallback");

  return (
    <div data-inbox-detail={`card:${row.key}`} data-goat-view-enter="" className="goat2-inbox-detail">
      <header className="goat2-inbox-detail-header">
        <div className="goat2-inbox-detail-header-meta">
          <h1 className="goat2-inbox-detail-title">{title}</h1>
          <div className="goat2-inbox-detail-subline">
            <span>{t("inbox.kind.needsYou")}</span>
            {row.machineName ? (
              <>
                <span aria-hidden="true">·</span>
                <span>{t("inbox.onMachine", { machine: row.machineName })}</span>
              </>
            ) : null}
            <span aria-hidden="true">·</span>
            <time dateTime={row.at}>{decisionAge(row.at, t, now().getTime())}</time>
          </div>
        </div>
        {!row.outdated ? (
          <Button
            type="button"
            size="sm"
            variant="outline"
            data-inbox-open-thread=""
            onClick={() => onOpenThread(row.key)}
            className="shrink-0"
          >
            <span>{t("inbox.openThread")}</span>
            <ChevronRightIcon className="size-3.5" aria-hidden />
          </Button>
        ) : null}
      </header>
      <div className="goat2-inbox-detail-scroll">
        <div className="goat2-inbox-detail-inner">
          <section className="goat2-inbox-card">
            <p className="m-0 text-[max(12px,0.875rem)] font-medium text-foreground">{summary}</p>
            <p className="m-0 text-[max(12px,0.75rem)] text-muted-foreground">
              {row.outdated
                ? t("inbox.updateRemote", { machine: row.machineName ?? "" })
                : t("inbox.unwatchedNotice")}
            </p>
            {!row.outdated ? (
              <div>
                <Button size="sm" variant="default" onClick={() => onOpenThread(row.key)}>
                  {t("inbox.openThread")}
                  <ChevronRightIcon className="size-3.5" aria-hidden />
                </Button>
              </div>
            ) : null}
          </section>
        </div>
      </div>
    </div>
  );
}

export interface InboxDetailProps {
  readonly selectedKey: string | null;
  readonly onSelectKey: (key: string | null) => void;
  readonly query: string;
  readonly filter: InboxFilter;
  readonly onClearFilters?: () => void;
  readonly skipOrder?: ReadonlyArray<string>;
  readonly onSkipItem?: (id: string, activeIds?: ReadonlyArray<string>) => void;
  readonly onOpenThread: (threadId: string) => void;
  readonly onOpenComputerUseSettings?: () => void;
}

export function InboxDetail({
  selectedKey,
  onSelectKey,
  query,
  filter,
  onClearFilters,
  skipOrder = [],
  onSkipItem,
  onOpenThread,
  onOpenComputerUseSettings,
}: InboxDetailProps) {
  const t = useWebT();
  const snapshot = useAtomValue(decisionInbox.itemsAtom);
  const source = useAtomValue(inboxSourceAtom);
  const items = orderDecisionQueue(snapshot.items, skipOrder);
  const cardRows = inboxCardRows(source);
  const { entries } = buildInboxEntries(items, cardRows, source, filter, query, t);

  const selectedEntry =
    (selectedKey ? entries.find((entry) => entry.key === selectedKey) : undefined) ??
    entries.find((entry) => entry.kind === "item" || !entry.row.outdated) ??
    null;
  const activeSelectedKeyRef = useLatestRef<string | null>(selectedEntry?.key ?? null);
  const selectedInboxThreadId =
    selectedEntry === null
      ? null
      : selectedEntry.kind === "item"
        ? resolveInboxItemMeta(selectedEntry.item, source).threadId
        : selectedEntry.row.key;
  // ratchet-allow react-effect-hooks -- Publish the visible Inbox detail thread to the notification coordinator and clear on unmount.
  useEffect(() => {
    setActiveInboxThreadId(selectedInboxThreadId);
    return () => setActiveInboxThreadId(null);
  }, [selectedInboxThreadId]);

  const hasUnfilteredItems = items.length + cardRows.length > 0;
  const hasActiveFilter = filter !== "all" || query.trim().length > 0;

  if (selectedEntry === null) {
    if (snapshot.isLoading) {
      return <InboxDetailLoadingSkeleton />;
    }

    if (!source.connected && !hasUnfilteredItems) {
      return (
        <main aria-label={t("inbox.detailAria")} className="goat2-inbox-detail">
          <div className="goat2-inbox-empty-well">
            <div
              role="status"
              data-inbox-offline=""
              className="flex max-w-md flex-col items-center gap-2 rounded-xl border border-[var(--border-subtle)] bg-[var(--surface-code-well)] px-5 py-4 text-center"
            >
              <p className="m-0 text-[max(12px,0.875rem)] font-medium text-foreground">{t("context.offline")}</p>
              <p className="m-0 text-[max(12px,0.75rem)] leading-relaxed text-muted-foreground">
                {t("inbox.error.notConnected")}
              </p>
            </div>
          </div>
        </main>
      );
    }

    if (hasUnfilteredItems && hasActiveFilter) {
      return (
        <main aria-label={t("inbox.detailAria")} className="goat2-inbox-detail">
          <div className="goat2-inbox-empty-well">
            <div
              role="status"
              data-inbox-filtered-empty=""
              className="flex max-w-sm flex-col items-center gap-2 text-center"
            >
              <p className="m-0 text-[max(12px,0.875rem)] font-medium text-foreground">{t("inbox.filteredEmptyTitle")}</p>
              <p className="m-0 text-[max(12px,0.75rem)] text-muted-foreground">{t("inbox.filteredEmptyDescription")}</p>
              {onClearFilters ? (
                <Button size="sm" variant="outline" onClick={onClearFilters} className="mt-2">
                  {t("inbox.clearFilters")}
                </Button>
              ) : null}
            </div>
          </div>
        </main>
      );
    }

    if (hasUnfilteredItems) {
      return (
        <main aria-label={t("inbox.detailAria")} className="goat2-inbox-detail">
          <div className="goat2-inbox-empty-well">
            <p className="m-0 text-[max(12px,0.75rem)] text-muted-foreground">{t("inbox.selectPrompt")}</p>
          </div>
        </main>
      );
    }

    return (
      <main aria-label={t("inbox.detailAria")} className="goat2-inbox-detail">
        <div className="goat2-inbox-empty-well">
          <div
            role="status"
            data-inbox-empty=""
            className="flex max-w-md flex-col items-center gap-2.5 text-center"
          >
            <span className="inline-flex size-9 items-center justify-center rounded-full border border-border bg-muted/30 text-muted-foreground">
              <CheckIcon className="size-4" aria-hidden />
            </span>
            <h1 className="m-0 text-[max(12px,0.875rem)] font-semibold text-foreground">{t("inbox.emptyTitle")}</h1>
            <p className="m-0 text-[max(12px,0.75rem)] leading-relaxed text-muted-foreground">
              {t("inbox.emptyDescription")}
            </p>
          </div>
        </div>
      </main>
    );
  }

  return (
    <main aria-label={t("inbox.detailAria")} className="goat2-inbox-detail">
      {selectedEntry.kind === "item" ? (
        <SelectedItemDetail
          key={selectedEntry.item.id}
          item={selectedEntry.item}
          onOpenThread={onOpenThread}
          onSkip={(id) => {
            onSkipItem?.(
              id,
              snapshot.items.map((entry) => entry.id),
            );
            const nextKey = nextSelectionAfterResolve(entries, id);
            onSelectKey(nextKey);
          }}
          onResolved={(id) => {
            if (activeSelectedKeyRef.current !== id) return;
            const nextKey = nextSelectionAfterResolve(entries, id);
            onSelectKey(nextKey);
          }}
          onOpenComputerUseSettings={onOpenComputerUseSettings}
        />
      ) : (
        <SelectedCardRowDetail row={selectedEntry.row} onOpenThread={onOpenThread} />
      )}
    </main>
  );
}
