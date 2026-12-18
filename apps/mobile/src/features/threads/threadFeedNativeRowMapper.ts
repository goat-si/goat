/**
 * Pure translation from the thread screen's presented rows (`ThreadFeedRow`) to the native feed's rows, and the
 * row batches that move the native feed from what it holds to what the screen shows now.
 *
 * Streaming: a lane whose new value extends the held one becomes one `appendText` (the native cell updates in
 * place); anything else is `replaceText`. Rows the native feed cannot draw with the RN feed's actions yet make
 * `nativeThreadFeedBlocker` name a reason, and the screen keeps the RN feed.
 */
import type {
  AssistantRow,
  DiffRow,
  FeedRow,
  MessageAction,
  ReasoningRow,
  RowBatch,
  RowOp,
  StatusRow,
  TextLane,
  TextLaneName,
  ToolRow,
  UserRow,
} from "../../../modules/goat-thread-feed";
import type { ThreadCheckpointSummary } from "@goat2/client-runtime/state/thread-checkpoints";
import { resolveUserMessagePresentation } from "@goat2/client-runtime/user-message";
import { renderAssistantCitationsAsText } from "@goat2/shared/assistantCitations";

import type { RunId } from "@goat2/contracts";
import { canReadResponse } from "./thread-feed/assistantReader";
import type { ThreadFeedActivity } from "../../lib/threadActivity";
import { isCompactionCommandFeedEntry, type ThreadFeedRow } from "./pending-thread-feed";
import {
  isNonUserInternalThreadMessage,
  isSuppressedMobileAssistantMessage,
  sanitizeMobileAssistantText,
} from "../../lib/mobileInternalTurnNotice";
import { resolveUserMessageIntentBadge } from "./userMessageIntentBadge";

export interface NativeRowMapperContext {
  /** Localized strings the native side draws (it has none of its own). */
  readonly labels: {
    readonly thinking: string;
    readonly changedFiles: (count: number) => string;
  };
  readonly expandedWorkRows: Readonly<Record<string, boolean>>;
  /** Message footers (meta text and actions), as the RN rows draw them; omitted, messages have no footer. */
  readonly footers?: NativeFooterContext;
}

export interface NativeFooterContext {
  readonly formatTime: (iso: string) => string;
  /** The last assistant message of each run: it carries the turn's copy, fork and time. */
  readonly terminalAssistantIds: ReadonlySet<string>;
  /** The run still working: its terminal message shows no footer yet. */
  readonly unsettledRunId: string | null;
  readonly failedRunIds: ReadonlySet<RunId>;
  readonly turnCopyTextByTerminalId: ReadonlyMap<string, string>;
  readonly forkableIds: ReadonlySet<string>;
  /** Queued messages the composer can take back for editing. */
  readonly editableIds: ReadonlySet<string>;
  readonly statusBadge: (message: ThreadFeedMessageOf, showMeta: boolean) => string | null;
  readonly labels: { readonly copy: string; readonly read: string; readonly edit: string; readonly fork: string; readonly pending: string };
}

type ThreadFeedMessageOf = Extract<ThreadFeedRow, { type: "message" }>["message"];

/** Footer action ids the adapter handles. */
export const FOOTER_ACTIONS = { copy: "copy", read: "read", edit: "edit", fork: "fork" } as const;

function userFooter(
  entry: Extract<ThreadFeedRow, { type: "message" }>,
  footers: NativeFooterContext,
): Pick<UserRow, "meta" | "actions"> {
  const message = entry.message;
  const pending = entry.pendingMessage !== undefined && entry.acknowledged !== true;
  const actions: Array<MessageAction> = [];
  if (footers.editableIds.has(message.id)) {
    actions.push({ id: FOOTER_ACTIONS.edit, label: footers.labels.edit, symbol: "pencil" });
  }
  if (message.text.trim().length > 0) {
    actions.push({ id: FOOTER_ACTIONS.copy, label: footers.labels.copy, symbol: "doc.on.doc" });
  }
  return {
    meta: pending ? footers.labels.pending : footers.formatTime(message.createdAt),
    ...(actions.length > 0 ? { actions } : {}),
  };
}

