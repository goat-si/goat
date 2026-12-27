// Lifted from GOAT 1 PullRequestTimelineTab.tsx @ 916b5ccc1b2, with GOAT 2 discussion callbacks.
import { useContext, useState, type ReactNode, Children, isValidElement } from "react";
import type { PullRequestActivity, PullRequestActor, PullRequestReaction } from "@goat2/contracts";
import { LegendList } from "@legendapp/list/react";
import { ChevronDownIcon, CircleCheckIcon, CircleXIcon, CircleDashedIcon, FileCodeIcon as FileCode2Icon, GitCommitIcon as GitCommitHorizontalIcon, MessageSquareIcon } from "../solar";
import { cn } from "../../lib/utils";
import { Collapsible, CollapsiblePanel, CollapsibleTrigger } from "../ui/collapsible";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../ui/tooltip";
import { PullRequestMarkdown } from "./PullRequestMarkdown";
import { suggestionOriginal } from "../../forge/suggestionOriginal";
import type { PullRequestThreadComment } from "@goat2/contracts";
import { RelativeTime } from "../RelativeTime";
import { GOAT2_ENVIRONMENT_ID } from "../../environment";
import { safeHttpUrl } from "../../safeHttpUrl";
import { PullRequestGlyph } from "./pullRequestIcons";
import { PullRequestMoreReplies } from "./PullRequestMoreReplies";
import { PullRequestEditButton } from "./PullRequestEditButton";
import { PullRequestMarkdownTextarea } from "./PullRequestMarkdownTextarea";
import { PullRequestReactionBar } from "./PullRequestReactions";
import { PullRequestDiscussionContext } from "./PullRequestDiscussionContext";
import { Button } from "../ui/button";
import { useWebLocale, useWebT, type WebTranslationKey } from "../../i18n/index";
import "../../i18n/groups/prDetail";
import { READ_ONLY_REACTION_NAME_KEYS } from "../../forge/pullRequestReactionText";
import { buildPullRequestTimeline, groupPullRequestTimelineConversations, isPullRequestVerdictStale, newestPullRequestCommitAt, pullRequestReviewOutcome, type PullRequestTimelineEvent, type PullRequestTimelineRow, type PullRequestTimelineThread, type PullRequestReviewOutcome, type TimelineSummary } from "./pullRequestDetail.logic";

type PullRequestCommentWithHunk = PullRequestThreadComment;

const REVIEW_OUTCOME_PRESENTATION = {
  approved: {
    labelKey: "prDetail.approved",
    staleLabelKey: "prDetail.approvedEarlier",
    Icon: CircleCheckIcon,
    toneClassName: "text-success-foreground",
    ringClassName: "ring-2 ring-success",
    staleRingClassName: "ring-2 ring-[color-mix(in_srgb,var(--success)_35%,var(--background))]",
    badgeVariant: "success",
  },
  "changes-requested": {
    labelKey: "prDetail.changesRequested",
    staleLabelKey: "prDetail.changesRequestedEarlier",
    Icon: CircleXIcon,
    toneClassName: "text-destructive",
    ringClassName: "ring-2 ring-destructive",
    staleRingClassName: "ring-2 ring-[color-mix(in_srgb,var(--destructive)_35%,var(--background))]",
    badgeVariant: "error",
  },
  dismissed: {
    labelKey: "prDetail.reviewDismissed",
    staleLabelKey: "prDetail.reviewDismissedEarlier",
    Icon: CircleDashedIcon,
    toneClassName: "text-muted-foreground/70",
    ringClassName: "ring-2 ring-muted-foreground/60",
    staleRingClassName:
      "ring-2 ring-[color-mix(in_srgb,var(--contrast-muted-foreground)_30%,var(--background))]",
    badgeVariant: "outline",
  },
} as const satisfies Record<
  PullRequestReviewOutcome,
  {
    labelKey: WebTranslationKey;
    staleLabelKey: WebTranslationKey;
    Icon: typeof CircleCheckIcon;
    toneClassName: string;
    ringClassName: string;
    staleRingClassName: string;
    badgeVariant: "success" | "error" | "outline";
  }
>;

