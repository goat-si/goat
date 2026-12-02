// GOAT 2 seam (lane F, devlog 070 Revision A2 step 1): GOAT 2 thread log lines -> v1 projected turn items, so the lifted
// v1 timeline logic (session-logic deriveTimelineEntriesFromVisibleTurnItems, MessagesTimeline.logic
// deriveMessagesTimelineRows) and rows render GOAT 2 threads unchanged. Items are built in v1's wire form (GOAT 2's
// TurnItem was lifted from v1's, plus v1-only base fields) and decoded with v1's own schema, so dates and brands behave
// exactly as in v1. An item type this build does not know is skipped on purpose, as v1's decoder skips unknown members
// (G35); a known item v1 cannot decode is reported in `undecodable`, never dropped silently.
//
// Rules: a user input shows once it reached a run (a system input as a quiet system_notice line) (run.started inputIds, or input.delivered accepted into its run); queued inputs stay in the queue banner. An item is grouped under its origin run by item.runId, also when it
// arrives after that run's run.finished (lane E, Part 2 late subagent completions). Streamed text for an unfinished
// item becomes the in-progress v1 item of its stream kind, at the end, the way v1's server folds deltas into its
// projection: assistant_text -> assistant_message, reasoning_text / reasoning_summary_text -> reasoning, plan_text ->
// proposed_plan. command_output / file_change_output are not drawn here: v1 shows live output only in the expanded
// item inspector (Part 2, details by engine locator), and GOAT 2 has no item before item.completed to hang it on. The
// host store keeps them out of ThreadView.streaming (HostState.toolOutput, batched 100ms, P3-R), so they never reach here.
// unknown has no v1 rendering.
import type { ChatAttachment } from "@goat2/contracts-rs";
import { ItemIdOwners } from "./itemKeys.ts";
import { ORCHESTRATION_V2_WORKSPACE_PREPARATION_FAILURE_CODE, OrchestrationV2ProjectedTurnItem } from "@goat/contracts";
import { isKnownTurnItem, type TurnItemKnown } from "@goat2/contracts-rs";
import * as Schema from "effect/Schema";
import type { ContentStreamKind, LogLine, RequestOpened, TurnItem } from "../../../../host/wire.ts";
import { askAnswer } from "../../../../host/askAnswer.ts";
import {
  createComputerUseHistoryTracker,
  cuaHistoryEntryAttachmentId,
  cuaHistoryEntryTitle,
  isComputerUseTimelineRequest,
  isEscEmergencyStopReason,
  type ComputerUseHistoryEntry,
} from "./cuaReceipts.ts";
import {
  appendOrCoalesceChildWakeNotification,
  applyChildReportedSubagentItem,
  applyChildStartedSubagentItem,
  parseChildCompletionWakeHeader,
  subagentItemTitle,
  type ChildCardsById,
  type CoalescedNotificationState,
  type EncodedTurnItem,
} from "./childSubagentRows.ts";

export interface Goat2ThreadInput {
  readonly threadId: string;
  readonly lines: ReadonlyArray<LogLine>;
  readonly streaming: Readonly<Record<string, string>>;
  /** Stream kind per streaming item; absent means assistant_text (text_append without streamKind). */
  readonly streamKinds?: Readonly<Record<string, ContentStreamKind>>;
  /** Tool items still running (HostFrame item_started via the host store, P3-R): drawn as v1 running items until their item.completed line. */
  readonly running?: Readonly<Record<string, TurnItem>>;
  /** Direct child card metadata for enriching `child.started` / `child.reported` rows and delegated-task wake notices. */
  readonly childCards?: ChildCardsById | undefined;
}

export interface Goat2RunSummary {
  readonly runId: string;
  readonly startedAt: string;
  readonly finishedAt: string | null;
  readonly outcome: string | null;
}