function assistantFooter(
  message: ThreadFeedMessageOf,
  renderedText: string,
  footers: NativeFooterContext,
): Pick<AssistantRow, "meta" | "actions"> {
  const showMeta =
    footers.terminalAssistantIds.has(message.id) &&
    !message.streaming &&
    !(footers.unsettledRunId !== null && message.runId === footers.unsettledRunId);
  const badge = message.streaming ? null : footers.statusBadge(message, showMeta);
  if (!showMeta) return badge === null ? {} : { meta: badge };
  const actions: Array<MessageAction> = [
    { id: FOOTER_ACTIONS.copy, label: footers.labels.copy, symbol: "doc.on.doc" },
  ];
  if (footers.forkableIds.has(message.id)) {
    actions.push({ id: FOOTER_ACTIONS.fork, label: footers.labels.fork, symbol: "arrow.triangle.branch" });
  }
  if (canReadResponse(message, footers.failedRunIds, footers.turnCopyTextByTerminalId.get(message.id) ?? renderedText)) {
    actions.push({ id: FOOTER_ACTIONS.read, label: footers.labels.read, symbol: "book" });
  }
  const time = footers.formatTime(message.updatedAt);
  return { meta: badge === null ? time : badge + " \u00b7 " + time, actions };
}

export interface NativeFeedBlockerContext {
  /** The message the workflow opening card replaces (`useWorkflowOpening`). */
  readonly workflowOpeningMessageId?: string | null;
}

// The presentation layer retains immutable messages through tool updates.
// Only cache the checks that depend on the message itself, never the workflow.
const userReasons = new WeakMap<ThreadFeedMessageOf, string | null>();

function userPresentationBlocker(message: ThreadFeedMessageOf): string | null {
  const cached = userReasons.get(message);
  if (cached !== undefined) return cached;
  const presentation = resolveUserMessagePresentation(message);
  const reason =
    presentation.attribution !== null || presentation.standingInstructions !== null
      ? "attributed-message"
      : isNonUserInternalThreadMessage({
            text: message.text,
            createdBy: message.createdBy,
            senderThreadId: message.senderThreadId,
            creationSource: message.creationSource,
            scheduledTaskId: presentation.scheduledTaskId,
            hasGuest: presentation.attribution === "guest",
          })
        ? "internal-system-message"
        : presentation.text.includes("<review_comment")
          ? "review-comment"
          : null;
  userReasons.set(message, reason);
  return reason;
}

/** Lanes per kind (the module's `TEXT_LANES_BY_KIND`, repeated so this file never loads the native view). */
const LANES: Readonly<Record<FeedRow["kind"], ReadonlyArray<TextLaneName>>> = {
  user: ["text"],
  assistant: ["text"],
  reasoning: ["text"],
  tool: ["output"],
  diff: [],
  plan: [],
  approval: [],
  subagent: [],
  artifact: [],
  media: [],
  status: ["text"],
  separator: [],
  botActivity: [],
  htmlRender: [],
  mcpApp: [],
};

const EMPTY_LANE: TextLane = { base: 0, value: "" };
const lane = (value: string): TextLane => ({ base: 0, value });

/** Activity groups the RN feed draws as their own cards (context handoff, secret request, compaction). */
const SPECIAL_ACTIVITY_ITEMS = new Set(["compaction", "handoff", "secret_request", "human_handoff"]);

/** Items whose expanded RN row draws more than text: the call, an inline diff, search terms, streamed output. */
const RICH_DETAIL_ITEMS = new Set([
  "command_execution",
  "file_change",
  "dynamic_tool",
  "file_search",
  "web_search",
  "reasoning",
]);

/**
 * Whether a work row's expanded detail is plain text the native tool cell draws as the RN row does. Other rows
 * (fetched output, calls, diffs, searches, reasoning) switch the thread to the RN list when opened.
 */
export function activityExpandsNatively(
  activity: Pick<ThreadFeedActivity, "fetchesDetail" | "projectedItem">,
): boolean {
  return !activity.fetchesDetail && !RICH_DETAIL_ITEMS.has(activity.projectedItem.item.type);
}

/**
 * Why this window must stay on the RN feed, or null when every row has a native equivalent with the same actions.
 * The adapter falls back for the rest of its mount once this returns a reason.
 */