function pullRequestReviewOutcomeToneClassName(outcome: PullRequestReviewOutcome): string {
  return REVIEW_OUTCOME_PRESENTATION[outcome].toneClassName;
}

// Mix rings with the background to prevent avatars showing through their overlap.
function pullRequestReviewOutcomeRingClassName(
  outcome: PullRequestReviewOutcome,
  stale = false,
): string {
  const presentation = REVIEW_OUTCOME_PRESENTATION[outcome];
  return stale ? presentation.staleRingClassName : presentation.ringClassName;
}

function pullRequestReviewOutcomeStaleLabelKey(outcome: PullRequestReviewOutcome): WebTranslationKey {
  return REVIEW_OUTCOME_PRESENTATION[outcome].staleLabelKey;
}

function PullRequestReviewOutcomeIcon({
  outcome,
  className,
}: {
  outcome: PullRequestReviewOutcome;
  className?: string;
}) {
  const presentation = REVIEW_OUTCOME_PRESENTATION[outcome];
  return (
    <presentation.Icon
      aria-hidden
      className={cn("size-3.5 shrink-0", presentation.toneClassName, className)}
    />
  );
}

function pullRequestReviewOutcomeLabelKey(outcome: PullRequestReviewOutcome): WebTranslationKey {
  return REVIEW_OUTCOME_PRESENTATION[outcome].labelKey;
}

function PullRequestActorAvatar({
  actor,
  className,
}: {
  actor: PullRequestActor | null;
  className?: string;
}) {
  const login = actor?.login ?? "ghost";
  const avatarUrl = actor?.avatarUrl ?? null;
  const [failedAvatarUrl, setFailedAvatarUrl] = useState<string | null>(null);
  return avatarUrl === null || failedAvatarUrl === avatarUrl ? (
    <span
      aria-hidden
      className={cn(
        "flex size-4 shrink-0 items-center justify-center rounded-full bg-muted text-3xs font-medium text-muted-foreground",
        className,
      )}
    >
      {[...login][0]?.toUpperCase()}
    </span>
  ) : (
    <img
      aria-hidden
      alt=""
      src={avatarUrl}
      loading="lazy"
      className={cn("size-4 shrink-0 rounded-full bg-muted object-cover", className)}
      onError={() => setFailedAvatarUrl(avatarUrl)}
    />
  );
}

function separatorKey(segment: ReactNode): string {
  return `separator:${isValidElement(segment) ? String(segment.key) : String(segment)}`;
}

function PullRequestMetaLine({
  children,
  className,
}: {
  children: ReactNode;
  className?: string;
}) {
  const segments = Children.toArray(children);
  return (
    <span className={cn("flex min-w-0 items-center gap-1.5", className)}>
      {segments.flatMap((segment, index) =>
        index === 0
          ? segment
          : [
              <span
                aria-hidden
                className="shrink-0 text-muted-foreground/50"
                key={separatorKey(segment)}
              >
                ·
              </span>,
              segment,
            ],
      )}
    </span>
  );
}

function TimelineBody({ body, markdown, cwd, suggestions = false, suggestionBefore }: { body: string; markdown: boolean; cwd: string; suggestions?: boolean; suggestionBefore?: string | undefined }) {
  return <div className="mt-3">{markdown ? <PullRequestMarkdown text={body} cwd={cwd} environmentId={GOAT2_ENVIRONMENT_ID} threadRef={null} suggestions={suggestions} suggestionBefore={suggestionBefore} /> : <p className="whitespace-pre-wrap text-xs text-muted-foreground">{body}</p>}</div>;
}
function ActorName({ actor }: { actor: PullRequestActor | null }) {
  return <span className="font-semibold text-foreground">{actor?.login ?? "ghost"}</span>;
}

function TimelineMarker({
  children,
  className,
}: {
  children: ReactNode;
  className?: string | undefined;
}) {
  return (
    <span
      className={cn(
        "absolute left-0 top-1/2 z-10 flex size-8 -translate-y-1/2 items-center justify-center bg-background",
        className,
      )}
    >
      {children}
    </span>
  );
}

function IconMarker({ icon, className }: { icon: ReactNode; className?: string | undefined }) {
  return (
    <TimelineMarker className={className}>
      <span className="flex size-7 items-center justify-center bg-background text-muted-foreground">
        {icon}
      </span>
    </TimelineMarker>
  );
}

