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
import { workspacePreparationLog } from "@goat2/client/runtime/state/turnItemPresentation";
import type { ChatAttachment, QuotedMessage } from "@goat2/contracts-rs";
import { withQuote } from "../quote/quotedMessage.ts";
import { ItemIdOwners } from "./itemKeys.ts";
import type { FirstSeen } from "../host/firstSeen.ts";
import { ORCHESTRATION_V2_MAX_COMMAND_ACTIONS, ORCHESTRATION_V2_WORKSPACE_PREPARATION_FAILURE_CODE, type OrchestrationV2ProjectedTurnItem } from "@goat2/contracts";
import { isKnownTurnItem, type TurnItemKnown } from "@goat2/contracts-rs";
import { botInputNotice, botNoticeText, hasSenderNote } from "@goat2/client/bot-input-notice";
import { localizeAskAnswer } from "../i18n/askAnswerText.ts";
import { webT } from "../i18n/index.ts";
import type { ContentStreamKind, LineOf, LogLine, RequestOpened, TurnItem } from "../host/wire.ts";
import { askAnswer } from "../host/askAnswer.ts";
import { upgradeLegacyContextMessage } from "@goat2/shared/composerContextLegacy";
import { extractCapabilityContextForDisplay } from "../composer/composerCapabilityContext.ts";
import { userMessageIdForRequest } from "./outboxTimeline.tsx";
import { createBotNotifyDeduper, createBotResultWatermarks, type BotResultWatermarkSeed } from "../host/botNotifyDedup.ts";
import { couldBeSuppressedBotAssistantReplyPrefix, isBotWorkingNote, isSuppressedBotAssistantReply, sanitizeBotAssistantText } from "../bot-home/botReplySanitizer.ts";
import {
  createComputerUseHistoryTracker,
  cuaHistoryEntryAttachmentId,
  cuaHistoryEntryTitle,
  isComputerUseTimelineRequest,
  isEscEmergencyStopReason,
  type ComputerUseHistoryEntry,
} from "./cuaReceipts.ts";
import { classifyChildCompletionWake, parsePrWatchWake, projectThreadBranches, type ThreadBranchProjection } from "@goat2/client";
import {
  appendOrCoalesceChildWakeNotification,
  applyChildReportedSubagentItem,
  applyChildStartedSubagentItem,
  subagentItemTitle,
  type ChildCardsById,
  type CoalescedNotificationState,
  type EncodedTurnItem,
} from "./childSubagentRows.ts";
// The timeline draws and finds in the host's folded turns from Goat2ThreadInput.foldedTurns and foldPages (Perf-R6a).
export { hostFoldedTurnsByRunId, threadFindHistory } from "./messages-timeline/turnFolds.ts";
import { decodeInto, type DecodeCache } from "./projectThreadDecode.ts";
export { createDecodeCache, type DecodeCache } from "./projectThreadDecode.ts";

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
  /** When true (or auto-detected from bot thread metadata), projects `user.notified` lines as deduped assistant bubbles. */
  readonly isBotThread?: boolean | undefined;
  /** Bot threads: what the lines dropped by a thread_reset showed about delivered results (host/botNotifyDedup.ts). */
  readonly botResultSeed?: BotResultWatermarkSeed | undefined;
  /** When live rows and this client's steers first showed (host/firstSeen.ts): where each steer sits (steerOrder.ts). */
  readonly firstSeen?: FirstSeen | undefined;
  /** Settled turns the host's replay sent without their work (thread view foldedTurns, Perf-R6a). */
  readonly foldedTurns?: ReadonlyArray<{ readonly runId: string; readonly durationMs?: number | undefined }> | undefined;
  /** The pages loading those turns (thread view foldPages). */
  readonly foldPages?: Readonly<Record<string, { readonly reqId: string | null; readonly error?: string | undefined }>> | undefined;
  /** Loads one folded turn's work (HostClient.expandFoldedTurn); its fold row calls it when opened. */
  readonly onExpandFoldedTurn?: ((runId: string) => void) | undefined;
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
  /**
   * Requests still open in the scanned log. Each id is the request id, and `runId/itemId` when the request names an
   * item, because the engine item and the host request can use different ids.
   */
  readonly openRequestIds: ReadonlySet<string>;
  /**
   * Requests a person answered in the scanned log (`request.resolved` outcome `answered`), keyed like `openRequestIds`.
   * A question here keeps the message before it out of the work fold (#6296).
   */
  readonly answeredRequestIds: ReadonlySet<string>;
  /** Active-branch topology & sibling switcher metadata (EMPTY_BRANCH_PROJECTION on linear threads). */
  readonly branches: ThreadBranchProjection;
}

// v1 chatAttachment.ts:148-186 consumes metadata; blob is host-only.
function attachmentMetadata(attachments: readonly ChatAttachment[]) {
  return attachments.map(({ type, id, name, mimeType, sizeBytes }) => ({ type, id, name, mimeType, sizeBytes }));
}

type Encoded = EncodedTurnItem;

/** Outcomes that stay an answer in the bot chat when their request is not loaded. */
const TOLD_AS_ANSWER: ReadonlySet<string> = new Set(["answered", "decided", "accept", "acceptForSession", "acceptAlways"]);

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

