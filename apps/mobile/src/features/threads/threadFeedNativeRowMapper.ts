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
  FeedRow,
  MessageAction,
  RowBatch,
  RowOp,
  TextLane,
  TextLaneName,
  UserRow,
} from "../../../modules/goat-thread-feed";
import { resolveUserMessagePresentation } from "@goat2/client-runtime/user-message";
import { renderAssistantCitationsAsText } from "@goat2/shared/assistantCitations";

import type { RunId } from "@goat2/contracts";
import { canReadResponse } from "./thread-feed/assistantReader";
import type { ThreadFeedActivity } from "../../lib/threadActivity";
import { isCompactionCommandFeedEntry, type ThreadFeedRow } from "./pending-thread-feed";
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
  const reason = presentation.attribution !== null || presentation.standingInstructions !== null
    ? "attributed-message"
    : presentation.text.includes("<review_comment") ? "review-comment" : null;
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
        if (message.role !== "user") break;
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
  const text = previous?.text ?? lane(message.role === "user" ? message.text : renderAssistantCitationsAsText(message.text));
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

/** Native rows for the presented window, in order. Rows the native feed cannot draw are skipped (see the blocker). */
export function mapThreadFeedRows(
  rows: ReadonlyArray<ThreadFeedRow>,
  context: NativeRowMapperContext,
): Array<FeedRow> {
  const out: Array<FeedRow> = [];
  for (const entry of rows) {
    switch (entry.type) {
      case "message":
        out.push(nativeMessage(entry, context.footers));
        break;
      case "activity-group":
        for (const activity of entry.activities) {
          const expanded = context.expandedWorkRows[activity.id] ?? false;
          out.push({
            id: activity.id,
            kind: "tool",
            title: activity.summary,
            status: activityStatus(activity),
            collapsed: !expanded,
            output: lane(activityOutput(activity, expanded)),
          });
        }
        break;
      case "work-toggle":
        out.push({
          id: entry.id,
          kind: "tool",
          title: entry.summary,
          status: entry.live ? "running" : entry.hasFailure ? "failed" : "done",
          collapsed: !entry.expanded,
          ...(entry.lineCounts ? { summary: "+" + entry.lineCounts.additions + " \u2212" + entry.lineCounts.deletions } : {}),
          output: EMPTY_LANE,
        });
        break;
      case "run-fold":
        out.push({
          id: entry.id,
          kind: "tool",
          title: entry.label,
          status: "done",
          collapsed: !entry.expanded,
          output: EMPTY_LANE,
        });
        break;
      case "thinking":
        out.push({
          id: entry.id,
          kind: "reasoning",
          label: entry.providerStartingLabel ?? context.labels.thinking,
          collapsed: true,
          text: EMPTY_LANE,
        });
        break;
      case "sent-message":
        out.push({ id: entry.id, kind: "status", tone: "info", text: lane(entry.text) });
        break;
      default:
        break;
    }
    const checkpoint = "checkpointSummary" in entry ? entry.checkpointSummary : undefined;
    if (checkpoint !== undefined && checkpoint.status === "ready" && checkpoint.files.length > 0) {
      const additions = checkpoint.files.reduce((sum, file) => sum + file.additions, 0);
      const deletions = checkpoint.files.reduce((sum, file) => sum + file.deletions, 0);
      out.push({
        id: entry.id + ":diff",
        kind: "diff",
        path: checkpoint.files.length === 1 ? checkpoint.files[0]!.path : context.labels.changedFiles(checkpoint.files.length),
        additions,
        deletions,
        turnId: checkpoint.runId,
      });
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
  return rows.map((row) => {
    const live = row.kind === "assistant" && row.streaming === true ? liveTexts.get(row.id) : undefined;
    if (live === undefined) return row;
    const value = renderAssistantCitationsAsText(live);
    return row.text?.value === value && row.text.base === 0 ? row : { ...row, text: { base: 0, value } };
  });
}

function withoutLanes(row: FeedRow): Record<string, unknown> {
  const { text: _text, output: _output, ...rest } = row as FeedRow & { text?: unknown; output?: unknown };
  return rest;
}

function sameFields(left: FeedRow, right: FeedRow): boolean {
  return stableJson(withoutLanes(left)) === stableJson(withoutLanes(right));
}

function stableJson(value: unknown): string {
  if (Array.isArray(value)) return "[" + value.map(stableJson).join(",") + "]";
  if (value !== null && typeof value === "object") {
    const record = value as Record<string, unknown>;
    return (
      "{" +
      Object.keys(record)
        .filter((key) => record[key] !== undefined)
        .sort()
        .map((key) => JSON.stringify(key) + ":" + stableJson(record[key]))
        .join(",") +
      "}"
    );
  }
  return JSON.stringify(value);
}

function resetBatch(revision: number, rows: ReadonlyArray<FeedRow>): RowBatch {
  return { fromRevision: revision, revision: revision + 1, hasMore: false, ops: [{ op: "resetWindow", rows }] };
}

/**
 * The batch that turns the held rows into `next` on top of `revision`, or null when nothing changed. The first
 * batch, a reorder of kept rows, a kind change and a lane that disappears are a `resetWindow`; otherwise removals,
 * then inserts in new order (each `afterId` already present), then field updates, then text.
 */
export function planRowBatch(
  held: ReadonlyArray<FeedRow>,
  next: ReadonlyArray<FeedRow>,
  revision: number,
): RowBatch | null {
  if (held.length === 0) return next.length === 0 ? null : resetBatch(revision, next);
  const heldById = new Map(held.map((row) => [row.id, row]));
  const nextIds = new Set(next.map((row) => row.id));
  const keptHeld = held.filter((row) => nextIds.has(row.id)).map((row) => row.id);
  const keptNext = next.filter((row) => heldById.has(row.id)).map((row) => row.id);
  if (keptHeld.join("\u0000") !== keptNext.join("\u0000")) return resetBatch(revision, next);

  const ops: Array<RowOp> = [];
  const textOps: Array<RowOp> = [];
  const updates: Array<RowOp> = [];
  const removed = held.filter((row) => !nextIds.has(row.id)).map((row) => row.id);
  if (removed.length > 0) ops.push({ op: "remove", ids: removed });

  let previousId: string | null = null;
  let run: Array<FeedRow> = [];
  let runAfter: string | null = null;
  const flush = () => {
    if (run.length > 0) ops.push({ op: "insert", afterId: runAfter, rows: run });
    run = [];
  };
  for (const row of next) {
    const old = heldById.get(row.id);
    if (old === undefined) {
      if (run.length === 0) runAfter = previousId;
      run.push(row);
      previousId = row.id;
      continue;
    }
    flush();
    previousId = row.id;
    if (old.kind !== row.kind) return resetBatch(revision, next);
    // Unchanged rows keep their object (only the streaming tail is rebuilt per token): skip the field compare.
    if (old === row) continue;
    if (!sameFields(old, row)) updates.push({ op: "updateItem", row: withoutLanes(row) as unknown as FeedRow });
    for (const name of LANES[row.kind]) {
      const before = old[name] ?? EMPTY_LANE;
      const after = row[name];
      if (after === undefined) {
        if (old[name] !== undefined) return resetBatch(revision, next);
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
  }
  flush();
  ops.push(...updates, ...textOps);
  return ops.length === 0 ? null : { fromRevision: revision, revision: revision + 1, hasMore: false, ops };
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

/**
 * Sends row batches to one native view, one at a time. Held rows and the revision move only on an accepted batch.
 * A recoverable rejection is answered with one `resetWindow` from the revision the native view reports; a second
 * rejection in a row, an `invalid` / `duplicate_id` batch (a mapper bug), a native error or a batch the view does not
 * answer within `timeoutMs` calls `onFallback` once and stops, so the screen shows the RN list instead of a blank feed.
 */
export function createNativeFeedSender(input: {
  readonly apply: (batch: RowBatch) => Promise<NativeBatchResult>;
  readonly onFallback: (reason: string) => void;
  /** The rows the native view now holds, after each accepted batch. */
  readonly onAccepted?: (rows: ReadonlyArray<FeedRow>) => void;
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
    const batch = mustReset ? resetBatch(revision, sent) : planRowBatch(held, sent, revision);
    if (batch === null) return;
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
          input.onAccepted?.(sent);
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