function ActorTimelineMarker({
  actors,
  className,
  fallback,
  muted = false,
}: {
  actors: ReadonlyArray<PullRequestActor>;
  className?: string | undefined;
  fallback: ReactNode;
  muted?: boolean;
}) {
  const actor = actors[0];
  return actor === undefined ? (
    <IconMarker className={className} icon={fallback} />
  ) : (
    <TimelineMarker className={className}>
      <PullRequestActorAvatar
        actor={actor}
        className={cn(
          "size-7 bg-muted text-3xs transition-opacity",
          muted && "opacity-45 grayscale",
        )}
      />
    </TimelineMarker>
  );
}

const REVIEW_STATE_KEYS: ReadonlyMap<string, WebTranslationKey> = new Map([
  ["approved", "threadPr.worst.approved"],
  ["changes requested", "threadPr.worst.changesRequested"],
  ["commented", "prDetail.stateCommented"],
  ["dismissed", "prDetail.stateDismissed"],
  ["pending", "pullRequestPanel.deploymentsStatusPending"],
]);

function friendlyReviewState(value: string, t: ReturnType<typeof useWebT>): string {
  const words = value.toLowerCase().replaceAll("_", " ").replaceAll("-", " ");
  const key = REVIEW_STATE_KEYS.get(words);
  if (key !== undefined) return t(key);
  return words.replace(/^\w/u, (letter) => letter.toUpperCase());
}

function ReviewStateBadge({ state }: { state: string }) {
  const t = useWebT();
  return (
    <span className="text-3xs font-medium text-muted-foreground">{friendlyReviewState(state, t)}</span>
  );
}


const reactionIcons: Record<PullRequestReaction["content"], string> = { "thumbs-up": "👍", "thumbs-down": "👎", laugh: "😄", hooray: "🎉", confused: "😕", heart: "❤️", rocket: "🚀", eyes: "👀" };
export function ReadOnlyReactions({ reactions }: { reactions: ReadonlyArray<PullRequestReaction> }) {
  const t = useWebT();
  if (reactions.length === 0) return null;
  return (
    <div className="ml-auto flex min-w-0 max-w-full flex-wrap items-center justify-end gap-1">
      {reactions.map((reaction) => (
        <Tooltip key={reaction.content}>
          <TooltipTrigger render={<span aria-label={`${t(READ_ONLY_REACTION_NAME_KEYS[reaction.content])}, ${reaction.count}`} className={cn("inline-flex h-6 shrink-0 items-center gap-1 rounded-full border px-2 text-xs outline-none transition-colors", reaction.viewerHasReacted ? "border-primary/60 bg-primary/10 text-foreground" : "border-border/70 bg-muted/40 text-muted-foreground", "cursor-default")} />}>
            <span aria-hidden>{reactionIcons[reaction.content]}</span><span className="tabular-nums">{reaction.count}</span>
          </TooltipTrigger>
          <TooltipPopup side="top">{reaction.actors.join(", ") || t(READ_ONLY_REACTION_NAME_KEYS[reaction.content])}</TooltipPopup>
        </Tooltip>
      ))}
    </div>
  );
}

