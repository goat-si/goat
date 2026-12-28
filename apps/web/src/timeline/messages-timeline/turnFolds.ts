import * as DateTime from "effect/DateTime";
import { isLiveSubagentTurnItem } from "@goat2/client/runtime/state/subagentRuntime";
import { RunId, type RunAttemptId } from "@goat2/contracts";
import { isSubstantiveAssistantReplyText } from "@goat2/client/runtime/shared/assistantReplyText";
import {
  timelineEntryIsPersistentResourceCard,
  workEntryDisplayIndicatesToolFailure,
  type TimelineEntry,
} from "../../session-logic";
import { formatDuration } from "@goat2/client/orchestration-timing";
import { timelineEntryFailedItem } from "../../components/chat/timelineFailedRuns";
import type { TimelineLatestRun } from "../../components/chat/timelineLatestRun";
import {
  lastResponseBoundaryIndex,
  responseBoundaryRunId,
  timelineEntryEnd,
  timelineEntryIsCompaction,
  timelineEntryIsSteer,
  timelineEntryStartsResponse,
} from "../../components/chat/timelineResponseBoundary";
import { computeElapsedMs, maxIsoTimestamp } from "./timing";
import type { TurnFoldStatus } from "./types";
import { timelineEntryRunId } from "./workEntryLabels";

export interface TurnFold {
  runId: RunId;
  anchorEntryId: string;
  createdAt: string;
  hiddenEntryIds: ReadonlySet<string>;
  /** Every entry in the segment, including the cards a fold never hides. */
  entryIds: ReadonlySet<string>;
  status: TurnFoldStatus;
  duration: string | null;
  /** Set when the host's replay left this turn's work out (Perf-R6a): opening the fold loads it. */
  hostFold?: HostFoldedTurn;
}

/**
 * A settled turn the host's replay sent without its work (subscribe_thread foldSettledTurns, Perf-R6a): its fold row shows
 * even when nothing here is left to hide, and opening it loads the omitted lines (HostClient.expandFoldedTurn).
 */
export interface HostFoldedTurn {
  /** The run's time as the host measured it (FoldedTurnDigest.durationMs); the folded work is missing here. */
  readonly durationMs?: number | undefined;
  /** When the run started (its run.started line), to place the row of a run that has neither a prompt nor an answer. */
  readonly startedAt?: string | undefined;
  readonly loading: boolean;
  readonly error: string | null;
}

/** The host-folded turns by run, from a thread view's digests, the pages loading them and its lines; undefined when none. */
export function hostFoldedTurnsByRunId(
  digests: ReadonlyArray<{ readonly runId: string; readonly durationMs?: number | undefined }> | undefined,
  pages: Readonly<Record<string, { readonly reqId: string | null; readonly error?: string | undefined }>> | undefined,
  lines?: ReadonlyArray<{ readonly type: string; readonly at: string }>,
  activeRunIds?: ReadonlySet<string> | undefined,
): ReadonlyMap<RunId, HostFoldedTurn> | undefined {
  if (digests === undefined || digests.length === 0) return undefined;
  const visibleDigests = activeRunIds ? digests.filter((d) => activeRunIds.has(d.runId)) : digests;
  if (visibleDigests.length === 0) return undefined;
  const startedAt = new Map<string, string>();
  const folded = new Set(visibleDigests.map((digest) => digest.runId));
  for (const line of lines ?? []) {
    const runId = line.type === "run.started" ? (line as { readonly runId?: string }).runId : undefined;
    if (runId !== undefined && folded.has(runId)) startedAt.set(runId, line.at);
  }
  const byRunId = new Map<RunId, HostFoldedTurn>();
  for (const digest of visibleDigests) {
    const page = pages?.[digest.runId];
    const started = startedAt.get(digest.runId);
    byRunId.set(RunId.make(digest.runId), {
      ...(digest.durationMs === undefined ? {} : { durationMs: digest.durationMs }),
      ...(started === undefined ? {} : { startedAt: started }),
      loading: page?.reqId != null,
      error: page?.reqId == null ? (page?.error ?? null) : null,
    });
  }
  return byRunId;
}