export function nativeThreadFeedBlocker(
  rows: ReadonlyArray<ThreadFeedRow>,
  context: NativeFeedBlockerContext = {},
): string | null {
  for (const entry of rows) {
    switch (entry.type) {
      case "html-render":
      case "mcp-app":
      case "viewed-images":
      case "pending-fold":
      case "guest-pending":
        return entry.type;
      case "activity-group": {
        const only = entry.activities.length === 1 ? entry.activities[0] : undefined;
        const itemType = only?.projectedItem?.item?.type;
        if (itemType !== undefined && SPECIAL_ACTIVITY_ITEMS.has(itemType)) return "activity:" + itemType;
        // Groups the RN work log draws as their own cards: child threads (live status, open), a proposed plan
        // (Markdown, copy, save), prominent items (forks, created threads, notices) and answered questions.
        const firstType = entry.activities[0]?.projectedItem?.item?.type;
        if (firstType === "subagent" || firstType === "proposed_plan") return "activity:" + firstType;
        if (entry.activities.some((activity) => activity.prominent === true)) return "activity:prominent";
        if (entry.activities.some((activity) => activity.workEntry?.questionAnswer !== undefined)) return "activity:question";
        // A failed error row draws its usage-limit reset or failure text.
        if (entry.activities.some((activity) => activity.projectedItem?.item?.type === "error" && activity.projectedItem.item.status === "failed")) {
          return "activity:error";
        }
        break;
      }
      case "message": {
        const message = entry.message;
        if ((message.attachments ?? []).length > 0) return "attachments";
        if (message.role !== "user") {
          if (
            !message.streaming &&
            (isSuppressedMobileAssistantMessage(message.text, false) ||
              sanitizeMobileAssistantText(message.text) !== message.text)
          ) {
            return "suppressed-assistant-protocol";
          }
          break;
        }
        if (context.workflowOpeningMessageId === message.id) return "workflow-opening";
        if (isCompactionCommandFeedEntry(entry)) return "compaction-command";
        if (message.createdBy === "system") return "system-message";
        if ((message.context?.records?.length ?? 0) > 0) return "message-context";
        const reason = userPresentationBlocker(message);
        if (reason !== null) return reason;
        if (resolveUserMessageIntentBadge(message.inputIntent, message.projectedItem?.item.status === "pending") !== null) {
          return "intent-badge";
        }
        break;
      }
      default:
        break;
    }
  }
  return null;
}

export function supportsNativeThreadFeed(
  rows: ReadonlyArray<ThreadFeedRow>,
  context: NativeFeedBlockerContext = {},
): boolean {
  return nativeThreadFeedBlocker(rows, context) === null;
}

function activityStatus(activity: Pick<ThreadFeedActivity, "live" | "status" | "lifecycleStatus">) {
  if (activity.live === true || activity.lifecycleStatus === "inProgress") return "running" as const;
  if (activity.status === "failure" || activity.lifecycleStatus === "failed") return "failed" as const;
  return "done" as const;
}

function activityOutput(activity: ThreadFeedActivity, expanded: boolean): string {
  // Full detail can be costly to build (and may load lazily); only an open row shows it.
  if (expanded && typeof activity.getFullDetail === "function") return activity.getFullDetail() ?? activity.detail ?? "";
  return activity.detail ?? "";
}

type MessageEntry = Extract<ThreadFeedRow, { type: "message" }>;
const nativeMessages = new WeakMap<MessageEntry, UserRow | AssistantRow>();

function nativeMessage(entry: MessageEntry, footers?: NativeFooterContext): UserRow | AssistantRow {
  const previous = nativeMessages.get(entry);
  const { message } = entry;
  const text =
    previous?.text ??
    lane(
      message.role === "user"
        ? message.text
        : renderAssistantCitationsAsText(
            message.streaming && isSuppressedMobileAssistantMessage(message.text, true)
              ? ""
              : sanitizeMobileAssistantText(message.text),
          ),
    );
  // Fork eligibility, pending edits, terminal status, locale and clock can all
  // change independently of the entry. Compare the actual visible footer.
  const footer = !footers ? {} : message.role === "user"
    ? userFooter(entry, footers)
    : assistantFooter(message, text.value, footers);
  if (previous && previous.meta === footer.meta &&
      previous.actions?.length === footer.actions?.length &&
      (previous.actions ?? []).every((action, i) => {
        const next = footer.actions?.[i];
        return next && action.id === next.id && action.symbol === next.symbol && action.label === next.label;
      })) return previous;
  const row: UserRow | AssistantRow = message.role === "user"
    ? { id: entry.id, kind: "user", text, ...footer,
        ...(entry.pendingMessage !== undefined || entry.acknowledged === true ? { pending: true } : {}) }
    : { id: entry.id, kind: "assistant", text, ...footer, ...(message.streaming ? { streaming: true } : {}) };
  nativeMessages.set(entry, row);
  return row;
}

type WorkToggleEntry = Extract<ThreadFeedRow, { type: "work-toggle" }>;
type RunFoldEntry = Extract<ThreadFeedRow, { type: "run-fold" }>;
type ThinkingEntry = Extract<ThreadFeedRow, { type: "thinking" }>;
type SentMessageEntry = Extract<ThreadFeedRow, { type: "sent-message" }>;

