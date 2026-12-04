// Attached GOAT 1 QueuedRunsControl surface adapted for GOAT 2 queued inputs.
// Lifted from GOAT 1 apps/web/src/components/chat/QueuedRunsControl.tsx and ComposerBanner.tsx (@916b5ccc1b2).
import { useId, useRef, useState, type ReactNode } from "react";
import type { MachineRef, QueuedInput } from "@goat2/contracts-rs";
import {
  CornerUpRightIcon,
  GripVerticalIcon,
  ListOrderedIcon,
  PencilIcon,
} from "~/components/solar";
import { cn } from "~/lib/utils";
import { ComposerBanner } from "../../../components/chat/ComposerBanner";
import { Button } from "../../../components/ui/button";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../../../components/ui/tooltip";
import type { HostClient } from "../../../../host/client.ts";
import { useWebLocale } from "../../../../i18n/index.ts";
import { isImeComposingEvent } from "../../../../ui-state/ime.ts";

export type QueuedCommand = Parameters<HostClient["command"]>[0];
export type QueuedCommandResult = Awaited<ReturnType<HostClient["command"]>>;

export interface ComposerQueuedMessagesProps {
  readonly queued: readonly QueuedInput[];
  readonly threadId: string;
  readonly running: boolean;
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
}

const QUEUED_INPUT_DRAG_TYPE = "application/x-goat-queued-input";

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
  run,
  edit,
  displayText,
  editingInputId = null,
  onCancelEdit,
  expanded: controlledExpanded,
  onExpandedChange,
  remoteLockedReason = null,
}: ComposerQueuedMessagesProps) {
  const [internalExpanded, setInternalExpanded] = useState(true);
  const expanded = controlledExpanded ?? internalExpanded;
  const toggleExpanded = () => {
    const next = !expanded;
    if (onExpandedChange) onExpandedChange(next);
    else setInternalExpanded(next);
  };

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

  const locale = useWebLocale();
  const ko = locale === "ko";
  if (queued.length === 0) return null;

  const scope = machine ? { machine } : {};
  const hasChildWake = queued.some((item) => item.source.kind === "child");
  const firstHumanIndex = queued.findIndex((item) => item.source.kind !== "child");
  const reorderableHumanCount = queued.filter((item) => item.source.kind !== "child").length;

  const commitReorder = (fromIndex: number, insertIndex: number) => {
    const ids = computeQueuedReorderIds(queued, fromIndex, insertIndex);
    if (!ids) return;
    void run({ type: "reorder_queued", threadId, ...scope, inputIds: ids });
  };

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
        aria-label={`${queued.length} queued message${queued.length === 1 ? "" : "s"}`}
        aria-live="polite"
        data-chat-composer-collapsed-controls="true"
        data-composer-queued-messages="true"
        className="relative z-0"
      >
        <ComposerBanner.Row
          render={<button type="button" />}
          aria-label={expanded ? "Collapse queued messages" : "Expand queued messages"}
          aria-expanded={expanded}
          aria-controls={queueListId}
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
          <ComposerBanner.Icon>
            <ListOrderedIcon />
          </ComposerBanner.Icon>
          <ComposerBanner.Content className="text-muted-foreground">Queued</ComposerBanner.Content>
          <ComposerBanner.Actions>
            <ComposerBanner.Count>{queued.length}</ComposerBanner.Count>
            <ComposerBanner.ToggleIcon expanded={expanded} />
          </ComposerBanner.Actions>
        </ComposerBanner.Row>
        <ComposerBanner.Scroll className={cn("max-h-32", !expanded && "hidden")}>
          <ComposerBanner.Children render={<ol />} id={queueListId}>
            {queued.map((q, index) => {
              const preview = displayText ? displayText(q.text) : q.text;
              if (q.source.kind === "child") {
                return (
                  <li key={q.inputId} data-queued-row-kind="child" className="relative rounded-sm">
                    <ComposerBanner.Row>
                      <ComposerBanner.Icon />
                      <ComposerBanner.Content className="text-muted-foreground">
                        <span className="min-w-0 flex-1 truncate">{preview}</span>
                      </ComposerBanner.Content>
                    </ComposerBanner.Row>
                  </li>
                );
              }

              const waiting = hasChildWake && q.mode !== "interrupt";
              const canResumeHere = !running && index === firstHumanIndex;
              const showRefused = refused?.threadId === threadId && refused.inputId === q.inputId;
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
                        aria-label="Reorder queued message (arrow keys)"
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
                            void run({ type: "reorder_queued", threadId, ...scope, inputIds: ids });
                          } else if (event.key === "ArrowDown") {
                            const ids = computeQueuedReorderIds(queued, index, index + 2);
                            if (!ids) return;
                            event.preventDefault();
                            void run({ type: "reorder_queued", threadId, ...scope, inputIds: ids });
                          }
                        }}
                      >
                        <GripVerticalIcon />
                      </Button>
                    </ComposerBanner.Icon>
                    <ComposerBanner.Content className="text-foreground/80">
                      {isEditing ? <span className="sr-only">Editing queued message: </span> : null}
                      <Tooltip>
                        <TooltipTrigger render={<span className="min-w-0 flex-1 truncate" />}>
                          {preview}
                        </TooltipTrigger>
                        <TooltipPopup side="top" className="max-w-96 break-words">
                          {preview}
                        </TooltipPopup>
                      </Tooltip>
                    </ComposerBanner.Content>
                    <ComposerBanner.Actions>
                      {isEditing && onCancelEdit ? (
                        <Button
                          size="xs"
                          variant="ghost"
                          aria-label="Cancel editing queued message"
                          onClick={onCancelEdit}
                        >
                          Cancel
                        </Button>
                      ) : (
                        <>
                          <Tooltip>
                            <TooltipTrigger
                              render={
                                <Button
                                  size="icon-xs"
                                  variant="ghost-muted"
                                  aria-label="Edit queued message"
                                  onClick={() => edit(q)}
                                />
                              }
                            >
                              <PencilIcon />
                            </TooltipTrigger>
                            <TooltipPopup>{remoteLockedReason ?? "Edit in the composer"}</TooltipPopup>
                          </Tooltip>
                          {running || canResumeHere ? (
                            <Tooltip>
                              <TooltipTrigger render={<span className="flex shrink-0" />}>
                                <Button
                                  size="xs"
                                  variant="ghost-muted"
                                  aria-label={
                                    running
                                      ? "Steer now"
                                      : "Send now (the queue resumes from the first message)"
                                  }
                                  onClick={() => {
                                    if (!running) {
                                      void run({ type: "resume_queue", threadId, ...scope });
                                      return;
                                    }
                                    void run({
                                      type: "promote_to_steer",
                                      threadId,
                                      ...scope,
                                      inputId: q.inputId,
                                    }).then((result) => {
                                      if (!result.ok && result.error?.reason === "steer_refused") {
                                        setRefused({
                                          threadId,
                                          inputId: q.inputId,
                                          message: result.error.message,
                                        });
                                      } else {
                                        setRefused(null);
                                      }
                                    });
                                  }}
                                >
                                  <CornerUpRightIcon />
                                  {running ? "Steer" : "Send now"}
                                </Button>
                              </TooltipTrigger>
                              <TooltipPopup>
                                {remoteLockedReason ??
                                  (running ? "Send as a steer instead" : "Start a turn with this message")}
                              </TooltipPopup>
                            </Tooltip>
                          ) : null}
                          <Tooltip>
                            <TooltipTrigger
                              render={
                                <ComposerBanner.Dismiss
                                  aria-label="Delete queued message"
                                  onClick={() => {
                                    void run({
                                      type: "cancel_queued",
                                      threadId,
                                      ...scope,
                                      inputId: q.inputId,
                                    });
                                  }}
                                />
                              }
                            />
                            <TooltipPopup>{remoteLockedReason ?? "Remove from queue"}</TooltipPopup>
                          </Tooltip>
                        </>
                      )}
                    </ComposerBanner.Actions>
                  </ComposerBanner.Row>
                  {waiting ? (
                    <ComposerBanner.Body className="pb-1 text-muted-foreground">
                      {ko ? "하위 작업 결과 처리 후 실행" : "Runs after child task results"}
                    </ComposerBanner.Body>
                  ) : null}
                  {showRefused ? (
                    <ComposerBanner.Body role="status" className="pb-1 text-muted-foreground">
                      {refused.message
                        ? refused.message
                        : ko
                          ? "스티어가 거부되었습니다. 현재 턴이 중지 중일 수 있으며 메시지는 대기열에 남아 있습니다."
                          : "Steering was refused. The active run may be stopping; this message stays queued."}{" "}
                      <button
                        type="button"
                        className="cursor-pointer underline hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
                        onClick={() => {
                          void run({ type: "resume_queue", threadId, ...scope }).then((result) => {
                            if (result.ok) setRefused(null);
                          });
                        }}
                      >
                        {ko ? "다음 턴으로 보내기" : "Send on next turn"}
                      </button>
                    </ComposerBanner.Body>
                  ) : null}
                </li>
              );
            })}
          </ComposerBanner.Children>
        </ComposerBanner.Scroll>
      </ComposerBanner.Root>
    </ComposerBanner.Attachment>
  );
}