export interface SupersededAttemptFold {
  readonly deferredWorkItemIds: ReadonlyArray<string>;
  readonly runId: RunId;
  readonly attemptId: RunAttemptId;
  readonly anchorEntryId: string;
  readonly createdAt: string;
  readonly hiddenEntryIds: ReadonlySet<string>;
}

// Replies a fold never hides: every reply marked final, and every finished substantive reply without a phase (an
// engine that sends no phase, a reply written before a steer or a wakeup). Thin unphased narration and explicit
// commentary still fold; only an explicit final phase proves a short reply cut short by steering was an answer.
export function retainedAssistantReplyEntryIds(
  timelineEntries: ReadonlyArray<TimelineEntry>,
): ReadonlySet<string> {
  const replyEntryIds = new Set<string>();
  const lastOutputByAttemptId = new Map<RunAttemptId, TimelineEntry>();
  for (const entry of timelineEntries) {
    const reply = entry.kind === "message" ? entry.projectedItem?.item : undefined;
    if (
      entry.kind === "message" &&
      reply?.type === "assistant_message" &&
      (reply.phase === "final_answer" ||
        (reply.phase === undefined &&
          !entry.message.streaming &&
          reply.status === "completed" &&
          isSubstantiveAssistantReplyText(reply.text)))
    )
      replyEntryIds.add(entry.id);

    if (
      entry.attempt?.status !== "superseded" ||
      (entry.kind === "message" && entry.message.role === "user") ||
      (entry.kind === "work" &&
        (entry.entry.itemType === "system_notice" || entry.entry.itemType === "notification")) ||
      (entry.kind !== "message" && entry.kind !== "work")
    ) {
      continue;
    }
    const previous = lastOutputByAttemptId.get(entry.attempt.id);
    const deferredEnd =
      previous?.kind === "work"
        ? previous.entry.projectedItem?.item.deferredWork?.lastOrdinal
        : undefined;
    const ordinal =
      entry.kind === "work"
        ? entry.entry.projectedItem?.item.ordinal
        : entry.kind === "message"
          ? entry.projectedItem?.item.ordinal
          : undefined;
    if (deferredEnd !== undefined && ordinal !== undefined && deferredEnd > ordinal) continue;
    lastOutputByAttemptId.set(entry.attempt.id, entry);
  }
  for (const entry of lastOutputByAttemptId.values()) {
    const item = entry.kind === "message" ? entry.projectedItem?.item : undefined;
    const supersededAt = entry.attempt?.completedAt ?? null;
    if (
      entry.kind === "message" &&
      !entry.message.streaming &&
      item?.type === "assistant_message" &&
      item.phase === undefined &&
      item.status === "completed" &&
      item.completedAt !== null &&
      supersededAt !== null &&
      DateTime.isLessThan(item.completedAt, supersededAt)
    ) {
      replyEntryIds.add(entry.id);
    }
  }
  return replyEntryIds;
}

const EMPTY_REQUEST_IDS: ReadonlySet<string> = new Set();

// A question keeps the message before it readable while it is open (#6048) and once a person answered it (#6296): the
// answer card stays in the timeline, and the person acts on that message next. An answer is a stored questionAnswer or
// an `answered` request.resolved line. Dismissed, cancelled, expired, message-mode and unloaded questions have neither.
function questionKeepsContext(
  entry: TimelineEntry,
  openRequestIds: ReadonlySet<string>,
  answeredRequestIds: ReadonlySet<string>,
): boolean {
  if (entry.kind !== "work" || entry.entry.itemType !== "user_input_request") return false;
  if (entry.entry.questionAnswer !== undefined) return true;
  const named = (id: string) => openRequestIds.has(id) || answeredRequestIds.has(id);
  const payload = entry.entry.structuredPayload;
  if (payload !== undefined && payload.type === "user_input_request") {
    return named(payload.requestId) || named(`${payload.runId ?? ""}/${payload.id}`);
  }
  return named(`${entry.entry.runId ?? ""}/${entry.id}`);
}

