// Attached GOAT 1 QueuedRunsControl surface adapted for GOAT 2 queued inputs.
// Lifted from GOAT 1 apps/web/src/components/chat/QueuedRunsControl.tsx and ComposerBanner.tsx (@916b5ccc1b2).
import { useId, useRef, useState, type ReactNode } from "react";
import type { MachineRef, QueuedInput } from "@goat2/contracts-rs";
import {
  CornerUpRightIcon,
  GripVerticalIcon,
  ListOrderedIcon,
  PauseIcon,
  PencilIcon,
  PlayIcon,
  QuoteIcon,
} from "~/components/solar";
import { cn } from "~/lib/utils";
import { ComposerBanner } from "../components/chat/ComposerBanner";
import { Button } from "../components/ui/button";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../components/ui/tooltip";
import type { HostClient } from "../host/client.ts";
import { useWebT } from "../i18n/index.ts";
import { remoteReportPreview } from "@goat2/client/remote-reports";
import {
  parseRemoteReports,
  REMOTE_REPORT_STATUS_TONE,
  remoteReportStatusLabel,
} from "../components/chat/RemoteReportsCard.tsx";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { useQueueCasControl } from "./useQueueControl.ts";
import "../i18n/groups/threadView.ts";
import { QuoteBlock } from "../quote/QuoteBlock.tsx";
import { shownQuote } from "../quote/quotedMessage.ts";
import { quoteAuthor } from "../quote/quoteAuthor.ts";

export type QueuedCommand = Parameters<HostClient["command"]>[0];
export type QueuedCommandResult = Awaited<ReturnType<HostClient["command"]>>;

export interface ComposerQueuedMessagesProps {
  readonly queued: readonly QueuedInput[];
  readonly threadId: string;
  readonly running: boolean;
  readonly canPromoteToSteer?: boolean | undefined;
  /** The thread's machine when it runs on another one: every queue command names it (HostClient forwards it). */
  readonly machine?: MachineRef | undefined;
  readonly run: (command: QueuedCommand) => Promise<QueuedCommandResult>;
  readonly edit: (item: QueuedInput) => void;
  readonly displayText?: ((text: string) => ReactNode) | undefined;
  readonly editingInputId?: string | null | undefined;
  readonly onCancelEdit?: (() => void) | undefined;
  readonly expanded?: boolean | undefined;
  readonly onExpandedChange?: ((expanded: boolean) => void) | undefined;
  readonly remoteLockedReason?: string | null | undefined;
  readonly queueHeld?: boolean | undefined;
  readonly queueRevision?: number | undefined;
}

const QUEUED_INPUT_DRAG_TYPE = "application/x-goat-queued-input";

/**
 * A wake the host made itself (a pull request watch update, a routine, a continuation): no person
 * or agent wrote it, so it shows as a compact notice like a child's report: never edited or
 * reordered, with Steer now while a steerable turn runs, Remove and, at the head of a paused
 * queue, Send now. A board wake (host text "[board wake] ", goat2-board BOARD_WAKE_TEXT_PREFIX) reads
 * as "Board update" without Steer: its text is an instruction for the model, and an urgent board
 * event already steers by itself.
 */
export function isSystemNotice(item: QueuedInput): boolean {
  return item.source.kind === "system" && item.createdBy === undefined && item.senderThreadId === undefined;
}

/**
 * Computes the reordered `inputIds` when moving `fromIndex` to `insertIndex` (0..queued.length),
 * returning `null` for no-op drops or any move that would cross a child wake row.
 */
export function computeQueuedReorderIds(
  queued: readonly QueuedInput[],
  fromIndex: number,
  insertIndex: number,
): string[] | null {
  if (fromIndex < 0 || fromIndex >= queued.length) return null;
  if (insertIndex < 0 || insertIndex > queued.length) return null;
  if (insertIndex === fromIndex || insertIndex === fromIndex + 1) return null;
  const moving = queued[fromIndex];
  if (!moving || moving.source.kind === "child") return null;
  const targetIndex = insertIndex > fromIndex ? insertIndex - 1 : insertIndex;
  const lo = Math.min(fromIndex, targetIndex);
  const hi = Math.max(fromIndex, targetIndex);
  for (let idx = lo; idx <= hi; idx += 1) {
    if (idx !== fromIndex && queued[idx]?.source.kind === "child") return null;
  }
  const ids = queued.map((item) => item.inputId);
  const [removed] = ids.splice(fromIndex, 1);
  if (!removed) return null;
  ids.splice(targetIndex, 0, removed);
  return ids;
}

