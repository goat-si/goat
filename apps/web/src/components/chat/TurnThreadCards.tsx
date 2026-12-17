import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/models";
import { turnItemDetailRevision } from "@goat2/client-runtime/work-log/item-detail";
import type { EnvironmentId, OrchestrationV2TurnItem, ThreadId } from "@goat2/contracts";
import { backgroundWorkHoldsCompletion } from "@goat2/shared/orchestrationV2PendingBackgroundWork";
import { ArrowUpRightIcon, SendIcon } from "~/components/solar";
import { use, useId, useState } from "react";

import { cn } from "../../lib/utils";
import { useQuietThreadShell, useTurnThreadCardPlace } from "../../state/entities";
import { useTurnItemDetail, type TurnItemDetailSource } from "../../state/queries";
import { Button } from "../ui/button";
import { goatThreadCallOfItem } from "./goatThreadCalls";
import type { MessagesTimelineRow } from "./MessagesTimeline.logic";
import { TimelineRowCtx } from "./timelineRowContext";
import type { TurnThreadTarget } from "./turnThreadTargets";

const VISIBLE_CARDS = 3;

type CardStatus = "working" | "waiting" | "done" | "failed" | "idle";

const STATUS: Record<CardStatus, { readonly label: string; readonly dot: string }> = {
  working: { label: "Working", dot: "bg-info" },
  waiting: { label: "Waiting", dot: "bg-warning" },
  done: { label: "Done", dot: "bg-success" },
  failed: { label: "Failed", dot: "bg-destructive" },
  idle: { label: "Not started", dot: "bg-muted-foreground/50" },
};

function cardStatus(shell: EnvironmentThreadShell): CardStatus {
  if (
    shell.hasPendingApprovals ||
    shell.hasPendingUserInput ||
    shell.pendingSubagentRequest != null
  )
    return "waiting";
  const runtime = shell.runtime?.status;
  if (
    runtime === "preparing" ||
    runtime === "starting" ||
    runtime === "running" ||
    runtime === "waiting" ||
    runtime === "queued"
  )
    return "working";
  const run = shell.latestRun?.status;
  if (run === "failed" || run === "interrupted" || run === "cancelled") return "failed";
  // An idle thread still waiting on its background work or children has not finished.
  if (backgroundWorkHoldsCompletion(shell.pendingBackgroundTasks)) return "working";
  return run === undefined ? "idle" : "done";
}

/** The threads a turn started or messaged, as cards after its answer. */
export function TurnThreadCardsRow({
  row,
}: {
  row: Extract<MessagesTimelineRow, { kind: "thread-cards" }>;
}) {
  const ctx = use(TimelineRowCtx);
  const [showAll, setShowAll] = useState(false);
  const shown = showAll ? row.targets : row.targets.slice(0, VISIBLE_CARDS);
  const hidden = row.targets.length - shown.length;
  return (
    <div className="chat-content-lane flex flex-col gap-1.5" data-turn-thread-cards="">
      {shown.map((target) => (
        <TurnThreadCard
          key={`${target.nodeId ?? target.host ?? ""}:${target.threadId}`}
          target={target}
          environmentId={ctx.activeThreadEnvironmentId}
          onOpen={ctx.onOpenThread}
          detailSource={ctx.turnItemSource?.detail}
        />
      ))}
      {hidden > 0 ? (
        <div>
          <Button size="xs" variant="ghost" onClick={() => setShowAll(true)}>
            +{hidden} more
          </Button>
        </div>
      ) : null}
    </div>
  );
}

/**
 * Where the kept output of the call that started or messaged the thread says it runs: null until that output is read,
 * or when it names no such thread. The log keeps only the call's thread ids (goatThreadCalls.ts placed).
 */
export function keptResultPlace(
  target: TurnThreadTarget,
  kept: OrchestrationV2TurnItem | null | undefined,
): { readonly threadId: string; readonly host: string | null; readonly nodeId: string | null } | null {
  if (kept == null || target.result === undefined) return null;
  const call = goatThreadCallOfItem(kept, target.result.sourceItemId, null);
  if (call === null || !call.placed || !call.threadIds.includes(target.threadId)) return null;
  return { threadId: target.threadId, host: call.host, nodeId: call.nodeId };
}