// While a user-input request is open or answered, the assistant message just before it stays readable,
// including a table or live-html fence in that message. A tool between them stays folded. The walk
// stops at an earlier question, a user message, another attempt, and the steer before this segment.
function questionContextEntryIds(
  entries: readonly TimelineEntry[],
  steerSegments: readonly { readonly startIndex: number }[],
  openRequestIds: ReadonlySet<string>,
  answeredRequestIds: ReadonlySet<string>,
): ReadonlySet<string> {
  const kept = new Set<string>();
  for (let index = 0; index < entries.length; index += 1) {
    const entry = entries[index];
    if (entry === undefined || !questionKeepsContext(entry, openRequestIds, answeredRequestIds)) continue;
    const attemptId = entry.attempt?.id ?? null;
    const segmentStart =
      steerSegments.findLast((segment) => segment.startIndex <= index)?.startIndex ?? 0;
    for (let previous = index - 1; previous >= segmentStart; previous -= 1) {
      const candidate = entries[previous];
      if (candidate === undefined) break;
      if (candidate.attempt?.status === "superseded") break;
      if ((candidate.attempt?.id ?? null) !== attemptId) break;
      if (candidate.kind === "message" && candidate.message.role === "user") break;
      if (candidate.kind === "work" && candidate.entry.itemType === "user_input_request") break;
      if (
        candidate.kind === "message" &&
        candidate.message.role === "assistant" &&
        !candidate.message.streaming
      ) {
        kept.add(candidate.id);
        break;
      }
    }
  }
  return kept;
}

export function deriveSupersededAttemptFolds(
  timelineEntries: ReadonlyArray<TimelineEntry>,
  unfoldedRunIds: ReadonlySet<RunId>,
  liveSubagentEntryIds: ReadonlySet<string>,
  retainedReplyEntryIds: ReadonlySet<string>,
): ReadonlyMap<string, SupersededAttemptFold> {
  const retainedAttemptIds = new Set(
    timelineEntries.flatMap((entry) =>
      entry.attempt !== undefined && retainedReplyEntryIds.has(entry.id) ? [entry.attempt.id] : [],
    ),
  );
  const entriesByAttemptId = new Map<RunAttemptId, TimelineEntry[]>();
  for (const entry of timelineEntries) {
    if (
      entry.attempt?.status !== "superseded" ||
      retainedAttemptIds.has(entry.attempt.id) ||
      unfoldedRunIds.has(entry.attempt.runId) ||
      (entry.kind === "message" && entry.message.role === "user") ||
      (entry.kind === "event" && entry.projectedItem.item.type === "handoff") ||
      entry.kind === "html-render" ||
      entry.kind === "mcp-app" ||
      timelineEntryIsPersistentResourceCard(entry) ||
      liveSubagentEntryIds.has(entry.id) ||
      (entry.kind === "work" && entry.entry.itemType === "system_notice")
    ) {
      continue;
    }
    const entries = entriesByAttemptId.get(entry.attempt.id) ?? [];
    entries.push(entry);
    entriesByAttemptId.set(entry.attempt.id, entries);
  }

  const foldsByAnchorEntryId = new Map<string, SupersededAttemptFold>();
  for (const entries of entriesByAttemptId.values()) {
    const firstEntry = entries[0];
    const attempt = firstEntry?.attempt;
    if (firstEntry === undefined || attempt === undefined) continue;
    foldsByAnchorEntryId.set(firstEntry.id, {
      deferredWorkItemIds: entries.flatMap((entry) =>
        entry.kind === "work" && entry.entry.projectedItem?.item.deferredWork
          ? [String(entry.entry.projectedItem.sourceItemId)]
          : [],
      ),
      runId: attempt.runId,
      attemptId: attempt.id,
      anchorEntryId: firstEntry.id,
      createdAt: firstEntry.createdAt,
      hiddenEntryIds: new Set(entries.map((entry) => entry.id)),
    });
  }
  return foldsByAnchorEntryId;
}