function PullRequestDiffStat({ additions, deletions, className }: { additions: number; deletions: number; className?: string }) { return <span className={cn("inline-flex items-baseline gap-1 tabular-nums", className)}><span className="text-diff-addition-foreground">+{additions}</span><span className="text-diff-deletion">-{deletions}</span></span>; }
function ConversationCard({ event, cwd, showPath = true, reply = false, reviewThread = false, suggestionRight = false }: { event: PullRequestTimelineEvent; cwd: string; showPath?: boolean; reply?: boolean; reviewThread?: boolean; suggestionRight?: boolean }) {
  const controls = useContext(PullRequestDiscussionContext);
  const t = useWebT();
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [editing, setEditing] = useState(false);
  const [localDraft, setLocalDraft] = useState(event.body ?? "");
  const comment = event.comment;
  const draftKey = `comment:${event.id}`;
  const draft = controls?.draft(draftKey, localDraft) ?? localDraft;
  return (
    <article
      className="group py-2"
    >
      <div className="px-2">
        <div className="flex min-w-0 flex-wrap items-center gap-2">
          <div className="min-w-0 flex-1">
            <h2 className="flex min-w-0 flex-wrap items-center gap-x-1.5 gap-y-1 text-xs">
              <ActorName actor={event.actor} />
              <span className="text-muted-foreground">{t(event.kind === "review" ? "prDetail.reviewed" : "prDetail.commented")}</span>

              {event.reviewState ? <ReviewStateBadge state={event.reviewState} /> : null}
            </h2>
            <PullRequestMetaLine className="mt-1 flex-wrap text-2xs text-muted-foreground">
              <span>
                <RelativeTime timestamp={event.at} />
              </span>
              {showPath && event.path ? (
                <span className="inline-flex min-w-0 items-center gap-1">
                  <FileCode2Icon aria-hidden className="size-3 shrink-0" />
                  <span className="truncate">{event.path}</span>
                </span>
              ) : null}
            </PullRequestMetaLine>
          </div>
          {comment && controls?.canEdit(comment) && !editing ? <PullRequestEditButton aria-label={t("prDetail.editComment")} onClick={() => setEditing(true)} /> : null}
          {comment && controls?.canDelete(comment) && !editing ? confirmDelete ? <><Button size="xs" variant="outline" disabled={controls.pending || controls.blocked} onClick={() => { void controls.deleteComment(comment).then((ok) => { if (ok) setConfirmDelete(false); }); }}>{t("pullRequestPanel.confirmDeleteComment")}</Button><Button size="xs" variant="ghost" disabled={controls.pending} onClick={() => setConfirmDelete(false)}>{t("pullRequestPanel.cancelDeleteComment")}</Button></> : <Button size="xs" variant="ghost" disabled={controls.pending || controls.blocked} onClick={() => setConfirmDelete(true)}>{t("pullRequestPanel.deleteComment")}</Button> : null}
          {event.body && comment && !reply && controls?.onAddToChat ? <Tooltip><TooltipTrigger render={<Button size="icon-xs" variant="ghost-muted" className="-mt-1 shrink-0" aria-label={t("prDetail.addToChat")} onClick={() => controls.onAddToChat?.(comment, event.thread?.replies.flatMap((item) => item.comment ? [item.comment] : []) ?? [])} />}><MessageSquareIcon className="size-3" /></TooltipTrigger><TooltipPopup>{t("prDetail.addToChat")}</TooltipPopup></Tooltip> : null}
          {controls && comment ? <PullRequestReactionBar className="ml-auto justify-end" reactions={event.reactions} canReact={controls.canReact(comment)} pending={controls.pending || controls.blocked} onToggle={(content, reacted) => controls.react(comment.id, content, reacted)} /> : <ReadOnlyReactions reactions={event.reactions} />}
          {(() => {
            const safeEventUrl = safeHttpUrl(event.url);
            return safeEventUrl ? <a href={safeEventUrl} target="_blank" rel="noopener noreferrer" className="text-xs text-muted-foreground hover:underline">{t("prDetail.openOnHost")}</a> : null;
          })()}
        </div>
      </div>
      {editing && comment && controls ? <div className="space-y-2 px-2 pb-2"><PullRequestMarkdownTextarea completionScope={null} disabled={controls.pending} aria-label={t("prDetail.editComment")} value={draft} onValueChange={(value) => { setLocalDraft(value); controls.setDraft(draftKey, value); }} /><div className="flex justify-end gap-2"><Button size="xs" variant="ghost" disabled={controls.pending} onClick={() => { controls.setDraft(draftKey, null); setEditing(false); }}>{t("pullRequest.cancel")}</Button><Button size="xs" variant="outline" aria-label={t("prDetail.saveComment")} disabled={controls.pending || controls.blocked || !controls.canEdit(comment) || !draft.trim()} onClick={() => { void controls.edit(comment, draft).then((ok) => { if (ok) setEditing(false); }); }}>{t("thread.rename.save")}</Button></div></div> : event.body ? (
        <div className="px-2 pb-2"><TimelineBody body={event.body} markdown={event.markdown} cwd={cwd} suggestions={reviewThread} suggestionBefore={comment ? suggestionOriginal(comment as PullRequestCommentWithHunk, suggestionRight) : undefined} /></div>
      ) : null}
    </article>
  );
}