function withExtractedCapabilityContext<T extends Record<string, unknown>>(item: T): T {
  const existingContext = item["context"] as
    | { readonly version?: number; readonly records?: ReadonlyArray<unknown> }
    | null
    | undefined;
  if (existingContext) return item;
  const text = typeof item["text"] === "string" ? item["text"] : "";
  const extracted = extractCapabilityContextForDisplay(text);
  const afterCapability = extracted ? extracted.text : text;
  const upgradedLegacy = upgradeLegacyContextMessage(afterCapability);
  const combined: unknown[] = [];
  if (extracted) combined.push(...extracted.records);
  if (upgradedLegacy.records.length > 0) combined.push(...upgradedLegacy.records);
  if (combined.length === 0) return item;
  return {
    ...item,
    text: upgradedLegacy.records.length > 0 ? upgradedLegacy.text : afterCapability,
    context: { version: 1, records: combined },
  };
}

/**
 * Who wrote an accepted input. The host logs an agent's thread.send as a system input written by an agent, so the author
 * it recorded wins over the source, and an input that names a sending thread is never the person's own.
 */
function inputAuthor(source: string, createdBy: string | undefined, senderThreadId: string | undefined): "agent" | "system" | "user" {
  if (source === "child" || createdBy === "agent" || senderThreadId) return "agent";
  return source === "system" || createdBy === "system" ? "system" : "user";
}

type UserMessageItem = Extract<TurnItemKnown, { type: "user_message" }>;

/**
 * An engine's echo of another agent's message, with the sender the host logged for that input. Where the input line is
 * before the replayed part, an engine-written echo that opens with GOAT's own sender note is still not the person's; it
 * then names no sender, since the note's thread id is only text.
 */
function withAgentSender(
  item: UserMessageItem,
  input: { readonly createdBy?: string | undefined; readonly senderThreadId?: string | undefined } | undefined,
): UserMessageItem {
  if (input?.createdBy === "agent") {
    if (item.createdBy === "agent" && (item.senderThreadId ?? undefined) === input.senderThreadId) return item;
    return { ...item, createdBy: "agent", ...(input.senderThreadId ? { senderThreadId: input.senderThreadId } : {}) };
  }
  if (item.createdBy === "agent" || input !== undefined) return item;
  if (item.senderThreadId || (item.creationSource === "provider" && hasSenderNote(item.text))) {
    return { ...item, createdBy: "agent" };
  }
  return item;
}