function TurnThreadCard(props: {
  readonly target: TurnThreadTarget;
  readonly environmentId: EnvironmentId;
  readonly onOpen: (threadId: ThreadId) => void;
  readonly detailSource: TurnItemDetailSource | undefined;
}) {
  const { target } = props;
  // A thread on another machine shows the card its host relays and opens like a remote thread in the sidebar.
  // Quiet: a card changes with its title and status, not with every streamed token.
  const named = useTurnThreadCardPlace(target, props.environmentId);
  // A reloaded turn names no machine for its threads (the log keeps no tool output): when the thread is not held here,
  // the call's kept output says which machine it runs on, and that place links the machine so its card arrives.
  const result = target.result !== undefined && named.key === null && !named.ambiguous ? target.result : null;
  const kept = useTurnItemDetail(
    result === null
      ? null
      : {
          environmentId: props.environmentId,
          threadId: result.sourceThreadId,
          itemId: result.sourceItemId,
          revision: turnItemDetailRevision(result.item),
        },
    props.detailSource,
  );
  const keptPlace = result === null ? null : keptResultPlace(target, kept.data?.item);
  const placedByKept = useTurnThreadCardPlace(keptPlace, props.environmentId);
  const place = keptPlace === null ? named : placedByKept;
  const shell = useQuietThreadShell(place.ref);
  const title = shell?.title.trim() || target.title || "Another thread";
  const openable = shell !== null && shell.deletedAt === null && place.key !== null;
  const status = shell === null ? null : cardStatus(shell);
  const Icon = target.via === "launch" ? ArrowUpRightIcon : SendIcon;
  // The label names the card; the answer line under it describes it to screen readers too.
  const detailId = useId();
  const machineName = place.machine === null ? null : place.machine.name.trim() || place.machine.nodeId;
  const elsewhere = target.host ?? target.nodeId;
  const started = target.via === "launch" ? "Started in this turn" : "Messaged in this turn";
  const detail =
    shell === null
      ? place.ambiguous
        ? `On ${elsewhere} · more than one machine has that name`
        : machineName !== null
          ? `On ${machineName} · can't reach it from here right now`
          : elsewhere !== null
            ? `On ${elsewhere} · that machine isn't connected to this app`
            : result !== null && kept.isPending
              ? "Finding where it runs…"
              : "Not available in this app"
      : shell.deletedAt !== null
        ? "Deleted"
        : shell.source.latestAnswerExcerpt !== undefined
          ? shell.source.latestAnswerExcerpt
          : machineName !== null
            ? `${machineName} · ${started}`
            : started;
  const content = (
    <>
      <span className="flex size-8 shrink-0 items-center justify-center rounded-lg bg-muted/60">
        <Icon aria-hidden className="size-4 text-secondary-label" />
      </span>
      <span className="flex min-w-0 flex-1 flex-col">
        <span className="truncate text-sm font-medium text-foreground">{title}</span>
        <span id={detailId} className="truncate text-xs text-muted-foreground">
          {detail}
        </span>
      </span>
      {status !== null ? (
        <span className="inline-flex shrink-0 items-center gap-1.5 text-xs text-muted-foreground">
          <span aria-hidden className={cn("size-1.5 rounded-full", STATUS[status].dot)} />
          {STATUS[status].label}
        </span>
      ) : null}
    </>
  );
  const className =
    "flex w-full min-w-0 items-center gap-3 rounded-lg border border-border/60 px-3 py-2 text-left";
  return openable ? (
    <button
      type="button"
      aria-label={`Open ${title}${status === null ? "" : `, ${STATUS[status].label}`}`}
      aria-describedby={detailId}
      onClick={() => props.onOpen(place.key as ThreadId)}
      className={cn(
        className,
        "cursor-pointer hover:bg-accent/40 focus-visible:outline-2 focus-visible:outline-ring",
      )}
    >
      {content}
    </button>
  ) : (
    <div className={className}>{content}</div>
  );
}