const nativeActivities = new WeakMap<ThreadFeedActivity, ToolRow>();
const nativeWorkToggles = new WeakMap<WorkToggleEntry, ToolRow>();
const nativeRunFolds = new WeakMap<RunFoldEntry, ToolRow>();
const nativeThinkingRows = new WeakMap<ThinkingEntry, ReasoningRow>();
const nativeSentMessages = new WeakMap<SentMessageEntry, StatusRow>();
const nativeCheckpointDiffs = new WeakMap<ThreadCheckpointSummary, DiffRow>();

function nativeActivityRow(activity: ThreadFeedActivity, expanded: boolean): ToolRow {
  const cached = nativeActivities.get(activity);
  const collapsed = !expanded;
  if (cached !== undefined && cached.collapsed === collapsed) {
    if (!expanded) return cached;
    const output = activityOutput(activity, true);
    if (cached.output?.value === output) return cached;
    const updated: ToolRow = {
      id: activity.id,
      kind: "tool",
      title: activity.summary,
      status: activityStatus(activity),
      collapsed,
      output: lane(output),
    };
    nativeActivities.set(activity, updated);
    return updated;
  }
  const row: ToolRow = {
    id: activity.id,
    kind: "tool",
    title: activity.summary,
    status: activityStatus(activity),
    collapsed,
    output: lane(activityOutput(activity, expanded)),
  };
  nativeActivities.set(activity, row);
  return row;
}

function nativeWorkToggleRow(entry: WorkToggleEntry): ToolRow {
  const cached = nativeWorkToggles.get(entry);
  if (cached !== undefined) return cached;
  const row: ToolRow = {
    id: entry.id,
    kind: "tool",
    title: entry.summary,
    status: entry.live ? "running" : entry.hasFailure ? "failed" : "done",
    collapsed: !entry.expanded,
    ...(entry.lineCounts ? { summary: "+" + entry.lineCounts.additions + " \u2212" + entry.lineCounts.deletions } : {}),
    output: EMPTY_LANE,
  };
  nativeWorkToggles.set(entry, row);
  return row;
}

function nativeRunFoldRow(entry: RunFoldEntry): ToolRow {
  const cached = nativeRunFolds.get(entry);
  if (cached !== undefined) return cached;
  const row: ToolRow = {
    id: entry.id,
    kind: "tool",
    title: entry.label,
    status: "done",
    collapsed: !entry.expanded,
    output: EMPTY_LANE,
  };
  nativeRunFolds.set(entry, row);
  return row;
}

function nativeThinkingRow(entry: ThinkingEntry, fallbackLabel: string): ReasoningRow {
  const label = entry.providerStartingLabel ?? fallbackLabel;
  const cached = nativeThinkingRows.get(entry);
  if (cached !== undefined && cached.label === label) return cached;
  const row: ReasoningRow = {
    id: entry.id,
    kind: "reasoning",
    label,
    collapsed: true,
    text: EMPTY_LANE,
  };
  nativeThinkingRows.set(entry, row);
  return row;
}

function nativeSentMessageRow(entry: SentMessageEntry): StatusRow {
  const cached = nativeSentMessages.get(entry);
  if (cached !== undefined) return cached;
  const row: StatusRow = { id: entry.id, kind: "status", tone: "info", text: lane(entry.text) };
  nativeSentMessages.set(entry, row);
  return row;
}

function nativeCheckpointDiffRow(
  entryId: string,
  checkpoint: ThreadCheckpointSummary,
  changedFiles: (count: number) => string,
): DiffRow {
  const id = entryId + ":diff";
  const path = checkpoint.files.length === 1 ? checkpoint.files[0]!.path : changedFiles(checkpoint.files.length);
  const cached = nativeCheckpointDiffs.get(checkpoint);
  if (cached !== undefined && cached.id === id && cached.path === path && cached.turnId === checkpoint.runId) {
    return cached;
  }
  let additions = 0;
  let deletions = 0;
  for (let i = 0; i < checkpoint.files.length; i += 1) {
    const file = checkpoint.files[i]!;
    additions += file.additions;
    deletions += file.deletions;
  }
  const row: DiffRow = { id, kind: "diff", path, additions, deletions, turnId: checkpoint.runId };
  nativeCheckpointDiffs.set(checkpoint, row);
  return row;
}