export interface ProjectedThread {
  readonly visibleTurnItems: ReadonlyArray<OrchestrationV2ProjectedTurnItem>;
  readonly runs: ReadonlyArray<Goat2RunSummary>;
  readonly activeRunId: string | null;
  readonly activeRunStartedAt: string | null;
  readonly undecodable: ReadonlyArray<{ readonly itemId: string; readonly message: string }>;
  /** Lane F (P5-W workspace preparation): failed runs whose preparation can be retried (v1 workspacePreparationRetryRunIds). */
  readonly retryablePreparationRunIds: ReadonlySet<string>;
  /** Resolved Computer Use approval receipts and Esc stop history lines indexed by attachmentId for chronological row rendering. */
  readonly computerUseHistoryByAttachmentId: ReadonlyMap<string, ComputerUseHistoryEntry>;
}

// v1 chatAttachment.ts:148-186 consumes metadata; blob is host-only.
function attachmentMetadata(attachments: readonly ChatAttachment[]) {
  return attachments.map(({ type, id, name, mimeType, sizeBytes }) => ({ type, id, name, mimeType, sizeBytes }));
}

type Encoded = EncodedTurnItem;

// v1 wire JSON (ISO date strings) -> v1 types, the same codec v1 uses for JSON payloads.
const decode = Schema.decodeUnknownExit(Schema.toCodecJson(OrchestrationV2ProjectedTurnItem));

function base(threadId: string, id: string, runId: string | null, at: string, status: string, ordinal: number) {
  return {
    id, threadId, runId, nodeId: null, providerThreadId: null, providerTurnId: null, nativeItemRef: null,
    parentItemId: null, ordinal, status, title: null, startedAt: at, completedAt: status === "completed" ? at : null,
    updatedAt: at,
  };
}

/** Whether an item gets a timeline row: known to this build and not a screen cell. */
function shownAsRow(item: TurnItem): item is TurnItemKnown {
  return isKnownTurnItem(item) && item.type !== "screen_cell";
}

function fromTurnItem(item: TurnItemKnown, lineRunId: string | null = null): Encoded {
  if (item.type === "user_message") return { ...item, attachments: attachmentMetadata(item.attachments), nodeId: null } as unknown as Encoded;
  // A workspace preparation failure (P5-W) is v1's failed error item with the preparation code (v1's server writes it
  // so; TimelineWorkEntryRow.tsx:270-345 draws its message, log and Retry): class unknown, retryable = canRetry.
  // The host files it under its own preparation run (no run.started / run.finished); an item without a runId takes the
  // line's, as v1's row reads failureItem.runId for Retry.
  if (item.type === "workspace_preparation") {
    const { error, canRetry, log, reason: _reason, ...rest } = item;
    return {
      ...rest, runId: item.runId ?? lineRunId, nodeId: null, type: "error", status: "failed",
      failure: { class: "unknown", code: ORCHESTRATION_V2_WORKSPACE_PREPARATION_FAILURE_CODE, message: error, retryable: canRetry, ...(log ? { log } : {}) },
    } as unknown as Encoded;
  }
  // A tool's output stays out of the log; its compact metadata (outputMeta: html-render page, ids, ...) is what v1's
  // wire carried as the item's output (v1 WireProjection compactDynamicToolOutput), so v1's readers take it there. The
  // item stays marked omitted, so the expanded inspector still reads the full output through get_turn_item.
  if (item.type === "dynamic_tool" && item.output == null && item.outputMeta !== undefined) {
    const { outputMeta, ...rest } = item;
    return { ...rest, output: outputMeta, nodeId: null } as unknown as Encoded;
  }
  // A finished subagent whose start equals its end has no known run time (one event carried both; e.g. an engine
  // without ItemStarted): give v1 a null start so its row shows the status alone, as GOAT 1 does for an unknown
  // start (threadExecution.ts subagent status label), never a made-up "1ms" / "1.0s" (owner 2026-12-01).
  if (item.type === "subagent" && item.status !== "running" && item.status !== "pending" && item.status !== "waiting" && item.startedAt != null
    && Date.parse(item.startedAt) >= Date.parse(item.completedAt ?? item.updatedAt)) {
    return { ...item, startedAt: null, nodeId: null } as unknown as Encoded;
  }
  // A provider switch's context handoff (G16, E2's ProviderSwitchService): v1's handoff item
  // (orchestrationV2.ts:1623-1641 @916b5ccc1b2) needs provider thread ids, which GOAT 2 does not keep (the switch clears
  // the engine ref). No web code reads them (V2LifecycleRow draws instances and models), so the "from" list stays empty
  // and the required "to" id is one fixed marker that can never pass for a real provider thread id. GOAT 2's
  // handoffStatus becomes v1's item status (pending runs, failed fails); the covered runs travel as the item title
  // ("handed off N turns", owner wording), since v1's decoder drops fields its schema does not list.
  if (item.type === "handoff") {
    const { handoffStatus, coveredRunOrdinals, ...rest } = item;
    const turns = coveredRunOrdinals ? coveredRunOrdinals.to - coveredRunOrdinals.from + 1 : 0;
    return {
      ...rest, nodeId: null, fromProviderThreadIds: [], toProviderThreadId: HANDOFF_NO_PROVIDER_THREAD,
      status: handoffStatus === "failed" ? "failed" : handoffStatus === "pending" ? "running" : rest.status,
      title: turns > 0 ? `handed off ${turns} turn${turns === 1 ? "" : "s"}` : null,
    } as unknown as Encoded;
  }
  if (item.type === "thread_created") {
    return {
      ...item,
      nodeId: null,
      targetProviderInstanceId: item.targetProviderInstanceId.trim() || "unknown",
      targetModel: item.targetModel.trim() || "default",
    } as unknown as Encoded;
  }
  return { ...item, nodeId: null } as unknown as Encoded;
}

