import { useGT, useLocale } from "gt-react";
import {
  type DecisionItem,
  type DecisionRequestTarget,
  isDecisionItemWaiting,
  targetedHandoffItem,
  targetedHandoffRead,
} from "@goat/client-runtime/state/decision-inbox";
import { AuthOrchestrationOperateScope } from "@goat/contracts";
import { scopedThreadKey } from "@goat/client-runtime/environment";
import { Link, Navigate, useNavigate } from "@tanstack/react-router";
import { useAtomValue } from "@effect/atom-react";
import { AsyncResult, Atom } from "effect/reactivity";
import { useId } from "react";

import { isElectron } from "../../env";
import { useThreadShell } from "../../state/entities";
import { useEnvironment } from "../../state/environments";
import { useEnvironmentScope } from "../../state/session";
import { serverEnvironment } from "../../state/server";
import { buildThreadRouteParams } from "../../threadRoutes";
import { canOpenSideChat } from "../sideChat/sideChat.logic";
import { queueSideChatQuestion } from "../sideChat/sideChatFromComposer";
import { WorkspacePageContainer } from "../WorkspacePageContainer";
import { WorkspacePageHeader } from "../WorkspacePageHeader";
import { HandoffCard } from "../chat/HandoffCard";
import { ComposerPendingApprovalActions } from "../chat/ComposerPendingApprovalActions";
import { ComposerPendingApprovalPanel } from "../chat/ComposerPendingApprovalPanel";
import { Button } from "../ui/button";
import { SidebarInset } from "../ui/sidebar";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../ui/tooltip";
import { DecisionDurableForm } from "./DecisionDurableForm";
import { DecisionUserInputForm } from "./DecisionUserInputForm";
import { useDecisionInbox } from "./useDecisionInbox";

const noHandoff = Atom.make(AsyncResult.initial());

export function DecisionInbox({ target }: { readonly target?: DecisionRequestTarget | undefined }) {
  const gt = useGT();
  const read = targetedHandoffRead(target);
  const result = useAtomValue(
    read === undefined ? noHandoff : serverEnvironment.targetedHandoff(read),
  );
  const handoff =
    target !== undefined && result._tag === "Success"
      ? targetedHandoffItem(target, result.value.item)
      : undefined;
  const loadingHandoff = read !== undefined && result._tag === "Initial";
  const {
    snapshot,
    ordered,
    current,
    drafts,
    decisionDrafts,
    setDecisionDraft,
    submissions,
    skip,
    setAnswers,
    submit,
  } = useDecisionInbox(target, handoff);
  if (
    read !== undefined &&
    !loadingHandoff &&
    handoff === undefined &&
    target?.originTaskId !== undefined &&
    target.originEnvironmentId !== undefined
  ) {
    return (
      <Navigate
        replace
        to="/bot"
        search={{
          task: target.originTaskId,
          attentionEnvironment: target.originEnvironmentId,
          ...(target.originBotId === undefined ? {} : { bot: target.originBotId }),
          ...(target.originDetail === undefined ? {} : { attentionDetail: target.originDetail }),
        }}
      />
    );
  }
  return (
    <SidebarInset>
      <div className="flex h-dvh min-h-0 flex-col overflow-hidden">
        <WorkspacePageHeader electron={isElectron}>
          <h1>{gt("Decisions")}</h1>
        </WorkspacePageHeader>
        <main className="min-h-0 flex-1 overflow-y-auto">
          <WorkspacePageContainer>
            <div className="flex flex-wrap items-center justify-between gap-3">
              <p className="text-sm text-muted-foreground">
                {gt("Pending questions, approvals and decisions from threads.")}
              </p>
              <Button size="sm" variant="outline" render={<Link to="/settings/decision-inbox" />}>
                {gt("Decision inbox and history")}
              </Button>
            </div>
            {snapshot.isLoading || loadingHandoff ? (
              <p role="status">{gt("Loading decisions…")}</p>
            ) : null}
            {snapshot.errors.length > 0 ? (
              <div role="alert">
                <p>{gt("Some decisions could not be loaded.")}</p>
                {snapshot.errors.map(({ ref }) => (
                  <div key={JSON.stringify([ref.environmentId, ref.threadId])}>
                    <Link to="/$environmentId/$threadId" params={buildThreadRouteParams(ref)}>
                      {gt("Open affected thread")}
                    </Link>
                  </div>
                ))}
              </div>
            ) : null}
            {snapshot.unlistedApprovals > 0 ? (
              <p role="status" className="text-sm text-muted-foreground">
                {gt(
                  "{count, plural, one {# older approval is in its thread.} other {# older approvals are in their threads.}} Look for threads marked as waiting for you.",
                  { count: snapshot.unlistedApprovals },
                )}
              </p>
            ) : null}
            {current ? (
              <DecisionCard
                key={current.id}
                item={current}
                drafts={drafts[current.id] ?? {}}
                decisionDraft={decisionDrafts[current.id]}
                onDecisionDraftChange={(next) => setDecisionDraft(current.id, next)}
                submission={submissions[current.id]}
                total={ordered.length}
                onChange={(next) => setAnswers(current.id, next)}
                onSubmit={(response) => submit(current.id, response)}
                onSkip={skip}
                partial={snapshot.isLoading || snapshot.errors.length > 0}
                feedAway={read === undefined && isDecisionItemWaiting(snapshot, current)}
                blockedBySync={
                  snapshot.loadingRefs.some(
                    (ref) =>
                      ref.environmentId === current.ref.environmentId &&
                      ref.threadId === current.ref.threadId,
                  ) ||
                  snapshot.errors.some(
                    ({ ref }) =>
                      ref.environmentId === current.ref.environmentId &&
                      ref.threadId === current.ref.threadId,
                  )
                }
              />
            ) : !loadingHandoff && !snapshot.isLoading && snapshot.errors.length === 0 ? (
              <p role="status">
                {target === undefined
                  ? gt("All caught up. No pending thread requests on connected environments.")
                  : gt("This request is no longer pending or its computer is unavailable.")}
              </p>
            ) : null}
          </WorkspacePageContainer>
        </main>
      </div>
    </SidebarInset>
  );
}