/** Native rows for the presented window, in order. Rows the native feed cannot draw are skipped (see the blocker). */
export function mapThreadFeedRows(
  rows: ReadonlyArray<ThreadFeedRow>,
  context: NativeRowMapperContext,
): Array<FeedRow> {
  const out: Array<FeedRow> = [];
  for (let i = 0; i < rows.length; i += 1) {
    const entry = rows[i]!;
    switch (entry.type) {
      case "message":
        out.push(nativeMessage(entry, context.footers));
        break;
      case "activity-group":
        for (let j = 0; j < entry.activities.length; j += 1) {
          const activity = entry.activities[j]!;
          out.push(nativeActivityRow(activity, context.expandedWorkRows[activity.id] ?? false));
        }
        break;
      case "work-toggle":
        out.push(nativeWorkToggleRow(entry));
        break;
      case "run-fold":
        out.push(nativeRunFoldRow(entry));
        break;
      case "thinking":
        out.push(nativeThinkingRow(entry, context.labels.thinking));
        break;
      case "sent-message":
        out.push(nativeSentMessageRow(entry));
        break;
      default:
        break;
    }
    const checkpoint = "checkpointSummary" in entry ? entry.checkpointSummary : undefined;
    if (checkpoint !== undefined && checkpoint.status === "ready" && checkpoint.files.length > 0) {
      out.push(nativeCheckpointDiffRow(entry.id, checkpoint, context.labels.changedFiles));
    }
  }
  return out;
}

/**
 * Streaming replies with their live text (the store's per-token value; the presented rows update only when the
 * timeline changes). Other rows keep their objects, so the planner skips them.
 */
export function overlayLiveTexts(
  rows: ReadonlyArray<FeedRow>,
  liveTexts: ReadonlyMap<string, string>,
): ReadonlyArray<FeedRow> {
  if (liveTexts.size === 0) return rows;
  let out: Array<FeedRow> | null = null;
  for (let i = 0; i < rows.length; i += 1) {
    const row = rows[i]!;
    if (row.kind !== "assistant" || row.streaming !== true) continue;
    const live = liveTexts.get(row.id);
    if (live === undefined) continue;
    const effective = isSuppressedMobileAssistantMessage(live, true)
      ? ""
      : sanitizeMobileAssistantText(live);
    const value = renderAssistantCitationsAsText(effective);
    if (row.text?.value === value && row.text.base === 0) continue;
    if (out === null) out = rows.slice();
    out[i] = { ...row, text: { base: 0, value } };
  }
  return out ?? rows;
}

function withoutLanes(row: FeedRow): Record<string, unknown> {
  const { text: _text, output: _output, ...rest } = row as FeedRow & { text?: unknown; output?: unknown };
  return rest;
}

function isJsonNull(value: unknown): boolean {
  return value === null || (typeof value === "number" && !Number.isFinite(value));
}

function sameJsonValue(left: unknown, right: unknown, inArray: boolean): boolean {
  if (left === right) return true;
  if (
    (isJsonNull(left) || (inArray && left === undefined)) &&
    (isJsonNull(right) || (inArray && right === undefined))
  ) {
    return true;
  }
  if (typeof left !== "object" || left === null || typeof right !== "object" || right === null) {
    return false;
  }
  const leftArray = Array.isArray(left);
  if (leftArray !== Array.isArray(right)) return false;
  if (leftArray) {
    const a = left as ReadonlyArray<unknown>;
    const b = right as ReadonlyArray<unknown>;
    if (a.length !== b.length) return false;
    for (let i = 0; i < a.length; i += 1) {
      if (!sameJsonValue(a[i], b[i], true)) return false;
    }
    return true;
  }
  const a = left as Record<string, unknown>;
  const b = right as Record<string, unknown>;
  let aCount = 0;
  for (const key in a) {
    if (!Object.hasOwn(a, key)) continue;
    const aVal = a[key];
    if (aVal === undefined) continue;
    aCount += 1;
    if (!Object.hasOwn(b, key) || b[key] === undefined || !sameJsonValue(aVal, b[key], false)) {
      return false;
    }
  }
  let bCount = 0;
  for (const key in b) {
    if (Object.hasOwn(b, key) && b[key] !== undefined) bCount += 1;
  }
  return aCount === bCount;
}

/**
 * Direct JSON-equivalent field comparison ignoring top-level text lanes (`text` / `output`).
 * Nested objects (e.g., `PlanRow.items[i].text`) compare every defined own property.
 */
function sameFields(left: FeedRow, right: FeedRow): boolean {
  const a = left as unknown as Record<string, unknown>;
  const b = right as unknown as Record<string, unknown>;
  let aCount = 0;
  for (const key in a) {
    if (key === "text" || key === "output" || !Object.hasOwn(a, key)) continue;
    const aVal = a[key];
    if (aVal === undefined) continue;
    aCount += 1;
    if (!Object.hasOwn(b, key) || b[key] === undefined || !sameJsonValue(aVal, b[key], false)) {
      return false;
    }
  }
  let bCount = 0;
  for (const key in b) {
    if (key === "text" || key === "output" || !Object.hasOwn(b, key)) continue;
    if (b[key] !== undefined) bCount += 1;
  }
  return aCount === bCount;
}