function uniqueConversationActors(events: ReadonlyArray<PullRequestTimelineEvent>) {
  const actors = new Map<string, PullRequestActor>();
  for (const event of events) {
    const actor = event.actor;
    if (actor !== null && !actors.has(actor.login)) actors.set(actor.login, actor);
  }
  return [...actors.values()];
}

function ConversationGroup({ events, cwd }: { events: ReadonlyArray<PullRequestTimelineEvent>; cwd: string }) {
  const t = useWebT();
  const locale = useWebLocale();
  const [open, setOpen] = useState(
    () => false,
  );
  const actors = uniqueConversationActors(events);
  const first = events[0];
  if (first === undefined) return null;

  return (
    <div className="relative mb-5 pl-12 [contain-intrinsic-block-size:48px] [content-visibility:auto]">
      <ActorTimelineMarker
        actors={actors}
        className="top-6"
        fallback={<MessageSquareIcon className="size-3.5" />}
        muted={!open}
      />
      <Collapsible open={open} onOpenChange={setOpen}>
        <div>
          <CollapsibleTrigger
            className={cn(
              "flex w-full min-w-0 items-center gap-3 py-2 text-left transition-opacity hover:opacity-100",
              open ? "text-foreground opacity-100" : "text-muted-foreground opacity-55",
            )}
          >
            <span className="min-w-0 flex-1">
              <span className="block text-xs font-semibold">
                {t(events.length === 1 ? "prDetail.commentsOne" : "prDetail.commentsOther", { count: events.length.toLocaleString(locale) })}
              </span>
              <span className="block truncate text-3xs text-muted-foreground">
                {t(actors.length === 1 ? "prDetail.authorsOne" : "prDetail.authorsOther", { count: actors.length.toLocaleString(locale) })} ·{" "}
                <RelativeTime timestamp={first.at} />
              </span>
            </span>
            <ChevronDownIcon
              aria-hidden
              className={cn(
                "size-3.5 shrink-0 text-muted-foreground transition-transform",
                open && "rotate-180",
              )}
            />
          </CollapsibleTrigger>
          <CollapsiblePanel>
            {open ? (
              <div className="mt-1 space-y-1">
                {events.map((event) => (
                  <ConversationCard
                    // Host comment ids can collide across pull requests.
                    key={event.id}
                    event={event}
                    cwd={cwd}
                  />
                ))}
              </div>
            ) : null}
          </CollapsiblePanel>
        </div>
      </Collapsible>
    </div>
  );
}