function fromTurnItem(item: TurnItemKnown, lineRunId: string | null = null, quote?: QuotedMessage): Encoded {
  if (item.type === "command_execution" && Array.isArray(item.commandActions)) {
    return { ...item, commandActions: commandActionsForV1(item.commandActions), nodeId: null } as unknown as Encoded;
  }
  if (item.type === "user_message") {
    return withExtractedCapabilityContext(withQuote({
      ...item,
      attachments: attachmentMetadata(item.attachments),
      nodeId: null,
    } as Record<string, unknown>, quote)) as unknown as Encoded;
  }
  if (item.type === "assistant_message" && Array.isArray(item.attachments) && item.attachments.length > 0) {
    return {
      ...item,
      attachments: attachmentMetadata(item.attachments),
      nodeId: null,
    } as unknown as Encoded;
  }
  // A workspace preparation failure (P5-W) is v1's failed error item with the preparation code (v1's server writes it
  // so; TimelineWorkEntryRow.tsx:270-345 draws its message, log and Retry): class unknown, retryable = canRetry.
  // The host files it under its own preparation run (no run.started / run.finished); an item without a runId takes the
  // line's, as v1's row reads failureItem.runId for Retry.
  if (item.type === "workspace_preparation") {
    const { error, canRetry, log: rawLog, reason: _reason, ...rest } = item;
    const log = workspacePreparationLog(rawLog);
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

/** A non-blank string trimmed and cut to max characters, else undefined. */
function boundedText(value: unknown, max: number): string | undefined {
  const text = typeof value === "string" ? value.trim().slice(0, max).trim() : "";
  return text.length > 0 ? text : undefined;
}

/**
 * A command's actions in the shape v1's contract decodes (orchestrationV2.ts OrchestrationV2CommandAction): non-blank
 * path (at most 4096 characters) and query (1024), at most ORCHESTRATION_V2_MAX_COMMAND_ACTIONS. Hosts before the
 * engine fix logged Codex's `"path": ""` as is, and one such action made the whole item undecodable. A blank field is
 * omitted and a read without a path dropped, as the mobile projection does (client-runtime threadProjectionItems.ts
 * sanitizeCmdActions).
 */
function commandActionsForV1(actions: ReadonlyArray<{ readonly type: string; readonly path?: string | null; readonly query?: string | null }>) {
  const out: Record<string, string>[] = [];
  for (const action of actions) {
    if (out.length >= ORCHESTRATION_V2_MAX_COMMAND_ACTIONS) break;
    const path = boundedText(action.path, 4_096);
    const query = boundedText(action.query, 1_024);
    if (action.type === "read") {
      if (path !== undefined) out.push({ type: "read", path });
    } else if (action.type === "list") {
      out.push(path === undefined ? { type: "list" } : { type: "list", path });
    } else if (action.type === "search") {
      out.push({ type: "search", ...(query === undefined ? {} : { query }), ...(path === undefined ? {} : { path }) });
    }
  }
  return out;
}

/** The item under its timeline id (itemKeys.ts): a later run's reused id, its message id and its parent's, qualified. */
function keyed(enc: Encoded, owners: ItemIdOwners, runId: string | null, key: string): Encoded {
  if (key === enc.id) return enc;
  const e = { ...enc } as Record<string, unknown>;
  e["id"] = key;
  if (typeof e["messageId"] === "string") e["hostMessageId"] ??= e["messageId"];
  if (typeof e["messageId"] === "string") e["messageId"] = e["messageId"] === enc.id ? key : String(e["messageId"]) + key.slice(String(enc.id).length);
  if (typeof e["parentItemId"] === "string") e["parentItemId"] = owners.key(e["parentItemId"], runId);
  return e as unknown as Encoded;
}

/** The log lines' part of a projection: computed once per new line, reused by every streamed delta. */
export interface ProjectedLines extends ProjectedThread {
  readonly nextOrdinal: number;
  /** Which run owns each item id (itemKeys.ts), for the live items drawn after the lines. */
  readonly itemOwners: ItemIdOwners;
  /** Whether this thread is a bot thread (for live placeholder prefix suppression in `withStreaming`). */
  readonly botThread?: boolean | undefined;
  /** Bot threads: runs whose result already reached the person; their live assistant text is turn-closing chatter. */
  readonly postResultRunIds?: ReadonlySet<string> | undefined;
}

export interface HistoryAddress {
  readonly sourceThreadId: string;
  readonly originalItemId: string;
  readonly originalRunId: string | null;
}

export const qualifyHistoryId = (threadId: string, id: string): string => JSON.stringify([threadId, id]);
export const qualifyHistoryItemId = (threadId: string, id: string, runId: string | null): string => JSON.stringify([threadId, id, runId]);
export const qualifyHistoryMessageId = (threadId: string, id: string, runId: string | null): string => JSON.stringify([threadId, "message", id, runId]);

/** Project sources independently: sequence numbers and fold state are local to each log. */
export function composeGoat2History(sources: ReadonlyArray<Pick<Goat2ThreadInput, "threadId" | "lines"> & Partial<Pick<Goat2ThreadInput, "running" | "streaming">> & { readonly contextLines?: ReadonlyArray<LogLine>; readonly projected?: ProjectedThread; readonly inherited?: boolean }>): {
  visibleTurnItems: OrchestrationV2ProjectedTurnItem[];
  addresses: Map<string, HistoryAddress>;
  runs: Map<string, { sourceThreadId: string; originalRunId: string }>;
  decorationKeys: Map<string, string>;
  /** Every source's answered request ids (#6296). Items keep their own request id, so a question inherited by a fork matches. */
  answeredRequestIds: Set<string>;
} {
  const visibleTurnItems: OrchestrationV2ProjectedTurnItem[] = [];
  const addresses = new Map<string, HistoryAddress>();
  const runs = new Map<string, { sourceThreadId: string; originalRunId: string }>();
  const decorationKeys = new Map<string, string>();
  const answeredRequestIds = new Set<string>();
  for (const source of sources) {
    const bySeq = new Map<number, LogLine>();
    for (const line of source.contextLines ?? []) bySeq.set(line.seq, line);
    for (const line of source.lines) bySeq.set(line.seq, line);
    const lines = [...bySeq.values()].sort((a, b) => a.seq - b.seq);
    const projected = source.projected ?? projectGoat2Lines(source.threadId, lines);
    const qualify = (id: string) => qualifyHistoryId(source.threadId, id);
    // A request id stays as the item's own; a `runId/itemId` key takes the qualified run and item the composed item has.
    for (const id of projected.answeredRequestIds) {
      answeredRequestIds.add(id);
      const slash = id.indexOf("/");
      if (slash > 0) {
        const runId = id.slice(0, slash);
        answeredRequestIds.add(`${qualify(runId)}/${qualifyHistoryItemId(source.threadId, id.slice(slash + 1), runId)}`);
      }
    }
    const owners = new ItemIdOwners();
    const originalItems = new Map<string, { itemId: string; runId: string | null; messageId?: string }>();
    for (const line of lines) {
      if (line.type === "item.completed") originalItems.set(owners.claim(line.item.id, line.runId), { itemId: line.item.id, runId: line.runId, ...("messageId" in line.item && typeof line.item.messageId === "string" ? { messageId: line.item.messageId } : {}) });
    }
    for (const item of Object.values(source.running ?? {})) originalItems.set(owners.key(item.id, item.runId), { itemId: item.id, runId: item.runId, ...("messageId" in item && typeof item.messageId === "string" ? { messageId: item.messageId } : {}) });
    for (const id of Object.keys(source.streaming ?? {})) originalItems.set(owners.key(id, projected.activeRunId), { itemId: id, runId: projected.activeRunId, messageId: id });
    for (const row of projected.visibleTurnItems) {
      const original: { itemId: string; runId: string | null; messageId?: string } = originalItems.get(row.sourceItemId) ?? { itemId: row.sourceItemId, runId: row.item.runId };
      const id = qualifyHistoryItemId(source.threadId, original.itemId, original.runId);
      addresses.set(id, { sourceThreadId: source.threadId, originalItemId: original.itemId, originalRunId: original.runId ?? row.item.runId });
      decorationKeys.set(qualify(row.sourceItemId), id);
      const item = row.item;
      if (item.runId !== null) runs.set(qualify(item.runId), { sourceThreadId: source.threadId, originalRunId: item.runId });
      const parent = item.parentItemId === null ? null : originalItems.get(item.parentItemId) ?? { itemId: item.parentItemId, runId: item.runId };
      const qualified = {
        ...item,
        id,
        runId: item.runId === null ? null : qualify(item.runId),
        parentItemId: parent === null ? null : qualifyHistoryItemId(source.threadId, parent.itemId, parent.runId),
        ...( "messageId" in item ? { messageId: qualifyHistoryMessageId(source.threadId, original.messageId ?? item.messageId, item.runId), hostMessageId: item.hostMessageId ?? original.messageId ?? item.messageId } : {}),
      };
      visibleTurnItems.push({ ...row, position: visibleTurnItems.length, visibility: source.inherited ? "inherited" : row.visibility, sourceItemId: id, item: qualified } as OrchestrationV2ProjectedTurnItem);
    }
  }
  return { visibleTurnItems, addresses, runs, decorationKeys, answeredRequestIds };
}

/**
 * The log lines only. Its items keep their identity while text streams, so v1's incremental timeline entries
 * (useIncrementalTimelineEntries) and timelineStreamingRows rebuild only the streaming row.
 */
export function projectGoat2Lines(
  threadId: string,
  lines: ReadonlyArray<LogLine>,
  childCards?: ChildCardsById,
  decodeCache?: DecodeCache,
  isBotThread?: boolean,
  botResultSeed?: BotResultWatermarkSeed,
): ProjectedLines {
  const branches = projectThreadBranches(lines);
  const visibleSeqs = branches.visibleLineSeqs;
  const input = { lines };
  const order: Encoded[] = [];
  const accepted = new Map<
    string,
    {
      text: string;
      at: string;
      from: string;
      clientRequestId?: string | undefined;
      createdBy?: string | undefined;
      senderThreadId?: string | undefined;
      creationSource?: string | undefined;
      childThreadId?: string | undefined;
      attachments?: readonly ChatAttachment[] | undefined;
      quotedMessage?: QuotedMessage | undefined;
    }
  >();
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
  const inferredRunIds = new Set<string>();
  let activeRunId: string | null = null;
  let activeRunStartedAt: string | null = null;
  let replayCheckpointAt: string | null = null;
  const itemRunsBeforeCheckpoint = new Set<string>();
  let ordinal = 0;
  const owners = new ItemIdOwners();
  let botThread = isBotThread ?? false;
  const notifyDeduper = createBotNotifyDeduper();
  const resultWatermarks = createBotResultWatermarks(botResultSeed);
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
  // One quiet line per ask (structure/70): waiting, then the resolution; answering is the dock's.
  // Secret requests never surface answer payloads or free text into the timeline.
  const formatAskNotice = (r: RequestOpened, resolved?: LineOf<"request.resolved">): string => {
    const firstLine = (r.summary.split("\n")[0] ?? "").trim();
    if (r.kind === "secret") {
      const label = (r.secret?.label?.trim() || firstLine || webT("timeline.secretDefaultLabel")).trim();
      if (!resolved) {
        return webT("timeline.secretRequested", { label, status: webT("timeline.status.waiting") });
      }
      let status = webT("timeline.status.closed");
      if (resolved.outcome === "saved" || resolved.outcome === "accept") status = webT("timeline.status.saved");
      else if (resolved.outcome === "decline") status = webT("timeline.status.declined");
      else if (resolved.outcome === "cancel") status = webT("timeline.status.cancelled");
      else if (resolved.outcome === "expired") status = webT("timeline.status.expired");
      else if (resolved.outcome === "withdrawn") status = webT("timeline.status.withdrawn");
      return webT("timeline.secretRequested", { label, status });
    }
    if (r.kind === "handoff") {
      const title = (r.handoff?.title?.trim() || firstLine || webT("timeline.handoffDefaultTitle")).trim();
      if (!resolved) {
        return webT("timeline.handoffRequested", { title, status: webT("timeline.status.waiting") });
      }
      let status = webT("timeline.status.closed");
      if (resolved.outcome === "accept" || resolved.outcome === "answered" || resolved.outcome === "completed") {
        status = webT("timeline.status.completed");
      } else if (resolved.outcome === "decline") status = webT("timeline.status.declined");
      else if (resolved.outcome === "cancel") status = webT("timeline.status.cancelled");
      else if (resolved.outcome === "expired") status = webT("timeline.status.expired");
      else if (resolved.outcome === "withdrawn") status = webT("timeline.status.withdrawn");
      return webT("timeline.handoffRequested", { title, status });
    }
    const question = r.summary.split("\n")[0] ?? "";
    const approval = r.kind === "approval";
    if (!resolved) return webT(approval ? "ux.runtime.approvalWaiting" : "ux.runtime.askWaiting", { question });
    return webT(approval ? "ux.runtime.approvalResolved" : "ux.runtime.askResolved", { question, answer: localizeAskAnswer(askAnswer(r, resolved)) });
  };
  const asks = new Map<string, { opened: RequestOpened; entry: Encoded; endedUnanswered?: boolean }>();
  // How requests ended whose request.opened is not loaded.
  const endedUnloaded = new Map<string, string>();
  // Same open set as deriveThread: a checkpoint adds its fold, request.opened adds, request.resolved removes.
  // A later checkpoint does not clear the set. Fold-only resend requests have no line here and are omitted.
  const openByRequestId = new Map<string, { itemId: string | null; runId: string | null }>();
  const noteOpen = (requestId: string, itemId: string | null, runId: string | null) => {
    const previous = openByRequestId.get(requestId);
    openByRequestId.set(requestId, {
      itemId: itemId ?? previous?.itemId ?? null,
      runId: runId ?? previous?.runId ?? null,
    });
  };
  const noteClosed = (requestId: string) => {
    openByRequestId.delete(requestId);
  };
  // A host request item carries no answer, so the answer is known from its request.resolved line alone.
  const answeredRequestIds = new Set<string>();
  const noteAnswered = (requestId: string) => {
    answeredRequestIds.add(requestId);
    const open = openByRequestId.get(requestId);
    if (open !== undefined && open.itemId !== null) answeredRequestIds.add(`${open.runId ?? ""}/${open.itemId}`);
  };
  const ask = (r: RequestOpened, at: string) => {
    if (isComputerUseTimelineRequest(r)) return;
    if (asks.has(r.requestId)) return;
    const entry = { ...base(threadId, `ask:${r.requestId}`, r.runId, at, "completed", ordinal++), type: "system_notice", message: formatAskNotice(r), severity: "info" } as Encoded;
    asks.set(r.requestId, { opened: r, entry });
    place(entry);
  };

  const lastIndexOfRun = (runId: string) => {
    for (let i = order.length - 1; i >= 0; i--) {
      const entry = order[i];
      if (entry !== undefined && entry.runId === runId) return i;
    }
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
  // An engine may echo the accepted input before run.started, or on its own after a checkpoint.
  const showBotNotice = (
    inputId: string, runId: string | null, at: string, input: Parameters<typeof botInputNotice>[0],
    clientRequestId?: string,
  ) => {
    let notice = botInputNotice(input);
    if (!notice) return false;
    const requestId = clientRequestId?.startsWith("answer:") ? clientRequestId.slice("answer:".length) : null;
    // The bot is told a declined question as an answer. Without the question no line says how it ended, so this one does.
    // The host writes how it ended just before. When that is not loaded either, only its own word for it is left.
    if (notice.kind === "answer" && requestId !== null && !asks.has(requestId)) {
      const outcome = endedUnloaded.get(requestId);
      if (outcome === undefined ? notice.summary === "decline" : !TOLD_AS_ANSWER.has(outcome)) notice = { kind: "closed" };
    }
    if (notice.kind === "hidden") return true;
    // Another thread's own words keep their sender: the row shows who wrote them (CrossThreadRow.tsx), and the bot chat
    // keeps only the ones from another bot (botChatRows.ts).
    if (notice.kind === "update" && input.senderThreadId != null) return false;
    const message = botNoticeText(notice, {
      answered: webT("botChat.answered"),
      update: webT("botChat.threadUpdate"),
      closed: webT("botChat.questionClosed"),
    });
    const prior = notice.kind !== "update" && requestId !== null ? asks.get(requestId) : undefined;
    // A question that ended without an answer says how already. What the bot is told says less, or calls it an answer.
    if (prior?.endedUnanswered) return true;
    if (prior) {
      prior.entry["message"] = message;
      prior.entry["updatedAt"] = at;
    } else {
      // The bot chat keeps what became of a question by this name (botChatRows.ts).
      const noticeId = notice.kind !== "update" ? `decision-answer:${inputId}` : `input:${inputId}`;
      place({ ...base(threadId, noticeId, runId, at, "completed", ordinal++), type: "system_notice", message, severity: "info" } as Encoded);
    }
    return true;
  };
  const showInput = (inputId: string, runId: string, intent: "turn_start" | "steer") => {
    const a = accepted.get(inputId);
    if (!a || shown.has(inputId)) return;
    shown.add(inputId);
    if (echoed.has(inputId)) return; // the engine's own user_message item already shows it
    if (botThread && a.from !== "child" && showBotNotice(inputId, runId, a.at, a, a.clientRequestId)) return;
    // A system input (engine continuation 'continuation:<key>', a wake after a late child result) is never a
    // person's message: owner rule, a quiet system line, which in v1 is a system_notice event row.
    // A pull request watch update (goat2-host-core core/pr_watch.rs) is a system input too, but it shows as the same
    // folded event row as its engine echo (PrWatchEventRow), so it reads the same whether the engine echoed it or not.
    if (a.createdBy !== "agent" && a.from === "system" && parsePrWatchWake(a.text) === null) {
      order.push({ ...base(threadId, `input:${inputId}`, runId, a.at, "completed", ordinal++), type: "system_notice", message: a.text, severity: "info" });
      return;
    }
    if (a.from === "child") {
      const childThreadId = a.childThreadId;
      const reportedStatus = childThreadId ? childReportStatusById.get(childThreadId) : undefined;
      const wake = classifyChildCompletionWake({
        fromKind: a.from,
        text: a.text,
        childThreadId,
        reportedStatus,
      });
      // Only convert delegated-child completion wakes (preceded by child.reported or carrying the
      // host's child-completion wake header across a checkpoint) into quiet notifications; other
      // `from: "child"` inputs (origin.report, remote dispatch reports) keep their agent message text.
      if (wake.isWake) {
        const childCard = childThreadId ? childCards?.[childThreadId] : undefined;
        const existingSubagentTitle =
          (childThreadId ? subagentItemTitle(childSubagentById.get(childThreadId)) : undefined) ??
          (wake.header?.title || undefined);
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
          reportedStatus: wake.reportedStatus,
          nextOrdinal: () => ordinal++,
        });
        return;
      }
    }
    if (botThread && a.from === "child" && showBotNotice(inputId, runId, a.at, a)) return;
    order.push(
      withExtractedCapabilityContext(withQuote({
        ...base(threadId, `input:${inputId}`, runId, a.at, "completed", ordinal++),
        type: "user_message",
        // Another agent's message is never drawn as the person's own, also before (or without) the engine's echo.
        createdBy: a.createdBy ?? "user",
        creationSource: a.from !== "child" && a.createdBy === "agent" ? a.creationSource ?? "mcp" : "web",
        ...(a.senderThreadId ? { senderThreadId: a.senderThreadId } : {}),
        messageId: a.clientRequestId ? userMessageIdForRequest(a.clientRequestId) : inputId,
        hostMessageId: inputId,
        inputIntent: intent,
        text: a.text,
        attachments: attachmentMetadata(a.attachments ?? []),
      }, a.quotedMessage)) as unknown as Encoded,
    );
  };

  for (const line of input.lines) {
    if (visibleSeqs !== null && !visibleSeqs.has(line.seq)) continue;
    resultWatermarks.observe(line);
    switch (line.type) {
      case "thread.created":
        if (isBotThread === undefined && line.kind === "bot") botThread = true;
        break;
      case "checkpoint":
        if (isBotThread === undefined && line.card.kind === "bot") botThread = true;
        replayCheckpointAt = line.at;
        for (const runId of itemRunsBeforeCheckpoint) {
          if (runId !== line.fold.activeRunId && !runs.has(runId)) {
            runs.set(runId, { runId, startedAt: line.at, finishedAt: line.at, outcome: null });
            inferredRunIds.add(runId);
          }
        }
        // Replay starts at the latest checkpoint (host ws subscribe; one is written after every run.finished), so
        // inputs accepted before it are known only from its fold: queued ones may start a later run, steered ones
        // are already in the active run.
        for (const q of [...line.fold.queuedInputs, ...(line.fold.steeredInputs ?? [])]) {
          if (!accepted.has(q.inputId)) {
            accepted.set(q.inputId, {
              text: q.text,
              at: line.at,
              from: q.source.kind,
              createdBy: inputAuthor(q.source.kind, q.createdBy, q.senderThreadId),
              senderThreadId: q.senderThreadId,
              creationSource: q.creationSource,
              childThreadId: q.source.kind === "child" ? q.source.threadId : undefined,
              attachments: q.attachments,
              quotedMessage: q.quotedMessage,
            });
          }
        }
        cuaHistory.noteCheckpoint(line.fold.openRequests);
        for (const r of line.fold.openRequests) {
          noteOpen(r.requestId, r.itemId, r.runId);
          ask(r, line.at);
        }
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
          createdBy: inputAuthor(line.from.kind, line.createdBy, line.senderThreadId),
          senderThreadId: line.senderThreadId,
          creationSource: line.creationSource,
          clientRequestId: line.clientRequestId || undefined,
          childThreadId: line.from.kind === "child" ? line.from.threadId : undefined,
          attachments: line.attachments,
          quotedMessage: line.quotedMessage,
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
        inferredRunIds.delete(line.runId);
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
        inferredRunIds.delete(line.runId);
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
        else runs.set(line.runId, { runId: line.runId, startedAt: line.at, finishedAt: line.at, outcome: line.outcome });
        if (activeRunId === line.runId) { activeRunId = null; activeRunStartedAt = null; }
        break;
      }
      case "item.completed": {
        const item = line.item;
        if (line.runId) itemRunsBeforeCheckpoint.add(line.runId);
        // A checkpoint records the one active run. An older run's late items may follow it
        // without either lifecycle event in the replay window; that run was already settled.
        if (replayCheckpointAt !== null && line.runId && line.runId !== activeRunId && !runs.has(line.runId)) {
          runs.set(line.runId, { runId: line.runId, startedAt: replayCheckpointAt, finishedAt: replayCheckpointAt, outcome: null });
          inferredRunIds.add(line.runId);
        }
        // No row of its own (G35, owner 2026-12-01): an item type this build does not know is skipped, as v1's decoder
        // skips unknown members (ForwardCompatibleUnionArray, orchestrationV2.ts:1698 @916b5ccc1b2); a screen cell has
        // no v1 member and shows on its goat_screen_run call (GOAT 1 drew no row for it).
        if (!shownAsRow(item)) break;
        // Inputs are shown from input.accepted / run.started; an engine echo of the same message is not a second row.
        if (isKnownTurnItem(item) && item.type === "user_message") {
          const acceptedInput = accepted.get(item.messageId);
          if (
            acceptedInput &&
            classifyChildCompletionWake({
              fromKind: acceptedInput.from,
              text: acceptedInput.text,
              childThreadId: acceptedInput.childThreadId,
              reportedStatus:
                acceptedInput.childThreadId !== undefined
                  ? childReportStatusById.get(acceptedInput.childThreadId)
                  : undefined,
            }).isWake
          ) {
            break;
          }
          if (shown.has(item.messageId) && !echoed.has(item.messageId)) break;
          echoed.add(item.messageId);
          if (botThread && showBotNotice(item.messageId, line.runId, line.at, acceptedInput ?? item, acceptedInput?.clientRequestId)) break;
          // The echo of GOAT's own input (a pull request watch update) stays GOAT's, as the input row would be.
          const echo = acceptedInput?.createdBy !== "agent" && acceptedInput?.from === "system"
            ? { ...item, createdBy: "system" as const } : withAgentSender(item, acceptedInput);
          if (acceptedInput?.from === "system" && !acceptedInput.clientRequestId) {
            place(keyed(fromTurnItem(echo, null, acceptedInput?.quotedMessage), owners, line.runId, owners.claim(item.id, line.runId)));
            break;
          }
          if (acceptedInput?.clientRequestId) {
            const rewritten = { ...echo, hostMessageId: item.messageId, messageId: userMessageIdForRequest(acceptedInput.clientRequestId) };
            place(keyed(fromTurnItem(rewritten, null, acceptedInput.quotedMessage), owners, line.runId, owners.claim(item.id, line.runId)));
            break;
          }
          if (echo !== item) {
            place(keyed(fromTurnItem(echo, null, acceptedInput?.quotedMessage), owners, line.runId, owners.claim(item.id, line.runId)));
            break;
          }
        }
        if (isKnownTurnItem(item) && item.type === "workspace_preparation") {
          replacePreparation();
          const enc = keyed(fromTurnItem(item, line.runId), owners, line.runId, owners.claim(item.id, line.runId));
          latestPreparation = { enc, runId: enc.runId, canRetry: item.canRetry };
          place(enc);
          break;
        }
        if (isKnownTurnItem(item) && item.type === "assistant_message" && botThread) {
          // After the run's delivered result: the model closing its turn, never a bubble (botNotifyDedup.ts).
          if (resultWatermarks.hides(line.runId) || isBotWorkingNote(item)) break;
          // A whole-reply placeholder ("NO_REPLY", "No response.", or NO_REPLY + leaked prompt XML) says nothing for the person: no bubble.
          if (!item.streaming && isSuppressedBotAssistantReply(item.text)) break;
          const sanitizedText = sanitizeBotAssistantText(item.text, item.streaming);
          if (!item.streaming && !notifyDeduper.acceptAssistantMessage(line.runId, sanitizedText)) break;
          const sanitizedItem = sanitizedText === item.text ? item : { ...item, text: sanitizedText };
          place(keyed(fromTurnItem(sanitizedItem), owners, line.runId, owners.claim(item.id, line.runId)));
          break;
        }
        place(keyed(fromTurnItem(item), owners, line.runId, owners.claim(item.id, line.runId)));
        break;
      }
      case "user.notified": {
        // goat2_p7_host_events S2/S3: the host's own notices on a bot thread (a stalled worker from the watchdog, a
        // routine firing missed while GOAT was off) are quiet system lines, never the bot's reply.
        if (botThread && line.kind === "notice" && (line.source === "watchdog" || line.source === "routine")) {
          place({ ...base(threadId, `notify:${line.seq}`, line.runId, line.at, "completed", ordinal++), type: "system_notice", message: line.text, severity: "info" } as Encoded);
          break;
        }
        // The host's word about the thread itself (a move to another machine that was not confirmed).
        if (!botThread && line.kind === "notice" && line.source === "fixed") {
          place({ ...base(threadId, `notify:${line.seq}`, line.runId, line.at, "completed", ordinal++), type: "system_notice", message: line.text, severity: "warning" } as Encoded);
          break;
        }
        if (!botThread || ((line.kind === "result" || line.kind === "ack") && isSuppressedBotAssistantReply(line.text))) break;
        const sanitizedText = sanitizeBotAssistantText(line.text);
        if (!sanitizedText.trim()) break;
        if (!notifyDeduper.acceptUserNotified(line.runId, line.kind, sanitizedText)) break;
        const id = `notify:${line.seq}`;
        place({
          ...base(threadId, id, line.runId, line.at, "completed", ordinal++),
          type: "assistant_message",
          messageId: id,
          text: sanitizedText,
          streaming: false,
          // Person-facing `user.notified` bubbles are explicit replies, never folded into v1's turn-fold.
          phase: "final_answer",
        } as Encoded);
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
      case "session.cleared": {
        const reason = line.reason === "bot_session_reset" ? "bot_session_reset" : "user_clear";
        const id = `session_cleared:${reason}:${line.seq}`;
        place({
          ...base(threadId, id, null, line.at, "completed", ordinal++),
          type: "system_notice",
          message: reason === "bot_session_reset" ? "Bot session reset" : "Context cleared",
          severity: "info",
        } as Encoded);
        break;
      }
      case "request.opened":
        noteOpen(line.requestId, line.itemId, line.runId);
        cuaHistory.noteOpened(line);
        ask(line, line.at);
        break;
      case "request.resolved": {
        if (line.outcome === "answered") noteAnswered(line.requestId);
        noteClosed(line.requestId);
        const cuaEntry = cuaHistory.onResolved(line, activeRunId);
        if (cuaEntry) {
          pushComputerUseHistory(cuaEntry);
          break;
        }
        const a = asks.get(line.requestId);
        if (a) {
          a.entry["message"] = formatAskNotice(a.opened, line);
          a.endedUnanswered = line.outcome !== "answered" && line.outcome !== "decided";
          a.entry["updatedAt"] = line.at;
        } else {
          endedUnloaded.set(line.requestId, line.outcome);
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
  decodeInto(threadId, order, 0, visibleTurnItems, undecodable, decodeCache);
  // Items no longer projected (trimmed, a reset, a row that failed to decode this time) leave the cache.
  if (decodeCache && decodeCache.size > 0) {
    const kept = new Set(order.map((item) => item.id));
    let present = 0;
    for (const key of kept) if (decodeCache.has(key)) present++;
    if (decodeCache.size > present) for (const key of decodeCache.keys()) if (!kept.has(key)) decodeCache.delete(key);
  }
  // Only the latest preparation failure, when the host says it can be retried (v1 workspacePreparationRetryRunIds,
  // turnItemPresentation.ts:20-44, keyed by the failure's run).
  const retryablePreparationRunIds = new Set(latestPreparation?.canRetry && latestPreparation.runId ? [latestPreparation.runId] : []);
  // Late items can discover an older run after the active run. Keep inferred runs before runs
  // with lifecycle events so consumers do not mistake the late item for the latest run.
  const orderedRuns = [...runs.values()].sort((a, b) => Number(inferredRunIds.has(b.runId)) - Number(inferredRunIds.has(a.runId)));
  const answeredRuns = botThread ? resultWatermarks.hiddenRunIds() : undefined;
  const postResultRunIds = answeredRuns && answeredRuns.size > 0 ? answeredRuns : undefined;
  const openRequestIds = new Set<string>();
  for (const [requestId, open] of openByRequestId) {
    openRequestIds.add(requestId);
    if (open.itemId !== null) openRequestIds.add(`${open.runId ?? ""}/${open.itemId}`);
  }
  return { visibleTurnItems, runs: orderedRuns, activeRunId, activeRunStartedAt, undecodable, retryablePreparationRunIds, computerUseHistoryByAttachmentId, openRequestIds, answeredRequestIds, branches, nextOrdinal: ordinal, itemOwners: owners, botThread, postResultRunIds };
}

/** Streamed text for unfinished items, after the lines' items (decoded per delta; only these few items are new). */
export function withStreaming(projected: ProjectedLines, input: Pick<Goat2ThreadInput, "threadId" | "streaming" | "streamKinds" | "running">): ProjectedThread {
  const entries = Object.entries(input.streaming);
  // Running tool items first (v1 shows a running command as a turn item with status running), by their start ordinal.
  const running = Object.values(input.running ?? {}).sort((a, b) => a.ordinal - b.ordinal);
  if (entries.length === 0 && running.length === 0) return projected;
  const { threadId } = input;
  const { activeRunId, activeRunStartedAt } = projected;
  // Bot threads: the live run already delivered its result, so its assistant text is turn-closing chatter.
  const hidesLiveText = activeRunId !== null && projected.postResultRunIds?.has(activeRunId) === true;
  const isBotNote = (item: { phase?: string | null | undefined }) => projected.botThread === true && isBotWorkingNote(item);
  const hidesLivePlaceholder = (text: string) => projected.botThread === true && couldBeSuppressedBotAssistantReplyPrefix(text);
  let ordinal = projected.nextOrdinal;
  const owners = projected.itemOwners;
  const order: Encoded[] = running
    .filter(shownAsRow)
    .filter((item) => !(item.type === "assistant_message" && item.runId !== null && projected.postResultRunIds?.has(item.runId) === true))
    .filter((item) => !(item.type === "assistant_message" && (isBotNote(item) || hidesLivePlaceholder(input.streaming[item.id] ?? item.text))))
    .map((item) => {
      const normalized =
        projected.botThread === true && item.type === "assistant_message"
          ? { ...item, text: sanitizeBotAssistantText(item.text, true) }
          : item;
      return { ...keyed(fromTurnItem(normalized), owners, item.runId, owners.key(item.id, item.runId)), ordinal: ordinal++ };
    });
  for (const [itemId, text] of entries) {
    const kind = input.streamKinds?.[itemId] ?? "assistant_text";
    if (kind === "assistant_text" && (hidesLiveText || hidesLivePlaceholder(text))) continue;
    const at = activeRunStartedAt ?? new Date(0).toISOString();
    // A live stream belongs to the live run (itemKeys.ts).
    const key = owners.key(itemId, activeRunId);
    const head = base(threadId, key, activeRunId, at, "running", ordinal++);
    switch (kind) {
      case "assistant_text": {
        const displayText = projected.botThread === true ? sanitizeBotAssistantText(text, true) : text;
        // Same message id as the finished item (engines finish under the streamed item's id), so the row keeps its key.
        order.push({ ...head, type: "assistant_message", messageId: key, text: displayText, streaming: true });
        break;
      }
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