function resetBatch(revision: number, rows: ReadonlyArray<FeedRow>): RowBatch {
  return { fromRevision: revision, revision: revision + 1, hasMore: false, ops: [{ op: "resetWindow", rows }] };
}

/**
 * Diffs a matched `(old, row)` pair into `updates` / `textOps`. Returns `false` when the native view
 * must `resetWindow` (kind changed or an existing lane disappeared).
 */
function diffMatchedRow(
  old: FeedRow,
  row: FeedRow,
  updates: Array<RowOp>,
  textOps: Array<RowOp>,
): boolean {
  if (old === row) return true;
  if (old.kind !== row.kind) return false;
  if (!sameFields(old, row)) updates.push({ op: "updateItem", row: withoutLanes(row) as unknown as FeedRow });
  const lanes = LANES[row.kind];
  for (let i = 0; i < lanes.length; i += 1) {
    const name = lanes[i]!;
    const before = old[name] ?? EMPTY_LANE;
    const after = row[name];
    if (after === undefined) {
      if (old[name] !== undefined) return false;
      continue;
    }
    if (old[name] !== undefined && before.base === after.base && before.value === after.value) continue;
    if (old[name] !== undefined && after.base === before.base && after.value.startsWith(before.value)) {
      textOps.push({
        op: "appendText",
        id: row.id,
        lane: name,
        offset: before.base + before.value.length,
        text: after.value.slice(before.value.length),
        base: after.base,
      });
    } else {
      textOps.push({ op: "replaceText", id: row.id, lane: name, base: after.base, text: after.value });
    }
  }
  return true;
}

/** Cap for bounded-slice fast paths (tail append, head prepend, tail removal). */
const MAX_FAST_SLICE = 128;

function collectUniqueSliceIds(
  rows: ReadonlyArray<FeedRow>,
  start: number,
  end: number,
): { readonly single: string | null; readonly set: Set<string> | null } | null {
  const count = end - start;
  if (count === 1) return { single: rows[start]!.id, set: null };
  const set = new Set<string>();
  for (let i = start; i < end; i += 1) {
    const id = rows[i]!.id;
    if (set.has(id)) return null;
    set.add(id);
  }
  return { single: null, set };
}

function sliceContains(
  slice: { readonly single: string | null; readonly set: Set<string> | null },
  id: string,
): boolean {
  return slice.single !== null ? slice.single === id : slice.set!.has(id);
}

function finishBatch(
  revision: number,
  ops: Array<RowOp>,
  updates: Array<RowOp>,
  textOps: Array<RowOp>,
): RowBatch | null {
  if (ops.length === 0 && updates.length === 0 && textOps.length === 0) return null;
  if (updates.length > 0) ops.push(...updates);
  if (textOps.length > 0) ops.push(...textOps);
  return { fromRevision: revision, revision: revision + 1, hasMore: false, ops };
}

/**
 * The batch that turns the held rows into `next` on top of `revision`, or null when nothing changed. The first
 * batch, a reorder of kept rows, a kind change and a lane that disappears are a `resetWindow`; otherwise removals,
 * then inserts in new order (each `afterId` already present), then field updates, then text.
 *
 * Assumes `held` satisfies the `FeedReducer` unique-ID invariant (all accepted native windows hold unique IDs).
 */