function decisionAge(createdAt: string, locale: string, gt: ReturnType<typeof useGT>) {
  const timestamp = Date.parse(createdAt);
  if (!Number.isFinite(timestamp)) return gt("Unknown age");
  const minutes = Math.max(0, Math.floor((Date.now() - timestamp) / 60000));
  if (minutes === 0) return gt("Just now");
  const format = new Intl.RelativeTimeFormat(locale);
  if (minutes < 60) return format.format(-minutes, "minute");
  if (minutes < 1440) return format.format(-Math.floor(minutes / 60), "hour");
  return format.format(-Math.floor(minutes / 1440), "day");
}

type Inbox = ReturnType<typeof useDecisionInbox>;

function DecisionCard({
  item,
  drafts,
  decisionDraft,
  onDecisionDraftChange,
  submission,
  onChange,
  onSubmit,
  onSkip,
  total,
  partial,
  blockedBySync,
  feedAway,
}: {
  item: DecisionItem;
  drafts: Inbox["drafts"][string];
  decisionDraft: Inbox["decisionDrafts"][string] | undefined;
  onDecisionDraftChange: (draft: Inbox["decisionDrafts"][string]) => void;
  submission: Inbox["submissions"][string] | undefined;
  onChange: (drafts: Inbox["drafts"][string]) => void;
  onSubmit: (response: Parameters<Inbox["submit"]>[1]) => Promise<unknown>;
  onSkip: Inbox["skip"];
  total: number;
  partial: boolean;
  blockedBySync: boolean;
  /** A feed-owned item whose environment's feed is away: shown, not answerable. */
  feedAway: boolean;
}) {
  const gt = useGT();
  const locale = useLocale();
  const titleId = useId();
  const navigate = useNavigate();
  const shell = useThreadShell(item.ref);
  const parentShell = useThreadShell(item.routing.parentRef ?? null);
  const parentTitle = parentShell?.title || item.routing.parentTitle;
  const environment = useEnvironment(item.ref.environmentId);
  const canOperate = useEnvironmentScope(item.ref.environmentId, AuthOrchestrationOperateScope);
  const busy = submission?.phase === "submitting" || submission?.phase === "awaitingProjection";
  // Durable decisions and approval handoffs are answered without the thread's live detail.
  const durable = item.kind === "decision" || item.kind === "handoff";
  const canRespond =
    canOperate &&
    (durable || (!blockedBySync && item.request.responseCapability !== "not_resumable"));
  const disabled = busy || !canRespond;
  return (
    <article aria-labelledby={titleId} className="flex min-w-0 flex-col gap-6 wrap-anywhere">
      <div className="flex flex-col gap-1">
        <h2 id={titleId} className="text-lg font-medium">
          {shell?.title || item.routing.threadTitle || gt("Untitled thread")}
        </h2>
        {parentTitle ? (
          <p className="text-sm text-muted-foreground">
            {gt("Asked by an agent in {thread}", { thread: parentTitle })}
          </p>
        ) : null}
        <p className="text-sm text-muted-foreground">
          {environment?.label || item.ref.environmentId}
        </p>
        <Tooltip>
          <TooltipTrigger
            render={<time dateTime={item.createdAt} className="text-xs text-muted-foreground" />}
          >
            {decisionAge(item.createdAt, locale, gt)}
          </TooltipTrigger>
          <TooltipPopup>{item.createdAt}</TooltipPopup>
        </Tooltip>
        <p aria-live="polite" className="text-sm text-muted-foreground">
          {/* Skipped requests move to the end, so the current card is nearly always
              first; the remaining count is the useful number. */}
          {partial
            ? gt("{count} loaded so far", { count: total })
            : gt("{count, plural, one {# decision waiting} other {# decisions waiting}}", {
                count: total,
              })}
        </p>
      </div>
      {!canOperate ? <p role="status">{gt("This connection cannot answer decisions.")}</p> : null}
      {item.routing.routedTo === "parent" ? (
        <p role="status">
          {parentTitle
            ? gt("{agent} is handling this first. You can still answer.", { agent: parentTitle })
            : gt("Its parent agent is handling this first. You can still answer.")}
        </p>
      ) : null}
      {item.routing.escalation ? (
        <p role="status">
          {gt("Handed to you by {agent}: {reason}", {
            agent: item.routing.escalation.by,
            reason: item.routing.escalation.reason,
          })}
        </p>
      ) : null}
      {blockedBySync && !durable ? (
        <p role="status">{gt("Wait for this thread to reconnect before answering.")}</p>
      ) : null}
      {item.kind === "decision" ? (
        <DecisionDurableForm
          item={item}
          draft={decisionDraft}
          disabled={disabled}
          onChange={onDecisionDraftChange}
          onSubmit={onSubmit}
        />
      ) : item.kind === "user_input" && item.request.responseCapability === "not_resumable" ? (
        <p role="status">
          {gt("Provider process is gone. Open the thread to interrupt or restart the run.")}
        </p>
      ) : null}
      {item.kind === "handoff" ? (
        <HandoffCard
          environmentId={item.ref.environmentId}
          handoff={item.handoff}
          inherited={false}
          offline={feedAway}
        />
      ) : null}
      {item.kind === "approval" ? (
        <>
          <ComposerPendingApprovalPanel approval={item.request} pendingCount={1} />
          <div className="flex flex-wrap items-center gap-2">
            <ComposerPendingApprovalActions
              requestId={item.request.requestId}
              options={item.request.options}
              isResponding={busy}
              canRespond={canRespond}
              disabled={disabled}
              onRespondToApproval={(_, decision) => onSubmit(decision)}
            />
          </div>
        </>
      ) : item.kind === "user_input" ? (
        <DecisionUserInputForm
          item={item}
          drafts={drafts}
          disabled={disabled}
          sideChatAvailable={canOpenSideChat(shell)}
          onChange={onChange}
          onSubmit={onSubmit}
          onSideChat={(prompt) => {
            queueSideChatQuestion(scopedThreadKey(item.ref), item.ref, prompt);
            void navigate({
              to: "/$environmentId/$threadId",
              params: buildThreadRouteParams(item.ref),
            });
          }}
        />
      ) : null}
      {submission?.phase === "submitting" ? <p role="status">{gt("Sending answer…")}</p> : null}
      {submission?.phase === "awaitingProjection" ? (
        <p role="status">{gt("Answer sent. Waiting for the thread to update…")}</p>
      ) : null}
      {submission?.phase === "failed" ? <p role="alert">{submission.message}</p> : null}
      <div className="flex flex-wrap items-center gap-2">
        <Button type="button" variant="outline" disabled={busy || total < 2} onClick={onSkip}>
          {gt("Skip")}
        </Button>
        <Button
          variant="ghost"
          render={<Link to="/$environmentId/$threadId" params={buildThreadRouteParams(item.ref)} />}
        >
          {gt("Go to thread")}
        </Button>
      </div>
    </article>
  );
}