/** The provider thread id a projected handoff carries: GOAT 2 keeps none, and this marker is never a real one. */
export const HANDOFF_NO_PROVIDER_THREAD = "goat2:provider-thread-not-kept";

/** The item under its timeline id (itemKeys.ts): a later run's reused id, its message id and its parent's, qualified. */
function keyed(enc: Encoded, owners: ItemIdOwners, runId: string | null, key: string): Encoded {
  if (key === enc.id) return enc;
  const e = { ...enc } as Record<string, unknown>;
  e["id"] = key;
  if (typeof e["messageId"] === "string") e["messageId"] = e["messageId"] === enc.id ? key : String(e["messageId"]) + key.slice(String(enc.id).length);
  if (typeof e["parentItemId"] === "string") e["parentItemId"] = owners.key(e["parentItemId"], runId);
  return e as unknown as Encoded;
}

/** Cached decoded projection entry for preserving item reference identity across prepends and appends. */
export interface CachedProjectedItem {
  readonly encoded: Encoded;
  readonly item: OrchestrationV2ProjectedTurnItem;
}

/** The log lines' part of a projection: computed once per new line, reused by every streamed delta. */
export interface ProjectedLines extends ProjectedThread {
  readonly nextOrdinal: number;
  /** Which run owns each item id (itemKeys.ts), for the live items drawn after the lines. */
  readonly itemOwners: ItemIdOwners;
  /** Previously decoded items keyed by sourceItemId so prepends/appends preserve object references. */
  readonly decodedById?: ReadonlyMap<string, CachedProjectedItem>;
}

export interface ProjectGoat2LinesOptions {
  /** Prior projection of the same thread, used to reuse unchanged decoded items by reference. */
  readonly previous?: ProjectedLines | null | undefined;
  /** Older local lines currently hidden by bottom-tail windowing, used to keep reused item keys stable across prepends. */
  readonly hiddenPrefixLines?: ReadonlyArray<LogLine> | undefined;
}