function ReviewThreadEvent({ event, thread, cwd }: { event: PullRequestTimelineEvent; thread: PullRequestTimelineThread; cwd: string }) {
  const t = useWebT();
  const locale = useWebLocale();
  const controls = useContext(PullRequestDiscussionContext);
  const [replyOpen, setReplyOpen] = useState(false);
  const [localReply, setLocalReply] = useState("");
  const replyKey = `reply:${thread.id}`;
  const reply = controls?.draft(replyKey, localReply) ?? localReply;
  const dismissed = pullRequestReviewOutcome(event.reviewState) === "dismissed";
  const [expanded, setExpanded] = useState(
    () => !thread.isResolved && !dismissed,
  );
  const replyCount = thread.replies.length + thread.moreReplies;

  return (
    <div className="group relative mb-5 pl-12 [contain-intrinsic-block-size:48px] [content-visibility:auto]">
      <ActorTimelineMarker
        actors={event.actor ? [event.actor] : []}
        className="top-4"
        fallback={<MessageSquareIcon className="size-3.5" />}
        muted={!expanded}
      />
      <div className="flex min-w-0 items-center gap-1">
        <button
          type="button"
          className="flex min-w-0 flex-1 items-center gap-2 px-2 py-2 text-left text-2xs text-muted-foreground hover:text-foreground"
          aria-expanded={expanded}
          onClick={() => setExpanded((current) => !current)}
        >
          {thread.path === null ? (
            <span className="min-w-0 truncate">{t("fleet.sidebar.overview")}</span>
          ) : (
            <>
              <FileCode2Icon aria-hidden className="size-3 shrink-0" />
              <span className="min-w-0 truncate font-mono">
                {thread.line === null ? thread.path : `${thread.path}:${thread.line}`}
              </span>
            </>
          )}
          {thread.isResolved ? (
            <span className="inline-flex shrink-0 items-center gap-1 font-medium text-success-foreground">
              <CircleCheckIcon aria-hidden className="size-3" />
              {t("prDetail.resolved")}
            </span>
          ) : null}
          {dismissed ? <span className="shrink-0 font-medium">{t("prDetail.reviewDismissed")}</span> : null}
          {thread.isOutdated ? <span className="shrink-0 font-medium">{t("prDetail.outdated")}</span> : null}
          {expanded ? null : (
            <span className="shrink-0">
              · {event.actor?.login ?? "ghost"}
              {replyCount > 0 ? (
                <>
                  {" "}
                  · {t(replyCount === 1 ? "prDetail.repliesOne" : "prDetail.repliesOther", { count: replyCount.toLocaleString(locale) })}
                </>
              ) : null}
            </span>
          )}
          <ChevronDownIcon
            aria-hidden
            className={cn(
              "ml-auto size-3.5 shrink-0 transition-transform",
              expanded && "rotate-180",
            )}
          />
        </button>

      </div>
      {expanded ? (
        <>
          <ConversationCard
            event={event}
            cwd={cwd}
            showPath={false}
            reviewThread
            suggestionRight={thread.side === "right" && !thread.isOutdated}
          />
          {thread.replies.length > 0 ? (
            <div className="ml-2 space-y-1 border-l border-border/60 pl-3">
              {thread.replies.map((reply) => (
                <ConversationCard
                  key={reply.id}
                  event={reply}
                  cwd={cwd}
                  showPath={false}
                  reply
                  reviewThread
                  suggestionRight={thread.side === "right" && !thread.isOutdated}
                                  />
              ))}
            </div>
          ) : null}
          {controls && (controls.canReply || controls.canResolve(thread.canResolve)) ? <div className="flex flex-wrap items-center gap-2 px-2 py-2">{controls.canReply ? <Button size="xs" variant="outline" disabled={controls.pending} onClick={() => setReplyOpen((value) => !value)}>{t("prDetail.replyToThread")}</Button> : null}{controls.canResolve(thread.canResolve) ? <Button size="xs" variant="outline" disabled={controls.pending || controls.blocked} onClick={() => void controls.resolve(thread.id, !thread.isResolved)}>{t(thread.isResolved ? "prDetail.unresolveThread" : "prDetail.resolveThread")}</Button> : null}</div> : null}
          {replyOpen && controls ? <div className="space-y-2 px-2"><PullRequestMarkdownTextarea completionScope={null} disabled={controls.pending} aria-label={t("prDetail.replyToReviewThread")} value={reply} onValueChange={(value) => { setLocalReply(value); controls.setDraft(replyKey, value); }} /><Button size="xs" variant="outline" disabled={controls.pending || controls.blocked || !controls.canReply || !reply.trim()} onClick={() => { void controls.reply(thread.id, reply).then((ok) => { if (ok) { setLocalReply(""); setReplyOpen(false); } }); }}>{t("prDetail.sendReply")}</Button></div> : null}
        </>
      ) : null}
      {thread.hasMoreReplies ? (
        <div className="px-2">
          <PullRequestMoreReplies {...thread} />
        </div>
      ) : null}
    </div>
  );
}