export function planRowBatch(
  held: ReadonlyArray<FeedRow>,
  next: ReadonlyArray<FeedRow>,
  revision: number,
): RowBatch | null {
  const heldLen = held.length;
  const nextLen = next.length;
  if (heldLen === 0) return nextLen === 0 ? null : resetBatch(revision, next);
  if (held === next) return null;

  // Fast path 1: same length & identical ID order (every streaming text delta, status/footer update).
  if (heldLen === nextLen) {
    const updates: Array<RowOp> = [];
    const textOps: Array<RowOp> = [];
    let aligned = true;
    for (let i = 0; i < heldLen; i += 1) {
      const old = held[i]!;
      const row = next[i]!;
      if (old === row) continue;
      if (old.id !== row.id) {
        aligned = false;
        break;
      }
      if (!diffMatchedRow(old, row, updates, textOps)) return resetBatch(revision, next);
    }
    if (aligned) {
      return finishBatch(revision, [], updates, textOps);
    }
  } else if (nextLen > heldLen) {
    const added = nextLen - heldLen;
    if (added <= MAX_FAST_SLICE) {
      // Fast path 2: pure tail append (e.g., new tool completion or assistant turn appended at end).
      if (held[0]!.id === next[0]!.id) {
        const addedIds = collectUniqueSliceIds(next, heldLen, nextLen);
        if (addedIds !== null) {
          const updates: Array<RowOp> = [];
          const textOps: Array<RowOp> = [];
          let aligned = true;
          for (let i = 0; i < heldLen; i += 1) {
            const old = held[i]!;
            const row = next[i]!;
            if (old.id !== row.id || sliceContains(addedIds, old.id)) {
              aligned = false;
              break;
            }
            if (old === row) continue;
            if (!diffMatchedRow(old, row, updates, textOps)) return resetBatch(revision, next);
          }
          if (aligned) {
            return finishBatch(
              revision,
              [{ op: "insert", afterId: held[heldLen - 1]!.id, rows: next.slice(heldLen) }],
              updates,
              textOps,
            );
          }
        }
      }
      // Fast path 3: pure head prepend (e.g., history paging prepending older rows at top).
      if (held[0]!.id === next[added]!.id) {
        const addedIds = collectUniqueSliceIds(next, 0, added);
        if (addedIds !== null) {
          const updates: Array<RowOp> = [];
          const textOps: Array<RowOp> = [];
          let aligned = true;
          for (let i = 0; i < heldLen; i += 1) {
            const old = held[i]!;
            const row = next[added + i]!;
            if (old.id !== row.id || sliceContains(addedIds, old.id)) {
              aligned = false;
              break;
            }
            if (old === row) continue;
            if (!diffMatchedRow(old, row, updates, textOps)) return resetBatch(revision, next);
          }
          if (aligned) {
            return finishBatch(
              revision,
              [{ op: "insert", afterId: null, rows: next.slice(0, added) }],
              updates,
              textOps,
            );
          }
        }
      }
    }
  } else if (nextLen > 0) {
    // Fast path 4: pure tail removal (e.g., trailing thinking row cleared when run settles).
    const removedCount = heldLen - nextLen;
    if (removedCount <= MAX_FAST_SLICE && held[0]!.id === next[0]!.id) {
      const removedIds = collectUniqueSliceIds(held, nextLen, heldLen);
      if (removedIds !== null) {
        const updates: Array<RowOp> = [];
        const textOps: Array<RowOp> = [];
        let aligned = true;
        for (let i = 0; i < nextLen; i += 1) {
          const old = held[i]!;
          const row = next[i]!;
          if (old.id !== row.id || sliceContains(removedIds, old.id)) {
            aligned = false;
            break;
          }
          if (old === row) continue;
          if (!diffMatchedRow(old, row, updates, textOps)) return resetBatch(revision, next);
        }
        if (aligned) {
          const ids: Array<string> = new Array(removedCount);
          for (let i = 0; i < removedCount; i += 1) ids[i] = held[nextLen + i]!.id;
          return finishBatch(revision, [{ op: "remove", ids }], updates, textOps);
        }
      }
    }
  }

  // Generic structural fallback (mid-list inserts/removes, full clear, reorders, duplicates, large slices).
  const heldById = new Map<string, FeedRow>();
  for (let i = 0; i < heldLen; i += 1) {
    const row = held[i]!;
    heldById.set(row.id, row);
  }
  const nextIds = new Set<string>();
  for (let i = 0; i < nextLen; i += 1) {
    nextIds.add(next[i]!.id);
  }

  // Element-wise kept-ID order verification (two-pointer scan: zero intermediate strings, NUL-safe).
  const removed: Array<string> = [];
  let nextIdx = 0;
  for (let i = 0; i < heldLen; i += 1) {
    const id = held[i]!.id;
    if (!nextIds.has(id)) {
      removed.push(id);
      continue;
    }
    while (nextIdx < nextLen && !heldById.has(next[nextIdx]!.id)) {
      nextIdx += 1;
    }
    if (nextIdx >= nextLen || next[nextIdx]!.id !== id) {
      return resetBatch(revision, next);
    }
    nextIdx += 1;
  }
  while (nextIdx < nextLen) {
    if (heldById.has(next[nextIdx]!.id)) return resetBatch(revision, next);
    nextIdx += 1;
  }

  const ops: Array<RowOp> = [];
  const textOps: Array<RowOp> = [];
  const updates: Array<RowOp> = [];
  if (removed.length > 0) ops.push({ op: "remove", ids: removed });

  let previousId: string | null = null;
  let run: Array<FeedRow> = [];
  let runAfter: string | null = null;
  const flush = () => {
    if (run.length > 0) ops.push({ op: "insert", afterId: runAfter, rows: run });
    run = [];
  };
  for (let i = 0; i < nextLen; i += 1) {
    const row = next[i]!;
    const old = heldById.get(row.id);
    if (old === undefined) {
      if (run.length === 0) runAfter = previousId;
      run.push(row);
      previousId = row.id;
      continue;
    }
    flush();
    previousId = row.id;
    if (!diffMatchedRow(old, row, updates, textOps)) return resetBatch(revision, next);
  }
  flush();
  return finishBatch(revision, ops, updates, textOps);
}