function encodedValuesEqual(a: unknown, b: unknown, depth = 0): boolean {
  if (Object.is(a, b)) return true;
  if (depth > 6 || a === null || b === null || typeof a !== "object" || typeof b !== "object") {
    return false;
  }
  if (Array.isArray(a) || Array.isArray(b)) {
    if (!Array.isArray(a) || !Array.isArray(b) || a.length !== b.length) return false;
    for (let i = 0; i < a.length; i++) {
      if (!encodedValuesEqual(a[i], b[i], depth + 1)) return false;
    }
    return true;
  }
  const recA = a as Record<string, unknown>;
  const recB = b as Record<string, unknown>;
  const keysA = Object.keys(recA);
  const keysB = Object.keys(recB);
  if (keysA.length !== keysB.length) return false;
  for (let i = 0; i < keysA.length; i++) {
    const k = keysA[i];
    if (k === undefined || !Object.prototype.hasOwnProperty.call(recB, k)) return false;
    if (!encodedValuesEqual(recA[k], recB[k], depth + 1)) return false;
  }
  return true;
}

function sameEncodedItem(a: Encoded, b: Encoded): boolean {
  if (a === b) return true;
  const recA = a as Record<string, unknown>;
  const recB = b as Record<string, unknown>;
  const keysA = Object.keys(recA);
  const keysB = Object.keys(recB);
  if (keysA.length !== keysB.length) return false;
  for (let i = 0; i < keysA.length; i++) {
    const k = keysA[i];
    // Synthetic ordinal shifts when earlier turns prepend; semantic identity is unchanged.
    if (k === undefined || k === "ordinal") continue;
    if (!Object.prototype.hasOwnProperty.call(recB, k)) return false;
    if (!encodedValuesEqual(recA[k], recB[k])) return false;
  }
  return true;
}

/** A whole thread: its lines, then the items still streaming. */
export function projectGoat2Thread(input: Goat2ThreadInput): ProjectedThread {
  return withStreaming(projectGoat2Lines(input.threadId, input.lines, input.childCards), input);
}

/**
 * The log lines only. Its items keep their identity while text streams, so v1's incremental timeline entries
 * (useIncrementalTimelineEntries) and timelineStreamingRows rebuild only the streaming row.
 */