// Children can outlive their launching turn; keep cards visible while the footer counts them.
export function liveSubagentCardEntryIds(entries: ReadonlyArray<TimelineEntry>): ReadonlySet<string> {
  const visible = new Set<string>();
  let batch: Array<Extract<TimelineEntry, { kind: "event" }>> = [];
  const flush = () => {
    if (batch.length === 0) return;
    if (batch.some((entry) => isLiveSubagentTurnItem(entry.projectedItem.item))) {
      for (const entry of batch) visible.add(entry.id);
    }
    batch = [];
  };
  for (const entry of entries) {
    if (entry.kind !== "event" || entry.projectedItem.item.type !== "subagent") {
      flush();
      continue;
    }
    const item = entry.projectedItem.item;
    const previous = batch.at(-1)?.projectedItem.item;
    if (
      previous !== undefined &&
      (previous.runId !== item.runId || previous.providerTurnId !== item.providerTurnId)
    ) {
      flush();
    }
    batch.push(entry);
  }
  flush();
  return visible;
}

function timelineEntryFoldRunId(entry: TimelineEntry, runlessKey: RunId | null): RunId | null {
  if (entry.kind === "work" && entry.entry.itemType === "system_notice") return null;
  if (entry.kind === "sent-message") return entry.runId ?? runlessKey;
  if (entry.kind === "message" && entry.message.role === "assistant") {
    return entry.message.runId ?? runlessKey;
  }
  if (entry.kind === "work") {
    return entry.entry.runId ?? runlessKey;
  }
  if (
    entry.kind === "event" &&
    (timelineEntryIsPersistentResourceCard(entry) || entry.projectedItem.item.type === "subagent")
  ) {
    return entry.projectedItem.item.runId ?? runlessKey;
  }
  return null;
}

export function deriveActiveVisualResponseRunIds(input: {
  timelineEntries: ReadonlyArray<TimelineEntry>;
  unsettledRunId: RunId | null;
  isWorking: boolean;
}): ReadonlySet<RunId> {
  const runIds = new Set<RunId>();
  if (input.unsettledRunId === null) {
    return runIds;
  }

  runIds.add(input.unsettledRunId);
  if (!input.isWorking) {
    return runIds;
  }

  const latestResponseBoundaryIndex = lastResponseBoundaryIndex(input.timelineEntries);
  for (
    let index = latestResponseBoundaryIndex + 1;
    index < input.timelineEntries.length;
    index += 1
  ) {
    const runId = timelineEntryRunId(input.timelineEntries[index]!);
    if (runId !== null) {
      runIds.add(runId);
    }
  }
  return runIds;
}