function CommitEvent({
  event,
  onOpen,
}: {
  event: PullRequestTimelineEvent;
  onOpen?: ((oid: string) => void) | undefined;
}) {
  const t = useWebT();
  return (
    <button
      type="button"
      disabled={!onOpen}
      aria-label={t("prDetail.viewCommit", { sha: event.id })}
      onClick={() => onOpen?.(event.id)}
      className="group relative mb-5 block w-full rounded-sm pl-12 text-left outline-none [contain-intrinsic-block-size:48px] [content-visibility:auto] enabled:cursor-pointer focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"
    >
      <ActorTimelineMarker
        actors={event.commitAuthors}
        fallback={<GitCommitHorizontalIcon className="size-3.5" />}
      />
      <div className="flex min-w-0 items-center gap-2.5 py-1.5">
        <div className="min-w-0 flex-1">
          <div className="truncate text-xs font-semibold text-foreground">
            {event.body ?? t("prDetail.untitledCommit")}
          </div>
          <div className="mt-1 flex flex-wrap items-center gap-x-2 gap-y-0.5 text-3xs text-muted-foreground">
            <code className="font-mono">{event.id.slice(0, 7)}</code>
            <span>
              {event.at ? <RelativeTime timestamp={event.at} /> : null}
            </span>
          </div>
        </div>
        {event.additions !== null && event.deletions !== null ? (
          <PullRequestDiffStat
            additions={event.additions}
            deletions={event.deletions}
            className="ml-auto shrink-0 font-mono text-3xs"
          />
        ) : null}
      </div>
    </button>
  );
}

function LifecycleEvent({ event }: { event: PullRequestTimelineEvent }) {
  const t = useWebT();
  const presentation =
    event.kind === "opened"
      ? {
          icon: <PullRequestGlyph.pullRequest className="size-3.5" />,
          label: t("prDetail.opened"),
        }
      : event.kind === "merged"
        ? {
            icon: <PullRequestGlyph.merged className="size-3.5" />,
            label: t("prDetail.merged"),
          }
        : {
            icon: <PullRequestGlyph.closed className="size-3.5" />,
            label: t("prDetail.closed"),
          };

  return (
    <div className="relative mb-5 pl-12 [contain-intrinsic-block-size:48px] [content-visibility:auto]">
      <IconMarker icon={presentation.icon} />
      <div className="py-1.5 text-xs">
        <div className="flex flex-wrap items-center gap-1.5">
          {event.actor ? <ActorName actor={event.actor} /> : null}
          <span className="font-semibold text-foreground">{presentation.label}</span>
        </div>
        <div className="mt-0.5 text-2xs text-muted-foreground">
          {event.at ? <RelativeTime timestamp={event.at} /> : null}
        </div>
      </div>
    </div>
  );
}