export function ComposerQueuedMessages({
  queued,
  threadId,
  machine,
  running,
  canPromoteToSteer,
  run,
  edit,
  displayText,
  editingInputId = null,
  onCancelEdit,
  expanded: controlledExpanded,
  onExpandedChange,
  remoteLockedReason = null,
  queueHeld = false,
  queueRevision,
}: ComposerQueuedMessagesProps) {
  const [internalExpanded, setInternalExpanded] = useState(true);
  const expanded = controlledExpanded ?? internalExpanded;
  const toggleExpanded = () => {
    const next = !expanded;
    if (onExpandedChange) onExpandedChange(next);
    else setInternalExpanded(next);
  };
  const cas = useQueueCasControl({
    run,
    threadId,
    machine,
    cardQueueRevision: queueRevision,
  });
  const effectiveHeld = cas.resyncedHeld ?? queueHeld;
  const runQueue = cas.runWithCas;

  const queueListId = useId();
  const [refused, setRefused] = useState<{ threadId: string; inputId: string; message?: string } | null>(null);
  const [dragState, setDragState] = useState<{
    readonly inputId: string;
    readonly insertIndex: number | null;
  } | null>(null);
  // Mirror dragState in a ref so fast dragstart->dragover->drop sequences within one frame never read stale state.
  const dragStateRef = useRef<{
    readonly inputId: string;
    readonly insertIndex: number | null;
  } | null>(null);
  // Arm drags only from the grip handle so text selection never accidentally reorders queued inputs.
  const dragArmedInputIdRef = useRef<string | null>(null);

  const updateDragState = (
    next: { readonly inputId: string; readonly insertIndex: number | null } | null,
  ) => {
    dragStateRef.current = next;
    setDragState(next);
  };

  const webT = useWebT();
  if (queued.length === 0) return null;

  const scope = machine ? { machine } : {};
  const hasChildWake = queued.some((item) => item.source.kind === "child");
  const firstHumanIndex = queued.findIndex((item) => item.source.kind !== "child");
  const reorderableHumanCount = queued.filter((item) => item.source.kind !== "child").length;

  const commitReorder = (fromIndex: number, insertIndex: number) => {
    const ids = computeQueuedReorderIds(queued, fromIndex, insertIndex);
    if (!ids) return;
    void runQueue({ type: "reorder_queued", threadId, ...scope, inputIds: ids });
  };

  const steer = (inputId: string) => {
    void runQueue({ type: "promote_to_steer", threadId, ...scope, inputId }).then((result) => {
      if (!result.ok && result.error?.reason === "steer_refused") {
        setRefused({ threadId, inputId, message: result.error.message });
      } else {
        setRefused(null);
      }
    });
  };
  const canSteer = (item: QueuedInput) => running && canPromoteToSteer !== false && !item.modelOverride;
  const refusedBody = (item: QueuedInput) =>
    refused?.threadId === threadId && refused.inputId === item.inputId ? (
      <ComposerBanner.Body role="status" className="pb-1 text-muted-foreground">
        {refused.message ? refused.message : webT("composer.queued.steerRefused")}{" "}
        <button
          type="button"
          className="cursor-pointer underline hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
          onClick={() => {
            void runQueue({ type: "resume_queue", threadId, ...scope }).then((result) => {
              if (result.ok) setRefused(null);
            });
          }}
        >
          {webT("composer.queued.sendNextTurn")}
        </button>
      </ComposerBanner.Body>
    ) : null;

  const completeDrag = (inputId: string, insertIndex: number | null) => {
    updateDragState(null);
    dragArmedInputIdRef.current = null;
    if (insertIndex === null) return;
    const fromIndex = queued.findIndex((item) => item.inputId === inputId);
    if (fromIndex === -1) return;
    commitReorder(fromIndex, insertIndex);
  };

  return (
    <ComposerBanner.Attachment>
      <ComposerBanner.Root
        role="region"
        aria-label={webT(queued.length === 1 ? "composer.queued.regionAriaOne" : "composer.queued.regionAriaOther", { count: queued.length })}
        aria-live="polite"
        data-chat-composer-collapsed-controls="true"
        data-composer-queued-messages="true"
        className="relative z-0"
      >
        <ComposerBanner.Row>
          <ComposerBanner.Icon>
            <ListOrderedIcon />
          </ComposerBanner.Icon>
          <ComposerBanner.Content className="text-muted-foreground">
            <button
              type="button"
              aria-label={expanded ? webT("composer.queued.collapseAria") : webT("composer.queued.expandAria")}
              aria-expanded={expanded}
              aria-controls={queueListId}
              className="flex min-w-0 flex-1 cursor-pointer items-center gap-1.5 whitespace-nowrap bg-transparent p-0 text-left focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
              onPointerDown={(event) => event.preventDefault()}
              onClick={toggleExpanded}
              onKeyDown={(event) => {
                if (isImeComposingEvent(event)) {
                  if (event.key === "Enter" || event.key === " ") event.preventDefault();
                  return;
                }
                if (event.key === "Enter" || event.key === " ") {
                  event.preventDefault();
                  toggleExpanded();
                }
              }}
            >
              <span>{webT("composer.queued.title")}</span>
              {effectiveHeld ? (
                <span
                  data-queue-held-badge=""
                  className="inline-flex shrink-0 items-center whitespace-nowrap rounded-sm border border-border px-1.5 py-0 text-xs leading-4 font-medium text-muted-foreground"
                >
                  {webT("composer.queued.heldBadge")}
                </span>
              ) : null}
            </button>
          </ComposerBanner.Content>
          <ComposerBanner.Actions>
            <Tooltip>
              <TooltipTrigger
                render={
                  <Button
                    size="xs"
                    variant="ghost-muted"
                    disabled={cas.holdingBusy}
                    data-queue-hold-toggle=""
                    aria-pressed={effectiveHeld}
                    aria-label={
                      effectiveHeld
                        ? webT("composer.queued.resumeQueueAria")
                        : webT("composer.queued.holdQueueAria")
                    }
                    onClick={() => void cas.toggleHold(!effectiveHeld)}
                  />
                }
              >
                {effectiveHeld ? <PlayIcon /> : <PauseIcon />}
                {effectiveHeld
                  ? webT("composer.queued.resumeQueue")
                  : webT("composer.queued.holdQueue")}
              </TooltipTrigger>
              <TooltipPopup>
                {remoteLockedReason ??
                  (effectiveHeld
                    ? webT("composer.queued.resumeQueueTooltip")
                    : webT("composer.queued.holdQueueTooltip"))}
              </TooltipPopup>
            </Tooltip>
            <button
              type="button"
              data-queue-expand-toggle=""
              aria-label={expanded ? webT("composer.queued.collapseAria") : webT("composer.queued.expandAria")}
              aria-expanded={expanded}
              aria-controls={queueListId}
              className="inline-flex cursor-pointer items-center gap-1 rounded-sm bg-transparent px-1 py-0.5 text-muted-foreground hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
              onPointerDown={(event) => event.preventDefault()}
              onClick={toggleExpanded}
            >
              <ComposerBanner.Count>{queued.length}</ComposerBanner.Count>
              <ComposerBanner.ToggleIcon expanded={expanded} />
            </button>
          </ComposerBanner.Actions>
        </ComposerBanner.Row>
        {cas.conflictRevision !== null ? (
          <ComposerBanner.Body
            role="status"
            data-queue-cas-conflict=""
            className="flex items-center justify-between gap-2 pb-1 text-muted-foreground"
          >
            <span>{webT("composer.queued.revisionConflict")}</span>
            <button
              type="button"
              className="cursor-pointer underline hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
              onClick={cas.clearConflict}
            >
              {webT("composer.dismissStatus")}
            </button>
          </ComposerBanner.Body>
        ) : null}
        <ComposerBanner.Scroll className={cn("max-h-32", !expanded && "hidden")}>
          <ComposerBanner.Children render={<ol />} id={queueListId}>
            {queued.map((q, index) => {
              const { text: words, quotedMessage: quote } = shownQuote(q.text, q.quotedMessage, false);
              const preview = displayText ? displayText(words) : words;
              if (q.source.kind === "child") {
                // A queued report from a launched thread reads as its reports, never the frame written for the agent.
                const reports = parseRemoteReports(q.text)?.reports ?? null;
                const first = reports?.[0];
                return (
                  <li key={q.inputId} data-queued-row-kind="child" className="relative rounded-sm">
                    <ComposerBanner.Row>
                      <ComposerBanner.Icon>
                        {first ? (
                          <span aria-hidden className={cn("size-1.5 rounded-full", REMOTE_REPORT_STATUS_TONE[first.status].dot)} />
                        ) : null}
                      </ComposerBanner.Icon>
                      <ComposerBanner.Content className="text-muted-foreground">
                        <span className="min-w-0 flex-1 truncate" data-queued-remote-report={reports ? "" : undefined}>
                          {reports
                            ? reports
                                .map((report) =>
                                  [report.machine, remoteReportStatusLabel(webT, report), remoteReportPreview(report.body, 90)]
                                    .filter((part) => part)
                                    .join(" · "),
                                )
                                .join("  ·  ")
                            : preview}
                        </span>
                      </ComposerBanner.Content>
                    </ComposerBanner.Row>
                  </li>
                );
              }

              const waiting = hasChildWake && q.mode !== "interrupt";
              const canResumeHere = !running && index === firstHumanIndex;
              if (isSystemNotice(q)) {
                const board = q.text.startsWith("[board wake] ");
                const label = board ? webT("composer.queued.boardWake") : preview;
                return (
                  <li key={q.inputId} data-queued-row-kind="system" className="relative rounded-sm">
                    <ComposerBanner.Row>
                      <ComposerBanner.Icon />
                      <ComposerBanner.Content className="text-muted-foreground">
                        <Tooltip>
                          <TooltipTrigger render={<span className="min-w-0 flex-1 truncate" />}>
                            {label}
                          </TooltipTrigger>
                          <TooltipPopup side="top" className="max-w-96 break-words">
                            {label}
                          </TooltipPopup>
                        </Tooltip>
                      </ComposerBanner.Content>
                      <ComposerBanner.Actions>
                        {canSteer(q) && !board ? (
                          <Tooltip>
                            <TooltipTrigger render={<span className="flex shrink-0" />}>
                              <Button
                                size="xs"
                                variant="ghost-muted"
                                aria-label={webT("composer.queued.steerNowAria")}
                                data-queued-steer={threadId}
                                onClick={() => steer(q.inputId)}
                              >
                                <CornerUpRightIcon />
                                {webT("composer.queued.steer")}
                              </Button>
                            </TooltipTrigger>
                            <TooltipPopup>{remoteLockedReason ?? webT("composer.queued.steerTooltip")}</TooltipPopup>
                          </Tooltip>
                        ) : null}
                        {canResumeHere ? (
                          <Button
                            size="xs"
                            variant="ghost-muted"
                            aria-label={webT("composer.queued.sendNowAria")}
                            onClick={() => void runQueue({ type: "resume_queue", threadId, ...scope })}
                          >
                            <CornerUpRightIcon />
                            {webT("composer.queued.sendNow")}
                          </Button>
                        ) : null}
                        <Tooltip>
                          <TooltipTrigger
                            render={
                              <ComposerBanner.Dismiss
                                aria-label={webT("composer.queued.deleteAria")}
                                onClick={() => {
                                  void runQueue({ type: "cancel_queued", threadId, ...scope, inputId: q.inputId });
                                }}
                              />
                            }
                          />
                          <TooltipPopup>{remoteLockedReason ?? webT("composer.queued.removeTooltip")}</TooltipPopup>
                        </Tooltip>
                      </ComposerBanner.Actions>
                    </ComposerBanner.Row>
                    {refusedBody(q)}
                  </li>
                );
              }
              const isEditing = editingInputId !== null && editingInputId === q.inputId;
              const canDragRow = reorderableHumanCount > 1;
              const showDropBefore = dragState?.insertIndex === index;
              const showDropAfter =
                index === queued.length - 1 && dragState?.insertIndex === queued.length;

              return (
                <li
                  key={q.inputId}
                  data-queued-row-kind="user"
                  aria-current={isEditing ? "true" : undefined}
                  draggable={canDragRow}
                  className={cn(
                    "relative rounded-sm",
                    isEditing && "bg-accent text-accent-foreground",
                    dragState !== null && dragState.inputId === q.inputId && "opacity-50",
                  )}
                  onDragStart={(event) => {
                    if (dragArmedInputIdRef.current !== q.inputId) {
                      event.preventDefault();
                      return;
                    }
                    event.dataTransfer.setData(QUEUED_INPUT_DRAG_TYPE, q.inputId);
                    event.dataTransfer.effectAllowed = "move";
                    updateDragState({ inputId: q.inputId, insertIndex: null });
                  }}
                  onDragEnd={() => {
                    dragArmedInputIdRef.current = null;
                    updateDragState(null);
                  }}
                  onDragOver={(event) => {
                    const current = dragStateRef.current;
                    if (current === null) return;
                    const draggedIndex = queued.findIndex((item) => item.inputId === current.inputId);
                    if (draggedIndex === -1) return;
                    const rect = event.currentTarget.getBoundingClientRect();
                    const candidate = event.clientY < rect.top + rect.height / 2 ? index : index + 1;
                    const valid = computeQueuedReorderIds(queued, draggedIndex, candidate) !== null;
                    if (!valid) {
                      if (current.insertIndex !== null) {
                        updateDragState({ inputId: current.inputId, insertIndex: null });
                      }
                      return;
                    }
                    event.preventDefault();
                    event.dataTransfer.dropEffect = "move";
                    if (current.insertIndex !== candidate) {
                      updateDragState({ inputId: current.inputId, insertIndex: candidate });
                    }
                  }}
                  onDrop={(event) => {
                    const current = dragStateRef.current;
                    if (current === null) return;
                    event.preventDefault();
                    completeDrag(current.inputId, current.insertIndex);
                  }}
                >
                  {showDropBefore ? (
                    <span
                      aria-hidden
                      className="pointer-events-none absolute inset-x-0 top-0 h-0.5 rounded bg-primary/70"
                    />
                  ) : null}
                  {showDropAfter ? (
                    <span
                      aria-hidden
                      className="pointer-events-none absolute inset-x-0 bottom-0 h-0.5 rounded bg-primary/70"
                    />
                  ) : null}
                  <ComposerBanner.Row>
                    <ComposerBanner.Icon aria-hidden={false}>
                      <Button
                        size="icon-xs"
                        variant="ghost-muted"
                        aria-label={webT("composer.queued.reorderAria")}
                        className="cursor-grab active:cursor-grabbing disabled:cursor-default"
                        onPointerDown={() => {
                          dragArmedInputIdRef.current = q.inputId;
                        }}
                        onKeyDown={(event) => {
                          if (isImeComposingEvent(event)) return;
                          if (event.key === "ArrowUp") {
                            const ids = computeQueuedReorderIds(queued, index, index - 1);
                            if (!ids) return;
                            event.preventDefault();
                            void runQueue({ type: "reorder_queued", threadId, ...scope, inputIds: ids });
                          } else if (event.key === "ArrowDown") {
                            const ids = computeQueuedReorderIds(queued, index, index + 2);
                            if (!ids) return;
                            event.preventDefault();
                            void runQueue({ type: "reorder_queued", threadId, ...scope, inputIds: ids });
                          }
                        }}
                      >
                        <GripVerticalIcon />
                      </Button>
                    </ComposerBanner.Icon>
                    <ComposerBanner.Content className="text-foreground/80">
                      {isEditing ? <span className="sr-only">{webT("composer.queued.editingPrefix")} </span> : null}
                      {quote ? <QuoteIcon role="img" aria-label={webT("threadView.quotedMessage")} className="size-3 shrink-0 text-muted-foreground" /> : null}
                      <Tooltip>
                        <TooltipTrigger render={<span className="min-w-0 flex-1 truncate" />}>
                          {preview}
                        </TooltipTrigger>
                        <TooltipPopup side="top" className="max-w-96 break-words">
                          {quote ? <QuoteBlock author={quoteAuthor(quote, webT)} excerpt={quote.excerpt} className="mb-1" /> : null}
                          {preview}
                        </TooltipPopup>
                      </Tooltip>
                    </ComposerBanner.Content>
                    <ComposerBanner.Actions>
                      {isEditing && onCancelEdit ? (
                        <Button
                          size="xs"
                          variant="ghost"
                          aria-label={webT("composer.queued.cancelEditAria")}
                          onClick={onCancelEdit}
                        >
                          {webT("composer.queued.cancelEdit")}
                        </Button>
                      ) : (
                        <>
                          <Tooltip>
                            <TooltipTrigger
                              render={
                                <Button
                                  size="icon-xs"
                                  variant="ghost-muted"
                                  aria-label={webT("composer.queued.editAria")}
                                  onClick={() => edit(q)}
                                />
                              }
                            >
                              <PencilIcon />
                            </TooltipTrigger>
                            <TooltipPopup>{remoteLockedReason ?? webT("composer.queued.editTooltip")}</TooltipPopup>
                          </Tooltip>
                          {canSteer(q) || canResumeHere ? (
                            <Tooltip>
                              <TooltipTrigger render={<span className="flex shrink-0" />}>
                                <Button
                                  size="xs"
                                  variant="ghost-muted"
                                  aria-label={
                                    running
                                      ? webT("composer.queued.steerNowAria")
                                      : webT("composer.queued.sendNowAria")
                                  }
                                  // thread.steerQueuedMessage (mod+shift+enter) clicks the active thread's first marked Steer.
                                  data-queued-steer={running ? threadId : undefined}
                                  onClick={() => {
                                    if (!running) {
                                      void runQueue({ type: "resume_queue", threadId, ...scope });
                                      return;
                                    }
                                    steer(q.inputId);
                                  }}
                                >
                                  <CornerUpRightIcon />
                                  {running ? webT("composer.queued.steer") : webT("composer.queued.sendNow")}
                                </Button>
                              </TooltipTrigger>
                              <TooltipPopup>
                                {remoteLockedReason ??
                                  (running ? webT("composer.queued.steerTooltip") : webT("composer.queued.startTurnTooltip"))}
                              </TooltipPopup>
                            </Tooltip>
                          ) : null}
                          <Tooltip>
                            <TooltipTrigger
                              render={
                                <ComposerBanner.Dismiss
                                  aria-label={webT("composer.queued.deleteAria")}
                                  onClick={() => {
                                    void runQueue({
                                      type: "cancel_queued",
                                      threadId,
                                      ...scope,
                                      inputId: q.inputId,
                                    });
                                  }}
                                />
                              }
                            />
                            <TooltipPopup>{remoteLockedReason ?? webT("composer.queued.removeTooltip")}</TooltipPopup>
                          </Tooltip>
                        </>
                      )}
                    </ComposerBanner.Actions>
                  </ComposerBanner.Row>
                  {waiting ? (
                    <ComposerBanner.Body className="pb-1 text-muted-foreground">
                      {webT("composer.queued.waitingForChild")}
                    </ComposerBanner.Body>
                  ) : null}
                  {refusedBody(q)}
                </li>
              );
            })}
          </ComposerBanner.Children>
        </ComposerBanner.Scroll>
      </ComposerBanner.Root>
    </ComposerBanner.Attachment>
  );
}