export function deriveTurnFolds(input: {
  timelineEntries: ReadonlyArray<TimelineEntry>;
  terminalAssistantMessageIds: ReadonlySet<string>;
  latestRun: TimelineLatestRun | null;
  unfoldedRunIds: ReadonlySet<RunId>;
  runlessWorkActive: boolean;
  liveSubagentEntryIds: ReadonlySet<string>;
  retainedAssistantReplyEntryIds: ReadonlySet<string>;
  /** Turns the host's replay folded (Perf-R6a): each keeps a fold row whatever is left here to hide. */
  hostFoldedTurns?: ReadonlyMap<RunId, HostFoldedTurn> | undefined;
  /** Request ids still open in the log, plus `runId/itemId` for each. Omitted means no question context is kept. */
  openRequestIds?: ReadonlySet<string> | undefined;
  /** Request ids a person answered in the log, keyed like `openRequestIds` (#6296). */
  answeredRequestIds?: ReadonlySet<string> | undefined;
  /** Failed tool entry ids superseded by a later success of the same tool in the same turn. */
  supersededFailedToolEntryIds?: ReadonlySet<string> | undefined;
}): ReadonlyMap<string, TurnFold> {
  const interruptedRunIds = new Set<RunId>();
  const promptIndexByRunId = new Map<RunId, number>();
  for (const [index, entry] of input.timelineEntries.entries()) {
    if (timelineEntryStartsResponse(entry)) {
      const runId = responseBoundaryRunId(entry);
      if (runId !== null && !promptIndexByRunId.has(runId)) promptIndexByRunId.set(runId, index);
    }
    if (
      entry.kind === "event" &&
      entry.projectedItem.item.runId !== null &&
      (entry.projectedItem.item.type === "run_interrupt_request" ||
        entry.projectedItem.item.type === "run_interrupt_result")
    ) {
      interruptedRunIds.add(entry.projectedItem.item.runId);
    }
  }

  interface TurnGroup {
    entries: Array<TimelineEntry>;
    terminalEntry: Extract<TimelineEntry, { kind: "message" }> | null;
    hasStreamingMessage: boolean;
    // Entry timestamps omit startup and can collapse steered turns to an instant.
    startBoundary: string | null;
    anchorEntryId: string;
    /**
     * Each steer after the turn has produced output starts a new segment at
     * this index into `entries`, so the steer sits between the work it split.
     */
    steerSegments: Array<{ startIndex: number; steer: TimelineEntry }>;
  }
  const groupsByRunId = new Map<RunId, TurnGroup>();
  const runlessFailedKeys = new Set<RunId>();

  // Key runless responses per prompt to prevent V2 runs unfolding imported turns.
  let runlessKey: RunId | null = null;
  let responseKey: RunId | null = null;
  let pendingBoundary: { createdAt: string; anchorEntryId: string } | null = null;
  for (const [index, entry] of input.timelineEntries.entries()) {
    if (timelineEntryStartsResponse(entry)) {
      const nextEntry = input.timelineEntries[index + 1];
      pendingBoundary = nextEntry
        ? { createdAt: entry.createdAt, anchorEntryId: nextEntry.id }
        : null;
      const boundaryRunId = responseBoundaryRunId(entry);
      runlessKey = boundaryRunId == null ? RunId.make(`runless:${entry.id}`) : null;
      responseKey = boundaryRunId ?? runlessKey;
      continue;
    }
    if (entry.kind === "message" && timelineEntryIsSteer(entry)) {
      const steerRunId = entry.message.runId ?? responseKey;
      const group = steerRunId === null ? undefined : groupsByRunId.get(steerRunId);
      if (group !== undefined && group.entries.length > 0) {
        // Back-to-back steers split once, after the last of them.
        if (group.steerSegments.at(-1)?.startIndex === group.entries.length) {
          group.steerSegments.pop();
        }
        group.steerSegments.push({ startIndex: group.entries.length, steer: entry });
      }
      continue;
    }
    const ownRunId = timelineEntryFoldRunId(entry, runlessKey);
    if (!ownRunId) {
      continue;
    }
    // Resumed subagents keep their position and fold with their original turn.
    const runId =
      responseKey !== null && (promptIndexByRunId.get(ownRunId) ?? -1) > index
        ? responseKey
        : ownRunId;
    if (runId === runlessKey && timelineEntryFailedItem(entry) !== null) {
      runlessFailedKeys.add(runId);
    }
    let group = groupsByRunId.get(runId);
    if (!group) {
      group = {
        entries: [],
        terminalEntry: null,
        hasStreamingMessage: false,
        startBoundary: pendingBoundary?.createdAt ?? null,
        anchorEntryId: pendingBoundary?.anchorEntryId ?? entry.id,
        steerSegments: [],
      };
      pendingBoundary = null;
      groupsByRunId.set(runId, group);
    }
    group.entries.push(entry);
    if (entry.kind === "message") {
      if (input.terminalAssistantMessageIds.has(entry.message.id)) {
        group.terminalEntry = entry;
      }
      if (entry.message.streaming) {
        group.hasStreamingMessage = true;
      }
    }
  }

  const foldsByAnchorEntryId = new Map<string, TurnFold>();
  for (const [runId, group] of groupsByRunId) {
    // The host folds settled turns only (never the latest or a running one), and their work is not here to show
    // unfolded: the row is the only way to reach it.
    const hostFold = input.hostFoldedTurns?.get(runId);
    if (
      hostFold === undefined &&
      (input.unfoldedRunIds.has(runId) ||
        interruptedRunIds.has(runId) ||
        runlessFailedKeys.has(runId) ||
        (input.runlessWorkActive && runId === runlessKey))
    ) {
      continue;
    }
    if (group.hasStreamingMessage) {
      continue;
    }
    const hiddenEntryIds = new Set<string>();
    const keptQuestionContextIds = questionContextEntryIds(
      group.entries,
      group.steerSegments,
      input.openRequestIds ?? EMPTY_REQUEST_IDS,
      input.answeredRequestIds ?? EMPTY_REQUEST_IDS,
    );
    const terminalEntryIndex = group.terminalEntry
      ? group.entries.findIndex((entry) => entry.id === group.terminalEntry?.id)
      : group.entries.length;
    const segmentStart =
      group.steerSegments.findLast((segment) => segment.startIndex <= terminalEntryIndex)
        ?.startIndex ?? 0;
    // Retain contiguous unphased trailing assistant messages (e.g. multi-step replies with no
    // intervening tool call) within the same steer segment so a short final tail never swallows
    // the substantive reply above it. Explicit `commentary` still folds.
    const trailingReplyEntryIds = new Set<string>();
    if (group.terminalEntry !== null && terminalEntryIndex > segmentStart) {
      const terminalAttemptId = group.terminalEntry.attempt?.id ?? null;
      for (let index = terminalEntryIndex - 1; index >= segmentStart; index -= 1) {
        const prev = group.entries[index];
        if (!prev) break;
        if (prev.attempt?.status === "superseded") break;
        if ((prev.attempt?.id ?? null) !== terminalAttemptId) break;
        if (prev.kind === "message" && prev.message.role === "assistant" && !prev.message.streaming) {
          if (
            prev.projectedItem?.item.type === "assistant_message" &&
            prev.projectedItem.item.phase === "commentary"
          ) {
            break;
          }
          trailingReplyEntryIds.add(prev.id);
          continue;
        }
        if (prev.kind === "work" && prev.entry.itemType === "reasoning") {
          continue;
        }
        break;
      }
    }
    // A last message of files alone does not replace the words before it.
    const terminal = group.terminalEntry;
    if (terminal?.kind === "message" && !terminal.message.text.trim() && terminal.message.attachments?.length) {
      const words = group.entries
        .slice(segmentStart, terminalEntryIndex)
        .findLast((entry) => entry.kind === "message" && entry.message.role === "assistant" && entry.message.text.trim());
      if (words) trailingReplyEntryIds.add(words.id);
    }
    // Folded dividers lose their place in the turn, so only the latest stays visible.
    const visibleCompactionId = group.entries.findLast(timelineEntryIsCompaction)?.id;
    for (const [index, entry] of group.entries.entries()) {
      if (entry.id === group.terminalEntry?.id) {
        continue;
      }
      const isCompaction = timelineEntryIsCompaction(entry);
      const isFoldableTrailingActivity =
        entry.kind === "work" &&
        entry.entry.toolLifecycleStatus !== "inProgress" &&
        (!workEntryDisplayIndicatesToolFailure(entry.entry) ||
          (input.supersededFailedToolEntryIds?.has(entry.id) ?? false));
      if (!isCompaction && index > terminalEntryIndex && !isFoldableTrailingActivity) {
        continue;
      }
      if (
        entry.id === visibleCompactionId ||
        timelineEntryIsPersistentResourceCard(entry) ||
        input.liveSubagentEntryIds.has(entry.id) ||
        input.retainedAssistantReplyEntryIds.has(entry.id) ||
        trailingReplyEntryIds.has(entry.id) ||
        keptQuestionContextIds.has(entry.id)
      ) {
        continue;
      }
      if (entry.kind === "work" && entry.entry.itemType === "notification") continue;
      if (entry.kind === "work" && entry.entry.questionAnswer !== undefined) continue;
      hiddenEntryIds.add(entry.id);
    }
    if (hiddenEntryIds.size === 0 && hostFold === undefined) {
      continue;
    }
    const hidesNonCompactionWork = (entries: ReadonlyArray<TimelineEntry>) =>
      entries.some((entry) => hiddenEntryIds.has(entry.id) && !timelineEntryIsCompaction(entry));
    if (!hidesNonCompactionWork(group.entries) && hostFold === undefined) {
      continue;
    }

    const firstEntry = group.entries[0];
    const lastEntry = group.entries.at(-1);
    if (!firstEntry || !lastEntry) {
      continue;
    }

    const isLatestInterruptedTurn =
      input.latestRun?.runId === runId && input.latestRun.status === "interrupted";
    // A turn cut short by a steer leaves trailing work entries behind its
    // terminal message — take whichever ended last.
    const lastEntryEnd = timelineEntryEnd(lastEntry);
    const elapsedMs =
      hostFold?.durationMs !== undefined
        ? hostFold.durationMs
        : input.latestRun?.runId === runId && input.latestRun.startedAt && input.latestRun.completedAt
        ? computeElapsedMs(input.latestRun.startedAt, input.latestRun.completedAt)
        : computeElapsedMs(
            group.startBoundary ?? firstEntry.createdAt,
            maxIsoTimestamp(group.terminalEntry?.message.updatedAt ?? null, lastEntryEnd) ??
              lastEntryEnd,
          );
    const duration = elapsedMs !== null ? formatDuration(elapsedMs) : null;
    // The top row keeps the whole turn's time, steers included. Work after a
    // steer folds under its own row below that steer, keyed apart from the run
    // so each segment opens on its own.
    const segmentHiddenIds = (entries: ReadonlyArray<TimelineEntry>) =>
      new Set(entries.flatMap((entry) => (hiddenEntryIds.has(entry.id) ? [entry.id] : [])));
    const firstSegment = group.entries.slice(0, group.steerSegments[0]?.startIndex);
    if (hidesNonCompactionWork(firstSegment) || hostFold !== undefined) {
      foldsByAnchorEntryId.set(group.anchorEntryId, {
        runId,
        anchorEntryId: group.anchorEntryId,
        createdAt: group.startBoundary ?? firstEntry.createdAt,
        hiddenEntryIds: segmentHiddenIds(firstSegment),
        entryIds: new Set(firstSegment.map((entry) => entry.id)),
        status: isLatestInterruptedTurn ? "stopped" : "worked",
        duration,
        ...(hostFold === undefined ? {} : { hostFold }),
      });
    }
    for (const [index, { startIndex, steer }] of group.steerSegments.entries()) {
      const entries = group.entries.slice(startIndex, group.steerSegments[index + 1]?.startIndex);
      const anchorEntry = entries[0];
      if (anchorEntry === undefined || !hidesNonCompactionWork(entries)) continue;
      const segmentMs = computeElapsedMs(
        steer.createdAt,
        entries.map(timelineEntryEnd).reduce<string | null>(maxIsoTimestamp, null) ??
          steer.createdAt,
      );
      foldsByAnchorEntryId.set(anchorEntry.id, {
        runId: RunId.make(`${runId}:steer:${steer.id}`),
        anchorEntryId: anchorEntry.id,
        createdAt: steer.createdAt,
        hiddenEntryIds: segmentHiddenIds(entries),
        entryIds: new Set(entries.map((entry) => entry.id)),
        status: "continued",
        duration: segmentMs !== null ? formatDuration(segmentMs) : null,
      });
    }
  }
  // A host-folded turn that settled without an answer has nothing left to draw, so no group: its row sits right after
  // the prompt that started it, or for a run started without one, before the first entry drawn after its start. Either
  // way on an entry of a later turn, which exists because the host never folds the latest turn.
  for (const [runId, hostFold] of input.hostFoldedTurns ?? []) {
    if (groupsByRunId.has(runId)) continue;
    const promptIndex = promptIndexByRunId.get(runId);
    const startedAt = hostFold.startedAt === undefined ? Number.NaN : Date.parse(hostFold.startedAt);
    const anchorIndex =
      promptIndex !== undefined
        ? promptIndex + 1
        : input.timelineEntries.findIndex((entry) => Date.parse(entry.createdAt) >= startedAt);
    const anchor = anchorIndex < 0 ? undefined : input.timelineEntries[anchorIndex];
    if (anchor === undefined || foldsByAnchorEntryId.has(anchor.id)) continue;
    foldsByAnchorEntryId.set(anchor.id, {
      runId,
      anchorEntryId: anchor.id,
      createdAt: (promptIndex === undefined ? undefined : input.timelineEntries[promptIndex]?.createdAt) ?? hostFold.startedAt ?? anchor.createdAt,
      hiddenEntryIds: new Set(),
      entryIds: new Set(),
      status: input.latestRun?.runId === runId && input.latestRun.status === "interrupted" ? "stopped" : "worked",
      duration: hostFold.durationMs !== undefined ? formatDuration(hostFold.durationMs) : null,
      hostFold,
    });
  }
  return foldsByAnchorEntryId;
}