/** What the native view answers to one batch (the module's `NativeRowBatchResult`). */
export type NativeBatchResult =
  | { readonly accepted: true; readonly revision: number }
  | { readonly accepted: false; readonly revision: number; readonly reason: string; readonly opIndex: number };

export interface NativeFeedSender {
  /** The rows the screen shows now; the newest submission wins while a batch is in flight. */
  submit(rows: ReadonlyArray<FeedRow>): void;
  /** Stops sending; a batch that lands later is ignored. */
  dispose(): void;
}

/** Rejections a fresh `resetWindow` from the native revision repairs (the two sides disagree on what is held). */
const RECOVERABLE = new Set(["revision_gap", "offset_mismatch", "unknown_id"]);

/** How long one batch may go unanswered before the screen gives up on the native feed (GOAT Bot uses the same). */
export const NATIVE_BATCH_TIMEOUT_MS = 5_000;

function batchChangesIds(batch: RowBatch): boolean {
  for (let i = 0; i < batch.ops.length; i += 1) {
    const op = batch.ops[i]!.op;
    if (op === "resetWindow" || op === "insert" || op === "remove") return true;
  }
  return false;
}

/**
 * Sends row batches to one native view, one at a time. Held rows and the revision move only on an accepted batch.
 * A recoverable rejection is answered with one `resetWindow` from the native view's revision; a second rejection in
 * a row, an `invalid` / `duplicate_id` batch (a mapper bug), a native error or a batch the view does not answer
 * within `timeoutMs` calls `onFallback` once and stops, so the screen shows the RN list instead of a blank feed.
 */
export function createNativeFeedSender(input: {
  readonly apply: (batch: RowBatch) => Promise<NativeBatchResult>;
  readonly onFallback: (reason: string) => void;
  /** The rows the native view now holds, after each accepted batch; `idsChanged` is false on text/field-only batches. */
  readonly onAccepted?: (rows: ReadonlyArray<FeedRow>, idsChanged: boolean) => void;
  readonly timeoutMs?: number;
}): NativeFeedSender {
  const timeoutMs = input.timeoutMs ?? NATIVE_BATCH_TIMEOUT_MS;
  let held: ReadonlyArray<FeedRow> = [];
  let revision = 0;
  let target: ReadonlyArray<FeedRow> = [];
  let inFlight = false;
  let mustReset = false;
  let rejections = 0;
  let stopped = false;
  let watchdog: ReturnType<typeof setTimeout> | null = null;

  const clearWatchdog = () => {
    if (watchdog !== null) clearTimeout(watchdog);
    watchdog = null;
  };

  // A timer that fires far past its deadline means the app was suspended (iOS freezes JS with a batch in flight):
  // the view gets a fresh window after resume instead of losing the native feed for good.
  const armWatchdog = () => {
    const armedAt = Date.now();
    watchdog = setTimeout(() => {
      watchdog = null;
      if (Date.now() - armedAt > timeoutMs * 2) armWatchdog();
      else stop("native-timeout");
    }, timeoutMs);
  };

  const stop = (reason: string) => {
    if (stopped) return;
    stopped = true;
    clearWatchdog();
    input.onFallback(reason);
  };

  const pump = () => {
    if (stopped || inFlight) return;
    const sent = target;
    if (!mustReset && sent === held) return;
    const batch = mustReset ? resetBatch(revision, sent) : planRowBatch(held, sent, revision);
    if (batch === null) return;
    const idsChanged = batchChangesIds(batch);
    inFlight = true;
    armWatchdog();
    input.apply(batch).then(
      (result) => {
        clearWatchdog();
        if (stopped) return;
        inFlight = false;
        if (result.accepted) {
          held = sent;
          revision = result.revision;
          mustReset = false;
          rejections = 0;
          input.onAccepted?.(sent, idsChanged);
        } else {
          rejections += 1;
          if (!RECOVERABLE.has(result.reason) || rejections > 1) {
            stop("rejected:" + result.reason);
            return;
          }
          revision = result.revision;
          mustReset = true;
        }
        pump();
      },
      () => {
        clearWatchdog();
        stop("native-error");
      },
    );
  };

  return {
    submit(rows) {
      target = rows;
      pump();
    },
    dispose() {
      stopped = true;
      clearWatchdog();
    },
  };
}