export function projectGoat2Lines(
  threadId: string,
  lines: ReadonlyArray<LogLine>,
  childCards?: ChildCardsById,
  options?: ProjectGoat2LinesOptions,
): ProjectedLines {
  const input = { lines };
  const order: Encoded[] = [];
  const accepted = new Map<string, { text: string; at: string; from: string; childThreadId?: string | undefined; attachments?: readonly ChatAttachment[] | undefined }>();
  const shown = new Set<string>();
  // Engine echoes of a person's message (user_message items), by messageId, in case the echo comes first.
  const echoed = new Set<string>();
  // App-owned child subagent lifecycle rows (`child.started` / `child.reported`) and coalesced wake notifications.
  const childSubagentById = new Map<string, Encoded>();
  const childReportStatusById = new Map<string, string>();
  const coalescedNotices = new WeakMap<Encoded, CoalescedNotificationState>();
  // P5-W: the latest workspace preparation failure. v1 retries a preparation by cancelling its failure item
  // (PreparedRunRetry.ts) and hides a cancelled one (turnItemPresentation.ts:11-18, sessionTimelineVisibility.ts:6);
  // GOAT 2's log items never change, so a failure replaced by a newer one, a started run or a thread.changed whose
  // preparation is preparing / ready is shown as cancelled here, and only the latest failure offers Retry.
  let latestPreparation: { enc: Encoded; runId: string | null; canRetry: boolean } | null = null;
  const replacePreparation = () => {
    if (latestPreparation) (latestPreparation.enc as Record<string, unknown>).status = "cancelled";
    latestPreparation = null;
  };
  const runs = new Map<string, { runId: string; startedAt: string; finishedAt: string | null; outcome: string | null }>();
  let activeRunId: string | null = null;
  let activeRunStartedAt: string | null = null;
  let ordinal = 0;
  const owners = new ItemIdOwners();
  if (options?.hiddenPrefixLines) {
    for (const prefixLine of options.hiddenPrefixLines) {
      if (prefixLine.type === "item.completed" && shownAsRow(prefixLine.item)) {
        owners.claim(prefixLine.item.id, prefixLine.runId);
      }
    }
  }
  // One quiet line per ask (structure/70): "Asked: <summary> · waiting", then the answer; answering is the dock's.
  // Computer Use requests stay in the Composer Dock while open and emit single-line chronological receipts once resolved.
  const cuaHistory = createComputerUseHistoryTracker();
  const computerUseHistoryByAttachmentId = new Map<string, ComputerUseHistoryEntry>();
  const pushComputerUseHistory = (entry: ComputerUseHistoryEntry) => {
    const attachmentId = cuaHistoryEntryAttachmentId(entry.id);
    const title = cuaHistoryEntryTitle(entry);
    computerUseHistoryByAttachmentId.set(attachmentId, entry);
    order.push({
      ...base(threadId, entry.id, null, entry.at, "completed", ordinal++),
      type: "dynamic_tool",
      toolName: "goat.goat_call",
      title,
      input: { path: "html.render" },
      output: {
        htmlRender: {
          attachmentId,
          title,
          height: 80,
        },
      },
    } as Encoded);
  };
  const asks = new Map<string, { opened: RequestOpened; entry: Encoded }>();
  const ask = (r: RequestOpened, at: string) => {
    if (isComputerUseTimelineRequest(r)) return;
    if (asks.has(r.requestId)) return;
    const summary = r.summary.split("\n")[0] ?? "";
    const entry = { ...base(threadId, `ask:${r.requestId}`, r.runId, at, "completed", ordinal++), type: "system_notice", message: `Asked: ${summary} · waiting`, severity: "info" } as Encoded;
    asks.set(r.requestId, { opened: r, entry });
    place(entry);
  };

  const lastIndexOfRun = (runId: string) => {
    for (let i = order.length - 1; i >= 0; i--) if (order[i]!.runId === runId) return i;
    return -1;
  };
  const place = (entry: Encoded) => {
    const runId = entry.runId;
    const run = runId === null ? undefined : runs.get(runId);
    // Late item: its run already finished and later lines followed; keep it with its run.
    if (runId !== null && run?.finishedAt) {
      const at = lastIndexOfRun(runId);
      if (at >= 0 && at < order.length - 1) {
        order.splice(at + 1, 0, entry);
        return;
      }
    }
    order.push(entry);
  };
  const showInput = (inputId: string, runId: string, intent: "turn_start" | "steer") => {
    const a = accepted.get(inputId);
    if (!a || shown.has(inputId)) return;
    shown.add(inputId);
    if (echoed.has(inputId)) return; // the engine's own user_message item already shows it
    // A system input (engine continuation 'continuation:<key>', a wake after a late child result) is never a
    // person's message: owner rule, a quiet system line, which in v1 is a system_notice event row.
    if (a.from === "system") {
      order.push({ ...base(threadId, `input:${inputId}`, runId, a.at, "completed", ordinal++), type: "system_notice", message: a.text, severity: "info" });
      return;
    }
    if (a.from === "child") {
      const childThreadId = a.childThreadId;
      const reportedStatus = childThreadId ? childReportStatusById.get(childThreadId) : undefined;
      const wakeHeader = parseChildCompletionWakeHeader(a.text, childThreadId);
      // Only convert delegated-child completion wakes (preceded by child.reported or carrying the
      // host's child-completion wake header across a checkpoint) into quiet notifications; other
      // `from: "child"` inputs (origin.report, remote dispatch reports) keep their agent message text.
      if (reportedStatus !== undefined || wakeHeader !== null) {
        const childCard = childThreadId ? childCards?.[childThreadId] : undefined;
        const existingSubagentTitle =
          (childThreadId ? subagentItemTitle(childSubagentById.get(childThreadId)) : undefined) ??
          (wakeHeader?.title || undefined);
        appendOrCoalesceChildWakeNotification({
          order,
          coalescedNotices,
          threadId,
          runId,
          inputId,
          at: a.at,
          childThreadId,
          childCard,
          existingSubagentTitle,
          reportedStatus: reportedStatus ?? wakeHeader?.status,
          nextOrdinal: () => ordinal++,
        });
        return;
      }
    }
    order.push({
      ...base(threadId, `input:${inputId}`, runId, a.at, "completed", ordinal++),
      type: "user_message",
      createdBy: a.from === "child" ? "agent" : "user",
      creationSource: "web",
      messageId: inputId,
      inputIntent: intent,
      text: a.text,
      attachments: attachmentMetadata(a.attachments ?? []),
    });
  };

  for (const line of input.lines) {
    switch (line.type) {
      case "checkpoint":
        // Replay starts at the latest checkpoint (host ws subscribe; one is written after every run.finished), so
        // inputs accepted before it are known only from its fold: queued ones may start a later run, steered ones
        // are already in the active run.
        for (const q of [...line.fold.queuedInputs, ...(line.fold.steeredInputs ?? [])]) {
          if (!accepted.has(q.inputId)) {
            accepted.set(q.inputId, {
              text: q.text,
              at: line.at,
              from: q.source.kind,
              childThreadId: q.source.kind === "child" ? q.source.threadId : undefined,
              attachments: q.attachments,
            });
          }
        }
        cuaHistory.noteCheckpoint(line.fold.openRequests);
        for (const r of line.fold.openRequests) ask(r, line.at);
        if (line.fold.activeRunId !== null && !runs.has(line.fold.activeRunId)) {
          activeRunId = line.fold.activeRunId;
          activeRunStartedAt = line.at; // checkpoints are written at run ends; an active run here is a recovery case
          runs.set(activeRunId, { runId: activeRunId, startedAt: activeRunStartedAt, finishedAt: null, outcome: null });
          for (const q of line.fold.steeredInputs ?? []) showInput(q.inputId, activeRunId, "steer");
        }
        break;
      case "input.accepted":
        accepted.set(line.inputId, {
          text: line.text,
          at: line.at,
          from: line.from.kind,
          childThreadId: line.from.kind === "child" ? line.from.threadId : undefined,
          attachments: line.attachments,
        });
        break;
      case "input.changed":
        if (line.text !== undefined) {
          const a = accepted.get(line.inputId);
          if (a) a.text = line.text;
        }
        if (line.cancelled) accepted.delete(line.inputId);
        break;
      case "run.started":
        replacePreparation();
        activeRunId = line.runId;
        activeRunStartedAt = line.at;
        runs.set(line.runId, { runId: line.runId, startedAt: line.at, finishedAt: null, outcome: null });
        for (const id of line.inputIds) showInput(id, line.runId, "turn_start");
        break;
      case "input.delivered":
        // The engine took the input into run line.runId, as a steer or as the turn start.
        if (line.outcome === "accepted") showInput(line.inputId, line.runId, line.as === "steer" ? "steer" : "turn_start");
        break;
      case "run.finished": {
        // A run that did not complete gets v1's own end marker in that run, with the host's reason: v1 records an
        // interrupted turn as a run_interrupt_result item (drawn "Run interrupted" + message) and a failed one as an
        // error item, unless the engine already reported its error.
        const reason = line.reason?.trim();
        if (line.outcome === "interrupted" && isEscEmergencyStopReason(reason)) {
          // Render Esc emergency stop inline in exact chronological timeline order.
          const escEntry = cuaHistory.onRunFinished(line);
          if (escEntry) pushComputerUseHistory(escEntry);
        } else if (line.outcome === "interrupted" || line.outcome === "unknown") {
          place({ ...base(threadId, `run-end:${line.runId}`, line.runId, line.at, "completed", ordinal++), type: "run_interrupt_result",
            message: reason || (line.outcome === "unknown" ? "The run ended without a result." : "The run was stopped.") });
        } else if (line.outcome === "failed" && !order.some((e) => e.runId === line.runId && e["type"] === "error")) {
          place({ ...base(threadId, `run-end:${line.runId}`, line.runId, line.at, "failed", ordinal++), type: "error",
            failure: { class: "unknown", message: reason || "The run failed.", code: null, retryable: null } });
        }
        const run = runs.get(line.runId);
        if (run) { run.finishedAt = line.at; run.outcome = line.outcome; }
        if (activeRunId === line.runId) { activeRunId = null; activeRunStartedAt = null; }
        break;
      }
      case "item.completed": {
        const item = line.item;
        // No row of its own (G35, owner 2026-12-01): an item type this build does not know is skipped, as v1's decoder
        // skips unknown members (ForwardCompatibleUnionArray, orchestrationV2.ts:1698 @916b5ccc1b2); a screen cell has
        // no v1 member and shows on its goat_screen_run call (GOAT 1 drew no row for it).
        if (!shownAsRow(item)) break;
        // Inputs are shown from input.accepted / run.started; an engine echo of the same message is not a second row.
        if (isKnownTurnItem(item) && item.type === "user_message") {
          const acceptedInput = accepted.get(item.messageId);
          if (
            acceptedInput?.from === "child" &&
            ((acceptedInput.childThreadId !== undefined && childReportStatusById.has(acceptedInput.childThreadId)) ||
              parseChildCompletionWakeHeader(acceptedInput.text, acceptedInput.childThreadId) !== null)
          ) {
            break;
          }
          if (shown.has(item.messageId) && !echoed.has(item.messageId)) break;
          echoed.add(item.messageId);
        }
        if (isKnownTurnItem(item) && item.type === "workspace_preparation") {
          replacePreparation();
          const enc = keyed(fromTurnItem(item, line.runId), owners, line.runId, owners.claim(item.id, line.runId));
          latestPreparation = { enc, runId: enc.runId, canRetry: item.canRetry };
          place(enc);
          break;
        }
        place(keyed(fromTurnItem(item), owners, line.runId, owners.claim(item.id, line.runId)));
        break;
      }
      case "child.started": {
        const existing = childSubagentById.get(line.childThreadId);
        const { entry, isNew } = applyChildStartedSubagentItem({
          threadId,
          runId: activeRunId,
          childThreadId: line.childThreadId,
          task: line.task,
          at: line.at,
          ordinal: existing ? Number(existing["ordinal"] ?? 0) : ordinal++,
          existing,
          childCard: childCards?.[line.childThreadId],
        });
        childSubagentById.set(line.childThreadId, entry);
        if (isNew) place(entry);
        break;
      }
      case "child.reported": {
        childReportStatusById.set(line.childThreadId, line.status);
        const existing = childSubagentById.get(line.childThreadId);
        const { entry, isNew } = applyChildReportedSubagentItem({
          threadId,
          runId: activeRunId,
          childThreadId: line.childThreadId,
          status: line.status,
          summary: line.summary,
          at: line.at,
          ordinal: existing ? Number(existing["ordinal"] ?? 0) : ordinal++,
          existing,
          childCard: childCards?.[line.childThreadId],
        });
        childSubagentById.set(line.childThreadId, entry);
        if (isNew) place(entry);
        break;
      }
      case "request.opened":
        cuaHistory.noteOpened(line);
        ask(line, line.at);
        break;
      case "request.resolved": {
        const cuaEntry = cuaHistory.onResolved(line, activeRunId);
        if (cuaEntry) {
          pushComputerUseHistory(cuaEntry);
          break;
        }
        const a = asks.get(line.requestId);
        if (a) {
          const summary = a.opened.summary.split("\n")[0] ?? "";
          a.entry["message"] = `Asked: ${summary} · ${askAnswer(a.opened, line)}`;
          a.entry["updatedAt"] = line.at;
        }
        break;
      }
      case "thread.changed": {
        // A retry (preparing) or a ready workspace replaces the failure.
        const preparation = line.workspace?.preparation;
        if (preparation === "preparing" || preparation === "ready") replacePreparation();
        break;
      }
      default:
        break;
    }
  }
  const visibleTurnItems: OrchestrationV2ProjectedTurnItem[] = [];
  const undecodable: { itemId: string; message: string }[] = [];
  const decodedById = new Map<string, CachedProjectedItem>();
  decodeInto(
    threadId,
    order,
    0,
    visibleTurnItems,
    undecodable,
    options?.previous?.decodedById,
    decodedById,
  );
  // Only the latest preparation failure, when the host says it can be retried (v1 workspacePreparationRetryRunIds,
  // turnItemPresentation.ts:20-44, keyed by the failure's run).
  const retryablePreparationRunIds = new Set(latestPreparation?.canRetry && latestPreparation.runId ? [latestPreparation.runId] : []);
  return { visibleTurnItems, runs: [...runs.values()], activeRunId, activeRunStartedAt, undecodable, retryablePreparationRunIds, computerUseHistoryByAttachmentId, nextOrdinal: ordinal, itemOwners: owners, decodedById };
}