/** The load a thread without older pages or folded turns hands to find. */
const NO_LOAD = (): void => {};

/**
 * What thread find reads as "more to load" (Perf-R6a): the work of the turns the host's replay folded, which lies inside
 * the loaded range, and older pages. Folded turns count only when `history.onFindOlder` (HostClient.readOlderForFind)
 * can load them. `onLoadOlder` is always one of the history's stable callbacks, never a new function per render: find
 * loads again whenever that reference changes, so a new one each streamed delta paged the whole thread under the reader.
 */
export function threadFindHistory(
  history:
    | {
        readonly hasOlder: boolean;
        readonly loading: boolean;
        readonly error?: string | null;
        readonly onLoadOlder: () => void;
        readonly onFindOlder?: (() => void) | undefined;
      }
    | undefined,
  foldedTurns: ReadonlyArray<{ readonly runId: string }> | undefined,
  foldPages: Readonly<Record<string, { readonly reqId: string | null; readonly error?: string | undefined }>> | undefined,
): { hasOlder: boolean; loading: boolean; pageError: string | null; onLoadOlder: () => void } {
  const findOlder = history?.onFindOlder;
  const folded = findOlder ? (foldedTurns ?? []) : [];
  const pages = folded.map((turn) => foldPages?.[turn.runId]);
  const failed = pages.find((page) => page?.reqId == null && page?.error !== undefined)?.error ?? null;
  return {
    hasOlder: folded.length > 0 || (history?.hasOlder ?? false),
    loading: pages.some((page) => page?.reqId != null) || (folded.length === 0 && (history?.loading ?? false)),
    pageError: folded.length > 0 ? failed : (history?.error ?? null),
    onLoadOlder: findOlder ?? history?.onLoadOlder ?? NO_LOAD,
  };
}