function ReviewVerdictEvent({
  event,
  outcome,
  stale,
  cwd,
}: {
  event: PullRequestTimelineEvent;
  outcome: PullRequestReviewOutcome;
  stale: boolean;
  cwd: string;
}) {
  const controls = useContext(PullRequestDiscussionContext);
  const t = useWebT();
  const [dismissOpen, setDismissOpen] = useState(false);
  const [localReason, setLocalReason] = useState("");
  const reasonKey = `dismiss:${event.id}`;
  const dismissReason = controls?.draft(reasonKey, localReason) ?? localReason;
  const setDismissReason = (reason: string) => { setLocalReason(reason); controls?.setDraft(reasonKey, reason === "" ? null : reason); };
  return (
    <div className="group relative mb-5 pl-12 [contain-intrinsic-block-size:48px] [content-visibility:auto]">
      <ActorTimelineMarker
        actors={event.actor ? [event.actor] : []}
        className="top-6"
        fallback={<PullRequestReviewOutcomeIcon outcome={outcome} />}
      />
      <div className="flex min-w-0 flex-wrap items-center gap-2 py-1.5">
        <div className="min-w-0 flex-1">
          <h2 className="flex min-w-0 flex-wrap items-center gap-x-1.5 gap-y-1 text-xs">
            <ActorName actor={event.actor} />
            <Tooltip disabled={!stale}>
              <TooltipTrigger
                render={
                  <span
                    className={cn(
                      "font-medium lowercase",
                      stale
                        ? "text-muted-foreground opacity-70"
                        : pullRequestReviewOutcomeToneClassName(outcome),
                    )}
                  />
                }
              >
                {t(pullRequestReviewOutcomeLabelKey(outcome))}
                {stale ? <span className="sr-only">{t("prDetail.beforeLatestCommits")}</span> : null}
              </TooltipTrigger>
              <TooltipPopup>{t(pullRequestReviewOutcomeStaleLabelKey(outcome))}</TooltipPopup>
            </Tooltip>
          </h2>
          <div className="mt-0.5 flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1">
            <PullRequestMetaLine className="flex-wrap text-2xs text-muted-foreground">
              <span>
                <RelativeTime timestamp={event.at} />
              </span>
              {event.path ? (
                <span className="inline-flex min-w-0 items-center gap-1">
                  <FileCode2Icon aria-hidden className="size-3 shrink-0" />
                  <span className="truncate">{event.path}</span>
                </span>
              ) : null}
            </PullRequestMetaLine>
          </div>
        </div>
        {controls?.canDismissReview && event.comment?.kind === "review" && (outcome === "approved" || outcome === "changes-requested") && !dismissOpen ? <Button size="xs" variant="ghost" disabled={controls.pending || controls.blocked} onClick={() => setDismissOpen(true)}>{t("pullRequestPanel.dismissReview")}</Button> : null}
        {controls && event.comment ? <PullRequestReactionBar className="ml-auto justify-end" reactions={event.reactions} canReact={controls.canReact(event.comment)} pending={controls.pending || controls.blocked} onToggle={(content, reacted) => controls.react(event.comment?.id, content, reacted)} /> : <ReadOnlyReactions reactions={event.reactions} />}
      </div>
      {dismissOpen && controls?.canDismissReview && event.comment?.kind === "review" && (outcome === "approved" || outcome === "changes-requested") ? <div className="space-y-2 pb-2"><label className="block text-xs"><span className="mb-1 block text-muted-foreground">{t("pullRequestPanel.dismissalReason")}</span><textarea value={dismissReason} maxLength={1024} onChange={(change) => setDismissReason(change.target.value)} disabled={controls.pending} className="w-full rounded-md border border-input bg-background p-2 text-xs" /></label><div className="flex justify-end gap-2"><Button size="xs" variant="ghost" disabled={controls.pending} onClick={() => { setDismissReason(""); setDismissOpen(false); }}>{t("pullRequestPanel.cancelDeleteComment")}</Button><Button size="xs" variant="outline" disabled={controls.pending || controls.blocked || !controls.canDismissReview || !dismissReason.trim() || dismissReason.length > 1024} onClick={() => { void controls.dismissReview(event.id, dismissReason).then((ok) => { if (ok) { setDismissOpen(false); setDismissReason(""); } }); }}>{t("pullRequestPanel.confirmDismissal")}</Button></div></div> : null}
      {event.body ? (
        <TimelineBody
          body={event.body}
          markdown={event.markdown}
          cwd={cwd}
        />
      ) : null}
    </div>
  );
}


export function PullRequestTimelineTab({ activity, summary, cwd, lifecycle, onOpenCommit }: { activity: PullRequestActivity; summary: TimelineSummary; cwd: string; lifecycle: { createdAt?: string | null; mergedAt?: string | null; closedAt?: string | null }; onOpenCommit?: ((oid: string) => void) | undefined }) {
  const events = buildPullRequestTimeline({ ...activity, summary, ...lifecycle });
  const rows = groupPullRequestTimelineConversations(events);
  const newestCommitAt = newestPullRequestCommitAt(activity.commits);
  const renderRow = ({ item: row }: { item: PullRequestTimelineRow }) => {
    if (row.kind === "comments") return <ConversationGroup events={row.events} cwd={cwd} />;
    const event = row.event;
    if (event.thread !== undefined) return <ReviewThreadEvent event={event} thread={event.thread} cwd={cwd} />;
    if (event.kind === "commit") return <CommitEvent event={event} onOpen={onOpenCommit} />;
    const outcome = pullRequestReviewOutcome(event.reviewState);
    if (outcome !== null) return <ReviewVerdictEvent event={event} outcome={outcome} stale={isPullRequestVerdictStale(event.at, newestCommitAt)} cwd={cwd} />;
    return <LifecycleEvent event={event} />;
  };
  return <LegendList<PullRequestTimelineRow> data={rows} keyExtractor={(row) => row.kind === "comments" ? `comments:${row.events[0]?.id ?? "empty"}` : row.event.id} renderItem={renderRow} estimatedItemSize={140} className="scrollbar-gutter-both h-full px-4" contentContainerClassName="relative mx-auto w-full max-w-3xl before:absolute before:bottom-10 before:left-[15px] before:top-6 before:w-px before:bg-border/45" ListHeaderComponent={<div className="h-5" />} ListFooterComponent={<div className="h-5" />} />;
}