/** Streamed text for unfinished items, after the lines' items (decoded per delta; only these few items are new). */
export function withStreaming(projected: ProjectedLines, input: Pick<Goat2ThreadInput, "threadId" | "streaming" | "streamKinds" | "running">): ProjectedThread {
  const entries = Object.entries(input.streaming);
  // Running tool items first (v1 shows a running command as a turn item with status running), by their start ordinal.
  const running = Object.values(input.running ?? {}).sort((a, b) => a.ordinal - b.ordinal);
  if (entries.length === 0 && running.length === 0) return projected;
  const { threadId } = input;
  const { activeRunId, activeRunStartedAt } = projected;
  let ordinal = projected.nextOrdinal;
  const owners = projected.itemOwners;
  const order: Encoded[] = running.filter(shownAsRow).map((item) => ({ ...keyed(fromTurnItem(item), owners, item.runId, owners.key(item.id, item.runId)), ordinal: ordinal++ }));
  for (const [itemId, text] of entries) {
    const at = activeRunStartedAt ?? new Date(0).toISOString();
    // A live stream belongs to the live run (itemKeys.ts).
    const key = owners.key(itemId, activeRunId);
    const head = base(threadId, key, activeRunId, at, "running", ordinal++);
    switch (input.streamKinds?.[itemId] ?? "assistant_text") {
      case "assistant_text":
        // Same message id as the finished item (engines finish under the streamed item's id), so the row keeps its key.
        order.push({ ...head, type: "assistant_message", messageId: key, text, streaming: true });
        break;
      case "reasoning_text":
      case "reasoning_summary_text":
        order.push({ ...head, type: "reasoning", text, streaming: true });
        break;
      case "plan_text":
        order.push({ ...head, type: "proposed_plan", planId: `plan:${key}`, markdown: text, streaming: true });
        break;
      default:
        break; // command_output, file_change_output, unknown: see the header
    }
  }

  const visibleTurnItems = [...projected.visibleTurnItems];
  const undecodable = [...projected.undecodable];
  decodeInto(threadId, order, projected.visibleTurnItems.length + projected.undecodable.length, visibleTurnItems, undecodable);
  return { ...projected, visibleTurnItems, undecodable };
}

function decodeInto(
  threadId: string,
  order: ReadonlyArray<Encoded>,
  firstPosition: number,
  visibleTurnItems: OrchestrationV2ProjectedTurnItem[],
  undecodable: { itemId: string; message: string }[],
  previousById?: ReadonlyMap<string, CachedProjectedItem>,
  decodedOut?: Map<string, CachedProjectedItem>,
) {
  order.forEach((item, i) => {
    const cached = previousById?.get(item.id);
    if (cached && sameEncodedItem(cached.encoded, item)) {
      visibleTurnItems.push(cached.item);
      decodedOut?.set(item.id, cached);
      return;
    }
    const exit = decode({ position: firstPosition + i, visibility: "local", sourceThreadId: threadId, sourceItemId: item.id, item });
    if (exit._tag === "Success") {
      visibleTurnItems.push(exit.value);
      decodedOut?.set(item.id, { encoded: item, item: exit.value });
    } else {
      undecodable.push({ itemId: item.id, message: String(exit.cause) });
    }
  });
}
