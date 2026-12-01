import {
  ChatAttachment,
  ModelSelection,
  OrchestrationV2ThreadProjection,
  OrchestrationV2TurnItem,
  ThreadTokenUsageSnapshot,
  type OrchestrationV2ProviderFailureClass,
  type OrchestrationV2RunStatus,
  type OrchestrationV2TurnItemStatus,
  type ProviderApprovalDecision,
  type ProviderRequestKind,
} from "@goat/contracts";
import {
  COMMAND_OUTPUT_TAIL_UTF16,
  isKnownTurnItem,
  type ContentStreamKind,
  type Fold,
  type LogLine,
  type RequestOpened,
  type ThreadCard,
  type ThreadCursor,
  type ThreadTokenUsageSnapshot as Goat2TokenUsage,
  type TurnItem,
} from "@goat2/contracts-rs";
import * as DateTime from "effect/DateTime";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import type { FrameOf, HostFrame } from "./frames.ts";

export const MAX_IN_MEMORY_THREAD_LINES = 600;
export const DEFAULT_THREAD_PAGE_LIMIT = 100;
export const GOAT2_LOAD_EARLIER_THREAD_HISTORY_METHOD = "goat2.loadEarlierThreadHistory";

export interface StreamBuffer { readonly base: number; readonly text: string }
export type Goat2ToolOutputKind = Extract<ContentStreamKind, "command_output" | "file_change_output">;
export interface Goat2ToolOutput {
  readonly kind: Goat2ToolOutputKind;
  readonly text: string;
  readonly base?: number;
  readonly rev?: number;
  readonly finishedRunId?: string;
}
export interface Goat2RetainedMeta {
  title: string; projectId: string | null; cwd: string; providerInstanceId: string; runtimeMode: string;
  modelSelection: { readonly instanceId: string; readonly model: string; readonly options?: unknown };
  branch: string | null; worktreePath: string | null; parentThreadId: string | null;
  relationshipToParent: "fork" | "subagent" | null; sideChatOf: string | null;
  forkedFrom: { readonly type: "run"; readonly threadId: string; readonly runId: string } | null;
  latestAnswerExcerpt: string; pinOrderKey: string | null; settledOverride: "settled" | "active" | null;
  createdAt: DateTime.Utc | null; updatedAt: DateTime.Utc | null; archivedAt: DateTime.Utc | null;
  settledAt: DateTime.Utc | null; unsettledAt: DateTime.Utc | null; snoozedUntil: DateTime.Utc | null;
  snoozedAt: DateTime.Utc | null; lastSnoozeWakeAt: DateTime.Utc | null; pinnedAt: DateTime.Utc | null;
  autoSettleDisabledAt: DateTime.Utc | null;
}
export interface Goat2ThreadState {
  readonly threadId: string;
  readonly caughtUp: boolean;
  readonly cursor: ThreadCursor | null;
  readonly lines: ReadonlyArray<LogLine>;
  readonly oldestSeq: number | null;
  readonly hasOlder: boolean;
  readonly retainedMeta?: Goat2RetainedMeta | undefined;
  readonly checkpointCard: ThreadCard | null;
  readonly checkpointFold: Fold | null;
  readonly streaming: Readonly<Record<string, string>>;
  readonly streamKinds: Readonly<Record<string, ContentStreamKind>>;
  readonly running: Readonly<Record<string, TurnItem>>;
  readonly toolOutput: Readonly<Record<string, Goat2ToolOutput>>;
  readonly usage: { readonly usage: Goat2TokenUsage; readonly updatedAt: string } | null;
  readonly resetCount: number;
}

const FALLBACK_EPOCH = DateTime.makeUnsafe("1970-01-01T00:00:00.000Z");
const FOLDER_PREFIX = "goat2-folder:";
const SCOPED_ITEM_PREFIX = "goat2-run:";
const FINISHED_OUTPUTS_KEPT = 64;
const SLUG_RE = /^[a-zA-Z][a-zA-Z0-9_-]*$/;

/** Sentinel question id marking an in-thread GOAT 2 decision ask so `runtime-request.respond` sends `outcome: "decided"`. */
export const GOAT2_DECISION_QUESTION_ID = "goat2:decision";

/** Encodes a reused `(runId, itemId)` pair into a reversible v1 `TurnItemId`. */
export const encodeScopedTurnItemId = (runId: string, itemId: string): string =>
  `${SCOPED_ITEM_PREFIX}${encodeURIComponent(runId)}:${itemId}`;

/** Decodes a scoped `TurnItemId` back into `{ runId, itemId }` for `get_turn_item`. */
export function decodeScopedTurnItemId(id: string): { readonly runId: string; readonly itemId: string } | null {
  if (!id.startsWith(SCOPED_ITEM_PREFIX)) return null;
  const rest = id.slice(SCOPED_ITEM_PREFIX.length);
  const sep = rest.indexOf(":");
  if (sep <= 0 || sep === rest.length - 1) return null;
  try {
    const runId = decodeURIComponent(rest.slice(0, sep));
    const itemId = rest.slice(sep + 1);
    return runId.length > 0 && itemId.length > 0 ? { runId, itemId } : null;
  } catch {
    return null;
  }
}

const ITEM_STATUSES: ReadonlySet<string> = new Set<OrchestrationV2TurnItemStatus>(["idle", "pending", "running", "waiting", "completed", "failed", "cancelled", "interrupted"]);
const REQUEST_KINDS: ReadonlySet<string> = new Set<ProviderRequestKind>(["command", "file-read", "file-change", "mcp-elicitation", "permission"]);
const DECISIONS: ReadonlySet<string> = new Set<ProviderApprovalDecision>(["accept", "acceptForSession", "acceptAlways", "decline", "cancel"]);
const FAILURE_CLASSES: ReadonlySet<string> = new Set<OrchestrationV2ProviderFailureClass>(["usage_limit", "provider_error", "transport_error", "permission_error", "validation_error", "unknown"]);
const ACTORS: ReadonlySet<string> = new Set(["user", "agent", "system"]);
const SOURCES: ReadonlySet<string> = new Set(["web", "mobile", "mcp", "provider", "server"]);
const INTENTS: ReadonlySet<string> = new Set(["turn_start", "queued_turn", "steer", "promoted_queued_to_steer"]);
const STEP_STATUSES: ReadonlySet<string> = new Set(["pending", "running", "completed"]);
const STRATEGIES: ReadonlySet<string> = new Set(["delta_since_target_last_seen", "fork_delta_summary", "full_thread_summary", "checkpoint_summary", "manual_context"]);
const RUNTIME_MODES: ReadonlySet<string> = new Set(["approval-required", "auto-accept-edits", "auto", "full-access"]);

const decodeAttachment = Schema.decodeUnknownOption(ChatAttachment);
const decodeModel = Schema.decodeUnknownOption(ModelSelection);
const decodeUsage = Schema.decodeUnknownOption(ThreadTokenUsageSnapshot);

const compact = (obj: Record<string, unknown>): Record<string, unknown> => {
  const out: Record<string, unknown> = {};
  for (const [k, v] of Object.entries(obj)) if (v !== undefined) out[k] = v;
  return out;
};
const parseDate = (v: string | null | undefined): DateTime.Utc | null => {
  if (v == null) return null;
  try { return DateTime.makeUnsafe(v); } catch { return null; }
};
const optStr = (v: string | null | undefined): string | undefined => {
  const s = typeof v === "string" ? v.trim() : "";
  return s.length > 0 ? s : undefined;
};
const nonBlank = (v: string | null | undefined, fb: string): string => optStr(v) ?? fb;
const optNull = (v: string | null | undefined): string | null => optStr(v) ?? null;
const nonNeg = (v: unknown, fb = 0): number => (typeof v === "number" && Number.isInteger(v) && v >= 0 ? v : fb);
const optNonNeg = (v: unknown): number | undefined => (typeof v === "number" && Number.isInteger(v) && v >= 0 ? v : undefined);
const posInt = (v: unknown, fb = 1): number => (typeof v === "number" && Number.isInteger(v) && v >= 1 ? v : fb);
const optPosInt = (v: unknown): number | undefined => (typeof v === "number" && Number.isInteger(v) && v >= 1 ? v : undefined);
const slug = (v: string | null | undefined, fb: string): string => {
  const s = optStr(v) ?? "";
  return s.length > 0 && s.length <= 64 && SLUG_RE.test(s) ? s : fb;
};
const clampStatus = (s: string | undefined, fb: OrchestrationV2TurnItemStatus = "completed"): OrchestrationV2TurnItemStatus =>
  s !== undefined && ITEM_STATUSES.has(s) ? (s as OrchestrationV2TurnItemStatus) : fb;
const clampReqKind = (k: string | undefined): ProviderRequestKind =>
  k !== undefined && REQUEST_KINDS.has(k) ? (k as ProviderRequestKind) : "permission";

const sanitizeAttachments = (items: ReadonlyArray<unknown> | undefined): Array<ChatAttachment> => {
  if (!Array.isArray(items)) return [];
  const out: Array<ChatAttachment> = [];
  for (const x of items) { const d = decodeAttachment(x); if (Option.isSome(d)) out.push(d.value); }
  return out;
};

const sanitizeModel = (raw: { readonly instanceId?: string; readonly model?: string; readonly options?: unknown } | undefined, fbInstance = "codex") => {
  const instanceId = slug(raw?.instanceId, fbInstance);
  const model = nonBlank(raw?.model, "unknown");
  const full = raw?.options != null ? { instanceId, model, options: raw.options } : { instanceId, model };
  return Option.isSome(decodeModel(full)) ? full : { instanceId, model };
};

const sanitizeNativeRef = (ref: TurnItem["nativeItemRef"]) => {
  if (!ref) return null;
  const driver = slug(ref.driver, "");
  if (driver === "") return null;
  const strength = ref.strength === "strong" || ref.strength === "weak" || ref.strength === "none" ? ref.strength : "none";
  return compact({ driver, nativeId: optNull(ref.nativeId), strength, fingerprint: optStr(ref.fingerprint), ordinal: optNonNeg(ref.ordinal) });
};

const sanitizeCmdActions = (actions: ReadonlyArray<{ readonly type: string; readonly path?: string; readonly query?: string }> | undefined) => {
  if (!Array.isArray(actions)) return undefined;
  const out: Array<Record<string, unknown>> = [];
  for (const a of actions) {
    if (out.length >= 16) break;
    const path = optStr(a.path)?.slice(0, 4096);
    if (a.type === "read" && path !== undefined) out.push({ type: "read", path });
    else if (a.type === "list") out.push(compact({ type: "list", path }));
    else if (a.type === "search") out.push(compact({ type: "search", query: optStr(a.query)?.slice(0, 1024), path }));
  }
  return out;
};

/** Maps a GOAT 2 TurnItem into a schema-validated v1 OrchestrationV2TurnItem, or null for GOAT 2-only/invalid items. */
export function projectTurnItem(item: TurnItem): OrchestrationV2TurnItem | null {
  if (!isKnownTurnItem(item) || item.type === "screen_cell" || item.type === "workspace_preparation") return null;
  const updatedAt = parseDate(item.updatedAt);
  const id = optStr(item.id);
  const threadId = optStr(item.threadId);
  if (updatedAt === null || id === undefined || threadId === undefined) return null;

  const base = {
    id, threadId, runId: optNull(item.runId), nodeId: null,
    providerThreadId: optNull(item.providerThreadId), providerTurnId: optNull(item.providerTurnId),
    nativeItemRef: sanitizeNativeRef(item.nativeItemRef), parentItemId: optNull(item.parentItemId),
    ordinal: nonNeg(item.ordinal), status: clampStatus(item.status), title: item.title ?? null,
    startedAt: parseDate(item.startedAt), completedAt: parseDate(item.completedAt), updatedAt,
  };

  let body: Record<string, unknown>;
  switch (item.type) {
    case "user_message":
      body = compact({
        type: "user_message", messageId: nonBlank(item.messageId, id), senderThreadId: optStr(item.senderThreadId),
        createdBy: ACTORS.has(item.createdBy) ? item.createdBy : "user",
        creationSource: SOURCES.has(item.creationSource) ? item.creationSource : "web",
        inputIntent: INTENTS.has(item.inputIntent) ? item.inputIntent : "turn_start",
        text: item.text, attachments: sanitizeAttachments(item.attachments),
      });
      break;
    case "assistant_message":
      body = compact({
        type: "assistant_message", phase: item.phase, delivery: item.delivery === "async" ? "async" : undefined,
        messageId: nonBlank(item.messageId, id), text: item.text,
        attachments: item.attachments !== undefined ? sanitizeAttachments(item.attachments) : undefined,
        streaming: Boolean(item.streaming),
      });
      break;
    case "reasoning":
      body = { type: "reasoning", text: item.text, streaming: Boolean(item.streaming) };
      break;
    case "proposed_plan":
      body = { type: "proposed_plan", planId: nonBlank(item.planId, id), markdown: item.markdown, streaming: Boolean(item.streaming) };
      break;
    case "todo_list":
      body = compact({
        type: "todo_list", planId: nonBlank(item.planId, id), explanation: item.explanation,
        steps: item.steps.map((s, i) => compact({
          id: nonBlank(s.id, `step-${i + 1}`), text: nonBlank(s.text, "Step"),
          status: STEP_STATUSES.has(s.status) ? s.status : "pending",
          durationAnchorAt: s.durationAnchorAt, durationMs: optNonNeg(s.durationMs),
        })),
      });
      break;
    case "user_input_request":
      body = {
        type: "user_input_request", requestId: nonBlank(item.requestId, id),
        questions: item.questions.map((q, i) => compact({
          id: nonBlank(q.id, `q-${i + 1}`), header: nonBlank(q.header, "Question"), question: nonBlank(q.question, "Please respond"),
          options: q.options.map((o, j) => {
            const label = nonBlank(o.label, `Option ${j + 1}`);
            return compact({ label, description: nonBlank(o.description, label), value: o.value, preview: o.preview });
          }),
          multiSelect: q.multiSelect, allowCustomAnswer: q.allowCustomAnswer, initialAnswer: q.initialAnswer, required: q.required,
        })),
      };
      break;
    case "approval_request":
      body = compact({
        type: "approval_request", requestId: nonBlank(item.requestId, id), requestKind: clampReqKind(item.requestKind),
        prompt: item.prompt, reason: item.reason,
        options: item.options?.filter((o) => DECISIONS.has(o.decision)).map((o) => compact({ decision: o.decision, label: nonBlank(o.label, o.decision), warning: optStr(o.warning) })),
      });
      break;
    case "file_change": {
      const fileName = nonBlank(item.fileName, "file");
      body = compact({
        type: "file_change", fileName, additions: optNonNeg(item.additions), deletions: optNonNeg(item.deletions),
        diffStr: item.diffStr, patch: item.patch, patchOmitted: item.patchOmitted,
        changes: item.changes?.map((c) => compact({ operation: nonBlank(c.operation, "modify"), path: nonBlank(c.path, fileName), oldPath: optStr(c.oldPath), fileType: optStr(c.fileType), mimeType: optStr(c.mimeType) })),
      });
      break;
    }
    case "command_execution":
      body = compact({
        type: "command_execution", input: item.input, commandActions: sanitizeCmdActions(item.commandActions),
        output: item.output, outputOmitted: item.outputOmitted, outputIndicatesFailure: item.outputIndicatesFailure,
        exitCode: typeof item.exitCode === "number" && Number.isInteger(item.exitCode) ? item.exitCode : undefined,
      });
      break;
    case "web_search":
      body = compact({
        type: "web_search", patterns: item.patterns,
        results: item.results?.map((r) => compact({ title: r.title, url: optStr(r.url), snippet: r.snippet })),
      });
      break;
    case "file_search":
      body = compact({
        type: "file_search", pattern: item.pattern,
        results: item.results?.map((r) => compact({ fileName: nonBlank(r.fileName, "file"), line: optPosInt(r.line), column: optPosInt(r.column), preview: r.preview })),
      });
      break;
    case "checkpoint":
      body = compact({
        type: "checkpoint", checkpointId: nonBlank(item.checkpointId, id), scopeId: nonBlank(item.scopeId, "scope"),
        files: item.files.map((f) => ({ path: nonBlank(f.path, "file"), kind: nonBlank(f.kind, "modified"), additions: nonNeg(f.additions), deletions: nonNeg(f.deletions) })),
        filesTotal: item.filesTotal ? { count: nonNeg(item.filesTotal.count), additions: nonNeg(item.filesTotal.additions), deletions: nonNeg(item.filesTotal.deletions) } : undefined,
      });
      break;
    case "thread_created":
      body = { type: "thread_created", targetThreadId: nonBlank(item.targetThreadId, threadId), targetRunId: optNull(item.targetRunId), targetProviderInstanceId: slug(item.targetProviderInstanceId, "unknown"), targetModel: nonBlank(item.targetModel, "unknown") };
      break;
    case "dynamic_tool":
      body = compact({ type: "dynamic_tool", toolName: optNull(item.toolName), input: item.input, output: item.output, outputOmitted: item.outputOmitted, toolSummary: optStr(item.toolSummary) });
      break;
    case "compaction":
      body = compact({ type: "compaction", driver: item.driver != null ? slug(item.driver, "unknown") : null, summary: item.summary, beforeTokenCount: optNonNeg(item.beforeTokenCount), afterTokenCount: optNonNeg(item.afterTokenCount) });
      break;
    case "handoff": {
      const hid = nonBlank(item.contextHandoffId, id);
      body = compact({
        type: "handoff", contextHandoffId: hid, fromProviderThreadIds: [], toProviderThreadId: optStr(item.providerThreadId) ?? hid,
        fromProviderInstanceIds: item.fromProviderInstanceIds.map((p) => slug(p, "unknown")),
        toProviderInstanceId: slug(item.toProviderInstanceId, "unknown"),
        fromModelSelections: item.fromModelSelections?.map((ms) => sanitizeModel(ms)), toModel: item.toModel,
        strategy: STRATEGIES.has(item.strategy) ? item.strategy : "full_thread_summary", summary: item.summary,
      });
      break;
    }
    case "system_notice":
      body = compact({ type: "system_notice", message: item.message, severity: item.severity === "info" || item.severity === "warning" ? item.severity : undefined });
      break;
    case "error": {
      const code = optNull(item.failure.code);
      body = compact({
        type: "error",
        failure: compact({
          class: FAILURE_CLASSES.has(item.failure.class) ? item.failure.class : "unknown",
          message: nonBlank(item.failure.message, "Unknown error").slice(0, 4096),
          code: code !== null ? code.slice(0, 128) : null,
          retryable: typeof item.failure.retryable === "boolean" ? item.failure.retryable : null,
          resetAt: item.failure.resetAt,
          log: typeof item.failure.log === "string" ? item.failure.log.slice(0, 6000) : undefined,
        }),
        retry: item.retry ? { attempt: posInt(item.retry.attempt), maxAttempts: item.retry.maxAttempts == null ? null : posInt(item.retry.maxAttempts), retryDelayMs: item.retry.retryDelayMs == null ? null : nonNeg(item.retry.retryDelayMs) } : undefined,
      });
      break;
    }
    case "subagent":
      body = compact({
        type: "subagent", subagentId: nonBlank(item.subagentId, id),
        origin: item.origin === "provider_native" || item.origin === "app_owned" ? item.origin : "app_owned",
        driver: slug(item.driver, "unknown"), providerInstanceId: slug(item.providerInstanceId, "unknown"),
        childThreadId: optNull(item.childThreadId), prompt: item.prompt, progress: item.progress, result: item.result ?? null,
      });
      break;
    default:
      return null;
  }

  try { return Schema.decodeUnknownSync(OrchestrationV2TurnItem)({ ...base, ...body }); } catch { return null; }
}

/** Exact UTF-16 stream append semantics matching apps/web/src/host/store.ts:129-156. */
export function appendStream(
  held: StreamBuffer | null,
  frame: { readonly offset: number; readonly text: string; readonly replace?: boolean | undefined },
): StreamBuffer | "same" | "resync" {
  if (frame.replace === true) return { base: frame.offset, text: frame.text };
  if (frame.offset === 0) {
    if (held !== null) {
      if (held.base === 0) {
        if (frame.text.length <= held.text.length && held.text.startsWith(frame.text)) return "same";
      } else if (
        frame.text.length <= held.base ||
        (frame.text.length <= held.base + held.text.length && held.text.startsWith(frame.text.slice(held.base)))
      ) return "same";
    }
    return { base: 0, text: frame.text };
  }
  const base = held?.base ?? 0;
  const text = held?.text ?? "";
  const end = base + text.length;
  if (frame.offset > end) return "resync";
  if (frame.offset + frame.text.length <= base) return "same";
  const from = Math.max(frame.offset, base);
  const shared = Math.min(end, frame.offset + frame.text.length);
  if (frame.text.slice(from - frame.offset, shared - frame.offset) !== text.slice(from - base, shared - base)) return "resync";
  if (frame.offset + frame.text.length <= end) return "same";
  return { base, text: text + frame.text.slice(end - frame.offset) };
}

/** Trims a stream to its last `max` UTF-16 units without splitting a surrogate pair. */
export function keepTail(stream: StreamBuffer, max: number): StreamBuffer {
  if (stream.text.length <= max) return stream;
  let cut = stream.text.length - max;
  const unit = stream.text.charCodeAt(cut);
  if (unit >= 0xdc00 && unit <= 0xdfff) cut += 1;
  return { base: stream.base + cut, text: stream.text.slice(cut) };
}

const isToolOutputKind = (k: ContentStreamKind | null | undefined): k is Goat2ToolOutputKind =>
  k === "command_output" || k === "file_change_output";

const mergeLines = (a: ReadonlyArray<LogLine>, b: ReadonlyArray<LogLine>): Array<LogLine> => {
  const bySeq = new Map<number, LogLine>();
  for (const l of a) bySeq.set(l.seq, l);
  for (const l of b) bySeq.set(l.seq, l);
  return [...bySeq.values()].sort((x, y) => x.seq - y.seq);
};

const newestRunId = (lines: ReadonlyArray<LogLine>): string | null => {
  for (let i = lines.length - 1; i >= 0; i--) {
    const l = lines[i];
    if (l !== undefined && l.type === "run.started") return l.runId;
  }
  return null;
};

const completesNewestRun = (lines: ReadonlyArray<LogLine>, runId: string): boolean => {
  const latest = newestRunId(lines);
  return latest === null || latest === runId;
};

const completedInNewestRun = (lines: ReadonlyArray<LogLine>, itemId: string): boolean => {
  for (let i = lines.length - 1; i >= 0; i--) {
    const l = lines[i];
    if (l === undefined) continue;
    if (l.type === "item.completed" && l.item.id === itemId) return true;
    if (l.type === "run.started") return false;
  }
  return false;
};

const reopenedNative = (item: TurnItem, lines: ReadonlyArray<LogLine>): boolean => {
  if (!isKnownTurnItem(item) || item.type !== "subagent" || item.origin !== "provider_native" || item.status !== "running") return false;
  for (let i = lines.length - 1; i >= 0; i--) {
    const l = lines[i];
    if (l === undefined || l.type !== "item.completed" || l.item.id !== item.id) continue;
    if (!isKnownTurnItem(l.item) || l.item.type !== "subagent" || l.item.origin !== "provider_native" || l.item.runId !== item.runId || l.item.driver !== item.driver || l.item.subagentId !== item.subagentId) return false;
    return Date.parse(item.updatedAt) > Date.parse(l.item.updatedAt);
  }
  return false;
};

const outputPersisted = (line: { readonly item: TurnItem; readonly blob?: unknown }): boolean =>
  typeof (line.item as { readonly output?: unknown }).output === "string" || line.blob != null;

const finishOutputs = (outputs: Readonly<Record<string, Goat2ToolOutput>>, runId: string, itemId?: string): Readonly<Record<string, Goat2ToolOutput>> => {
  const ids = (itemId === undefined ? Object.keys(outputs) : [itemId]).filter((id) => outputs[id] !== undefined && outputs[id].finishedRunId === undefined);
  if (ids.length === 0) return outputs;
  const next: Record<string, Goat2ToolOutput> = { ...outputs };
  for (const id of ids) { const entry = next[id]; if (entry !== undefined) next[id] = { ...entry, finishedRunId: runId }; }
  const finished = Object.keys(next).filter((id) => next[id]?.finishedRunId !== undefined);
  for (const id of finished.slice(0, Math.max(0, finished.length - FINISHED_OUTPUTS_KEPT))) delete next[id];
  return next;
};

const defaultMeta = (): Goat2RetainedMeta => ({
  title: "Untitled", projectId: null, cwd: "", providerInstanceId: "codex", runtimeMode: "full-access",
  modelSelection: { instanceId: "codex", model: "unknown" },
  branch: null, worktreePath: null, parentThreadId: null, relationshipToParent: null, sideChatOf: null,
  forkedFrom: null, latestAnswerExcerpt: "", pinOrderKey: null, settledOverride: null,
  createdAt: null, updatedAt: null, archivedAt: null, settledAt: null, unsettledAt: null,
  snoozedUntil: null, snoozedAt: null, lastSnoozeWakeAt: null, pinnedAt: null, autoSettleDisabledAt: null,
});

const applyLineageMeta = (
  meta: Goat2RetainedMeta,
  threadId: string,
  parent: { readonly threadId: string } | null | undefined,
  forked: { readonly threadId: string; readonly runId?: string | null } | null | undefined,
) => {
  if (parent) { meta.parentThreadId = optNull(parent.threadId); meta.relationshipToParent = meta.parentThreadId !== null ? "subagent" : null; }
  else if (forked) { meta.parentThreadId = optNull(forked.threadId); meta.relationshipToParent = meta.parentThreadId !== null ? "fork" : null; }
  meta.forkedFrom = forked?.runId ? { type: "run", threadId: nonBlank(forked.threadId, threadId), runId: nonBlank(forked.runId, "run") } : null;
};

const applyCardMeta = (meta: Goat2RetainedMeta, c: ThreadCard, threadId: string) => {
  meta.title = nonBlank(c.title, meta.title); meta.projectId = c.projectId; meta.cwd = c.engine.cwd;
  meta.providerInstanceId = slug(c.engine.providerInstanceId, meta.providerInstanceId);
  meta.modelSelection = sanitizeModel(c.engine.modelSelection, meta.providerInstanceId);
  if (RUNTIME_MODES.has(c.engine.runtimeMode)) meta.runtimeMode = c.engine.runtimeMode;
  meta.branch = optNull(c.workspace?.branch); meta.worktreePath = optNull(c.workspace?.worktreePath);
  applyLineageMeta(meta, threadId, c.parent, c.forkedFrom); meta.sideChatOf = optNull(c.sideChatOf);
  meta.latestAnswerExcerpt = c.latestAnswerExcerpt.slice(0, 160);
  if (meta.createdAt === null) meta.createdAt = parseDate(c.createdAt);
  meta.updatedAt = parseDate(c.updatedAt) ?? meta.updatedAt;
  meta.archivedAt = parseDate(c.archivedAt);
  meta.settledOverride = c.settledOverride === "settled" ? "settled" : c.settledOverride === "active" ? "active" : null;
  meta.settledAt = parseDate(c.settledAt); meta.unsettledAt = parseDate(c.unsettledAt);
  meta.snoozedUntil = parseDate(c.snoozedUntil); meta.snoozedAt = parseDate(c.snoozedAt); meta.lastSnoozeWakeAt = parseDate(c.lastSnoozeWakeAt);
  meta.pinnedAt = parseDate(c.pinnedAt); meta.pinOrderKey = optNull(c.pinOrderKey); meta.autoSettleDisabledAt = parseDate(c.autoSettleDisabledAt);
};

const applyMetaLine = (meta: Goat2RetainedMeta, line: LogLine, threadId: string): DateTime.Utc => {
  const lineAt = parseDate(line.at);
  if (lineAt !== null) { if (meta.createdAt === null) meta.createdAt = lineAt; meta.updatedAt = lineAt; }
  const at = lineAt ?? meta.updatedAt ?? FALLBACK_EPOCH;
  switch (line.type) {
    case "thread.created":
      meta.title = nonBlank(line.title, "Untitled"); meta.projectId = line.projectId; meta.cwd = line.engine.cwd;
      meta.providerInstanceId = slug(line.engine.providerInstanceId, "codex");
      meta.modelSelection = sanitizeModel(line.engine.modelSelection, meta.providerInstanceId);
      meta.runtimeMode = RUNTIME_MODES.has(line.engine.runtimeMode) ? line.engine.runtimeMode : "full-access";
      meta.branch = optNull(line.workspace?.branch); meta.worktreePath = optNull(line.workspace?.worktreePath);
      applyLineageMeta(meta, threadId, line.parent, line.forkedFrom); meta.sideChatOf = optNull(line.sideChatOf); meta.createdAt = at;
      break;
    case "checkpoint":
      applyCardMeta(meta, line.card, threadId);
      break;
    case "thread.changed":
      if (line.title !== undefined) meta.title = nonBlank(line.title, meta.title);
      if (line.providerInstanceId !== undefined) meta.providerInstanceId = slug(line.providerInstanceId, meta.providerInstanceId);
      if (line.modelSelection !== undefined) meta.modelSelection = sanitizeModel(line.modelSelection, meta.providerInstanceId);
      if (line.runtimeMode !== undefined && RUNTIME_MODES.has(line.runtimeMode)) meta.runtimeMode = line.runtimeMode;
      if (line.workspace !== undefined) { meta.branch = optNull(line.workspace?.branch); meta.worktreePath = optNull(line.workspace?.worktreePath); }
      if (line.archivedAt !== undefined) meta.archivedAt = parseDate(line.archivedAt);
      if (line.pinnedAt !== undefined) meta.pinnedAt = parseDate(line.pinnedAt);
      if (line.pinOrderKey !== undefined) meta.pinOrderKey = optNull(line.pinOrderKey);
      if (line.snoozedUntil !== undefined) meta.snoozedUntil = parseDate(line.snoozedUntil);
      if (line.snoozedAt !== undefined) meta.snoozedAt = parseDate(line.snoozedAt);
      if (line.lastSnoozeWakeAt !== undefined) meta.lastSnoozeWakeAt = parseDate(line.lastSnoozeWakeAt);
      if (line.settledAt !== undefined) meta.settledAt = parseDate(line.settledAt);
      if (line.unsettledAt !== undefined) meta.unsettledAt = parseDate(line.unsettledAt);
      if (line.settledOverride !== undefined) meta.settledOverride = line.settledOverride === "settled" ? "settled" : line.settledOverride === "active" ? "active" : null;
      if (line.autoSettleDisabledAt !== undefined) meta.autoSettleDisabledAt = parseDate(line.autoSettleDisabledAt);
      if (line.forkedFrom !== undefined) meta.forkedFrom = line.forkedFrom?.runId ? { type: "run", threadId: nonBlank(line.forkedFrom.threadId, threadId), runId: nonBlank(line.forkedFrom.runId, "run") } : null;
      break;
    case "provider.switched":
      meta.providerInstanceId = slug(line.providerInstanceId, meta.providerInstanceId);
      meta.modelSelection = sanitizeModel(line.modelSelection, meta.providerInstanceId);
      break;
    case "item.completed":
      if (isKnownTurnItem(line.item) && line.item.type === "assistant_message" && line.item.text.length > 0) meta.latestAnswerExcerpt = line.item.text.slice(0, 160);
      break;
  }
  return at;
};

const capLines = (
  lines: ReadonlyArray<LogLine>,
  retainedMeta: Goat2RetainedMeta | undefined,
  threadId: string,
): { readonly lines: ReadonlyArray<LogLine>; readonly evicted: boolean; readonly retainedMeta: Goat2RetainedMeta | undefined } => {
  if (lines.length <= MAX_IN_MEMORY_THREAD_LINES) return { lines, evicted: false, retainedMeta };
  const cut = lines.length - MAX_IN_MEMORY_THREAD_LINES;
  const nextMeta = retainedMeta !== undefined ? { ...retainedMeta } : defaultMeta();
  const tid = nonBlank(threadId, "thread");
  for (let i = 0; i < cut; i++) {
    const evictedLine = lines[i];
    if (evictedLine !== undefined) applyMetaLine(nextMeta, evictedLine, tid);
  }
  return { lines: lines.slice(cut), evicted: true, retainedMeta: nextMeta };
};

export function hasEarlierThreadHistory(state: Goat2ThreadState): boolean {
  return state.hasOlder && state.oldestSeq !== null && state.oldestSeq > 1 && state.lines.length < MAX_IN_MEMORY_THREAD_LINES;
}

export function hasVisibleTimelineContent(state: Goat2ThreadState): boolean {
  if ((state.checkpointFold?.openRequests.length ?? 0) > 0) return true;
  if (Object.keys(state.running).length > 0 || Object.keys(state.streaming).length > 0 || Object.keys(state.toolOutput).length > 0) return true;
  return state.lines.some((l) => l.type === "item.completed" || l.type === "input.accepted" || l.type === "request.opened");
}

export function emptyThreadState(threadId: string): Goat2ThreadState {
  return { threadId, caughtUp: false, cursor: null, lines: [], oldestSeq: null, hasOlder: false, checkpointCard: null, checkpointFold: null, streaming: {}, streamKinds: {}, running: {}, toolOutput: {}, usage: null, resetCount: 0 };
}

export function applyThreadReset(state: Goat2ThreadState, frame: FrameOf<HostFrame, "thread_reset">): Goat2ThreadState {
  return frame.threadId !== state.threadId ? state : { ...emptyThreadState(state.threadId), resetCount: state.resetCount + 1 };
}

export function applyThreadEvent(state: Goat2ThreadState, frame: FrameOf<HostFrame, "thread_event">): Goat2ThreadState {
  if (frame.threadId !== state.threadId) return state;
  const line = frame.line;
  const last = state.lines[state.lines.length - 1];
  const merged = last === undefined || line.seq > last.seq ? [...state.lines, line] : mergeLines(state.lines, [line]);
  const capped = capLines(merged, state.retainedMeta, state.threadId);
  const lines = capped.lines;
  const oldestSeq = lines[0]?.seq ?? null;
  const lateFinish = line.type === "run.finished" && (newestRunId(state.lines) ?? line.runId) !== line.runId;
  const cursor = state.cursor !== null && line.seq > state.cursor.seq ? { epoch: state.cursor.epoch, seq: line.seq } : state.cursor;
  let { hasOlder, checkpointCard, checkpointFold, running, streaming, streamKinds, toolOutput } = state;
  if (state.lines.length === 0 && line.seq > 1) hasOlder = true;
  if (capped.evicted) hasOlder = true;

  if (line.type === "checkpoint") {
    checkpointCard = line.card;
    checkpointFold = line.fold;
  } else if (line.type === "item.completed") {
    const started = running[line.item.id];
    if (started !== undefined && (started.runId ?? line.runId) === line.runId) {
      const { [line.item.id]: _r, ...rest } = running;
      running = rest;
    }
    if (completesNewestRun(lines, line.runId)) {
      if (streaming[line.item.id] !== undefined) {
        const { [line.item.id]: _s, ...rs } = streaming;
        const { [line.item.id]: _k, ...rk } = streamKinds;
        streaming = rs;
        streamKinds = rk;
      }
      if (toolOutput[line.item.id] !== undefined) {
        if (outputPersisted(line)) { const { [line.item.id]: _o, ...ro } = toolOutput; toolOutput = ro; }
        else toolOutput = finishOutputs(toolOutput, line.runId, line.item.id);
      }
    }
  } else if (line.type === "run.finished") {
    const kept: Record<string, TurnItem> = {};
    let dropped = false;
    for (const [id, s] of Object.entries(running)) {
      if (s.runId !== line.runId || reopenedNative(s, lines)) kept[id] = s;
      else dropped = true;
    }
    if (dropped) running = kept;
    if (!lateFinish) {
      if (Object.keys(streaming).length > 0) streaming = {};
      if (Object.keys(streamKinds).length > 0) streamKinds = {};
      toolOutput = finishOutputs(toolOutput, line.runId);
    }
  }
  return { ...state, cursor, lines, oldestSeq, hasOlder, ...(capped.retainedMeta !== undefined ? { retainedMeta: capped.retainedMeta } : {}), checkpointCard, checkpointFold, running, streaming, streamKinds, toolOutput };
}

export function applyThreadCaughtUp(state: Goat2ThreadState, frame: FrameOf<HostFrame, "thread_caught_up">): Goat2ThreadState {
  return frame.threadId !== state.threadId ? state : { ...state, caughtUp: true, cursor: frame.cursor };
}

export function applyItemStarted(state: Goat2ThreadState, frame: FrameOf<HostFrame, "item_started">): Goat2ThreadState {
  if (frame.threadId !== state.threadId) return state;
  const done = state.lines.some((l) => l.type === "item.completed" && l.item.id === frame.item.id && (frame.item.runId === null || l.runId === frame.item.runId));
  if (done && !reopenedNative(frame.item, state.lines)) return state;
  return { ...state, running: { ...state.running, [frame.item.id]: frame.item } };
}

export function applyTextAppend(
  state: Goat2ThreadState,
  frame: FrameOf<HostFrame, "text_append">,
): { readonly state: Goat2ThreadState; readonly needsResync: boolean; readonly changed: boolean } {
  if (frame.threadId !== state.threadId) return { state, needsResync: false, changed: false };
  let output = state.toolOutput[frame.itemId];
  if (output?.finishedRunId !== undefined) {
    if (newestRunId(state.lines) === output.finishedRunId || completedInNewestRun(state.lines, frame.itemId)) return { state, needsResync: false, changed: false };
    output = undefined;
  }
  if (output !== undefined || isToolOutputKind(frame.streamKind)) {
    if (output === undefined && completedInNewestRun(state.lines, frame.itemId)) return { state, needsResync: false, changed: false };
    const next = appendStream(output !== undefined ? { base: output.base ?? 0, text: output.text } : null, frame);
    if (next === "resync") return { state, needsResync: true, changed: false };
    if (next === "same") return { state, needsResync: false, changed: false };
    const kind: Goat2ToolOutputKind = output?.kind ?? (isToolOutputKind(frame.streamKind) ? frame.streamKind : "command_output");
    const kept = kind === "command_output" ? keepTail(next, COMMAND_OUTPUT_TAIL_UTF16) : next;
    const rev = (output?.rev ?? 0) + (output !== undefined && (frame.replace === true || frame.offset === 0) ? 1 : 0);
    const val: Goat2ToolOutput = { kind, text: kept.text, ...(kept.base > 0 ? { base: kept.base } : {}), ...(rev > 0 ? { rev } : {}) };
    return { state: { ...state, toolOutput: { ...state.toolOutput, [frame.itemId]: val } }, needsResync: false, changed: true };
  }
  const have = state.streaming[frame.itemId];
  if (have === undefined && completedInNewestRun(state.lines, frame.itemId)) return { state, needsResync: false, changed: false };
  const next = appendStream(have === undefined ? null : { base: 0, text: have }, { text: frame.text, replace: frame.replace, offset: frame.replace === true ? 0 : frame.offset });
  if (next === "resync") return { state, needsResync: true, changed: false };
  if (next === "same") return { state, needsResync: false, changed: false };
  const kind = state.streamKinds[frame.itemId] ?? frame.streamKind ?? "assistant_text";
  return {
    state: { ...state, streaming: { ...state.streaming, [frame.itemId]: next.text }, streamKinds: { ...state.streamKinds, [frame.itemId]: kind } },
    needsResync: false, changed: true,
  };
}

export function applyThreadPage(state: Goat2ThreadState, frame: FrameOf<HostFrame, "page">): Goat2ThreadState {
  if (frame.threadId !== state.threadId) return state;
  const merged = mergeLines(frame.lines, state.lines);
  const capped = capLines(merged, state.retainedMeta, state.threadId);
  const lines = capped.lines;
  const oldestSeq = lines[0]?.seq ?? null;
  let { checkpointCard, checkpointFold } = state;
  if (checkpointCard === null) {
    for (let i = merged.length - 1; i >= 0; i--) {
      const l = merged[i];
      if (l !== undefined && l.type === "checkpoint") { checkpointCard = l.card; checkpointFold = l.fold; break; }
    }
  }
  return { ...state, lines, oldestSeq, hasOlder: frame.hasMore || capped.evicted, ...(capped.retainedMeta !== undefined ? { retainedMeta: capped.retainedMeta } : {}), checkpointCard, checkpointFold };
}

export function applyThreadUsage(state: Goat2ThreadState, frame: FrameOf<HostFrame, "thread_usage">): Goat2ThreadState {
  return frame.threadId !== state.threadId ? state : { ...state, usage: { usage: frame.usage, updatedAt: frame.updatedAt } };
}

interface RunDraft {
  readonly id: string; userMessageId: string; providerInstanceId: string;
  modelSelection: { readonly instanceId: string; readonly model: string; readonly options?: unknown };
  status: OrchestrationV2RunStatus; requestedAt: DateTime.Utc; startedAt: DateTime.Utc | null; completedAt: DateTime.Utc | null;
}
interface InputDraft {
  readonly seq: number; readonly inputId: string; text: string; readonly at: DateTime.Utc;
  readonly createdBy: string; readonly creationSource: string; readonly senderThreadId?: string;
  readonly attachments: Array<ChatAttachment>; cancelled: boolean; runId: string | null;
}
interface RequestDraft {
  readonly opened: RequestOpened; readonly createdAt: DateTime.Utc;
  status: "pending" | "resolved" | "expired" | "cancelled"; resolvedAt: DateTime.Utc | null;
  decision?: ProviderApprovalDecision; feedback?: string; answers?: Record<string, unknown>;
}

const mapRunOutcome = (o: string): OrchestrationV2RunStatus =>
  o === "failed" ? "failed" : o === "interrupted" || o === "unknown" ? "interrupted" : "completed";

const mapReqKind = (k: string, item: TurnItem | undefined): ProviderRequestKind | "user_input" | "auth_refresh" | null =>
  k === "approval" ? (item !== undefined && isKnownTurnItem(item) && item.type === "approval_request" ? clampReqKind(item.requestKind) : "permission")
    : k === "question" || k === "decision" ? "user_input"
    : k === "signin" ? "auth_refresh" : null;

const overlayOutput = (item: OrchestrationV2TurnItem, out: Goat2ToolOutput | undefined): OrchestrationV2TurnItem =>
  out === undefined ? item
    : item.type === "command_execution" && out.kind === "command_output" && item.output === undefined ? { ...item, output: out.text, outputOmitted: undefined }
    : item.type === "file_change" && out.kind === "file_change_output" && item.diffStr === undefined ? { ...item, diffStr: out.text } : item;

const makeBaseItem = (id: string, threadId: string, runId: string | null, ordinal: number, status: OrchestrationV2TurnItemStatus, startedAt: DateTime.Utc, completedAt: DateTime.Utc | null, updatedAt: DateTime.Utc, title: string | null = null) => ({
  id, threadId, runId, nodeId: null, providerThreadId: null, providerTurnId: null, nativeItemRef: null, parentItemId: null,
  ordinal, status, title, startedAt, completedAt, updatedAt,
});

/** Projects a GOAT 2 thread state into a schema-validated v1 OrchestrationV2ThreadProjection. */
export function projectGoat2Thread(state: Goat2ThreadState): OrchestrationV2ThreadProjection {
  const threadId = nonBlank(state.threadId, "thread");
  const meta: Goat2RetainedMeta = state.retainedMeta !== undefined ? { ...state.retainedMeta } : defaultMeta();
  let latestUsage: Goat2TokenUsage | undefined = state.usage?.usage;

  if (state.checkpointCard !== null && !state.lines.some((l) => l.type === "checkpoint")) {
    if (state.retainedMeta === undefined) applyCardMeta(meta, state.checkpointCard, threadId);
    if (latestUsage === undefined && state.checkpointCard.contextUsage !== undefined) latestUsage = state.checkpointCard.contextUsage;
  }

  const runs = new Map<string, RunDraft>();
  const inputs = new Map<string, InputDraft>();
  const requests = new Map<string, RequestDraft>();
  const completedByKey = new Map<string, { readonly seq: number; readonly runId: string; readonly item: TurnItem }>();
  const coveredUserInputIds = new Set<string>();

  for (const line of state.lines) {
    const at = applyMetaLine(meta, line, threadId);
    switch (line.type) {
      case "checkpoint":
        if (latestUsage === undefined && line.card.contextUsage !== undefined) latestUsage = line.card.contextUsage;
        if (line.fold.activeRunId !== null && !runs.has(line.fold.activeRunId)) {
          const st = parseDate(line.fold.activeRunStartedAt) ?? at;
          runs.set(line.fold.activeRunId, { id: line.fold.activeRunId, userMessageId: line.fold.activeRunInputIds[0] ?? line.fold.activeRunId, providerInstanceId: meta.providerInstanceId, modelSelection: meta.modelSelection, status: "running", requestedAt: st, startedAt: st, completedAt: null });
        }
        for (const req of line.fold.openRequests) if (!requests.has(req.requestId)) requests.set(req.requestId, { opened: req, createdAt: parseDate(req.openedAt) ?? at, status: "pending", resolvedAt: null });
        break;
      case "thread.created":
      case "thread.changed":
      case "provider.switched":
        break;
      case "input.accepted": {
        const sender = optStr(line.senderThreadId) ?? (line.from.kind === "child" ? optStr(line.from.threadId) : undefined);
        inputs.set(line.inputId, {
          seq: line.seq, inputId: line.inputId, text: line.text, at,
          createdBy: line.createdBy !== undefined && ACTORS.has(line.createdBy) ? line.createdBy : line.from.kind === "system" ? "system" : line.from.kind === "child" ? "agent" : "user",
          creationSource: line.creationSource !== undefined && SOURCES.has(line.creationSource) ? line.creationSource : "web",
          ...(sender !== undefined ? { senderThreadId: sender } : {}), attachments: sanitizeAttachments(line.attachments), cancelled: false, runId: null,
        });
        break;
      }
      case "input.changed": {
        const inp = inputs.get(line.inputId);
        if (inp !== undefined) { if (line.text !== undefined) inp.text = line.text; if (line.cancelled === true) inp.cancelled = true; }
        break;
      }
      case "input.delivered": {
        const inp = inputs.get(line.inputId);
        if (inp !== undefined && line.outcome === "accepted") inp.runId = line.runId;
        break;
      }
      case "input.steering": { const inp = inputs.get(line.inputId); if (inp !== undefined) inp.runId = line.runId; break; }
      case "run.started": {
        const firstId = line.inputIds[0];
        const firstInp = firstId !== undefined ? inputs.get(firstId) : undefined;
        for (const id of line.inputIds) { const inp = inputs.get(id); if (inp !== undefined) inp.runId = line.runId; }
        runs.set(line.runId, { id: line.runId, userMessageId: firstId ?? line.runId, providerInstanceId: meta.providerInstanceId, modelSelection: meta.modelSelection, status: "running", requestedAt: firstInp?.at ?? at, startedAt: at, completedAt: null });
        break;
      }
      case "run.finished": {
        const ex = runs.get(line.runId);
        const st = mapRunOutcome(line.outcome);
        if (ex !== undefined) { ex.status = st; ex.completedAt = at; }
        else runs.set(line.runId, { id: line.runId, userMessageId: line.runId, providerInstanceId: meta.providerInstanceId, modelSelection: meta.modelSelection, status: st, requestedAt: at, startedAt: at, completedAt: at });
        if (state.usage === null && line.tokenUsage !== undefined) latestUsage = line.tokenUsage;
        break;
      }
      case "item.completed": {
        const key = `${line.runId}\u0000${line.item.id}`;
        const prev = completedByKey.get(key);
        completedByKey.set(key, { seq: prev?.seq ?? line.seq, runId: line.runId, item: line.item });
        if (isKnownTurnItem(line.item)) {
          if (line.item.type === "assistant_message" && line.item.text.length > 0) meta.latestAnswerExcerpt = line.item.text.slice(0, 160);
          if (line.item.type === "user_message") { coveredUserInputIds.add(line.item.messageId); coveredUserInputIds.add(line.item.id); }
        }
        break;
      }
      case "request.opened":
        requests.set(line.requestId, { opened: line, createdAt: parseDate(line.openedAt) ?? at, status: "pending", resolvedAt: null });
        break;
      case "request.resolved": {
        const req = requests.get(line.requestId);
        if (req !== undefined) {
          req.status = line.outcome === "expired" ? "expired" : line.outcome === "cancel" || line.outcome === "withdrawn" || line.outcome === "dropped" ? "cancelled" : "resolved";
          req.resolvedAt = at;
          if (DECISIONS.has(line.outcome)) req.decision = line.outcome as ProviderApprovalDecision;
          if (line.text !== undefined) req.feedback = line.text;
          if (line.answers !== undefined) req.answers = line.answers;
        }
        break;
      }
      case "run.accepted": case "child.started": case "child.reported": case "user.notified": break;
    }
  }

  const effectiveUpdatedAt = meta.updatedAt ?? meta.createdAt ?? FALLBACK_EPOCH;
  const effectiveCreatedAt = meta.createdAt ?? effectiveUpdatedAt;
  const latestRunId = newestRunId(state.lines) ?? state.checkpointFold?.activeRunId ?? null;
  const activeRun = latestRunId !== null ? runs.get(latestRunId) : undefined;
  const activeRunId = activeRun !== undefined && (activeRun.status === "running" || activeRun.status === "waiting") ? activeRun.id : null;

  const projectedItems: Array<{ readonly item: OrchestrationV2TurnItem; readonly synthetic: boolean }> = [];
  const usedIds = new Set<string>();
  let maxOrdinal = -1;
  const allocId = (rawId: string, runId: string | null): string => {
    const clean = nonBlank(rawId, "item");
    const chosen = !usedIds.has(clean) ? clean : runId !== null ? encodeScopedTurnItemId(runId, clean) : `${clean}:${usedIds.size + 1}`;
    usedIds.add(chosen);
    return chosen;
  };

  type SeqEntry = { readonly kind: "completed"; readonly seq: number; readonly runId: string; readonly item: TurnItem } | { readonly kind: "input"; readonly seq: number; readonly input: InputDraft };
  const timeline: Array<SeqEntry> = [...[...completedByKey.values()].map((e) => ({ kind: "completed" as const, ...e })), ...[...inputs.values()].filter((i) => !i.cancelled && !coveredUserInputIds.has(i.inputId)).map((input) => ({ kind: "input" as const, seq: input.seq, input }))].sort((a, b) => a.seq - b.seq);

  for (const entry of timeline) {
    if (entry.kind === "completed") {
      const targetId = allocId(entry.item.id, entry.runId);
      const projected = projectTurnItem(targetId === entry.item.id ? entry.item : { ...entry.item, id: targetId });
      if (projected === null) continue;
      const out = state.toolOutput[entry.item.id];
      const outMatches = out !== undefined && (out.finishedRunId === entry.runId || (out.finishedRunId === undefined && entry.runId === latestRunId));
      let item = outMatches ? overlayOutput(projected, out) : projected;
      if ((item.type === "approval_request" || item.type === "user_input_request") && (item.status === "waiting" || item.status === "running")) {
        const req = requests.get(item.requestId);
        if (req !== undefined && req.status !== "pending") item = { ...item, status: req.status === "resolved" ? "completed" : "cancelled" };
      }
      if (item.ordinal > maxOrdinal) maxOrdinal = item.ordinal;
      projectedItems.push({ item, synthetic: false });
    } else {
      const { input } = entry;
      const itemId = allocId(input.inputId, input.runId);
      maxOrdinal += 1;
      const decoded = Schema.decodeUnknownOption(OrchestrationV2TurnItem)(compact({
        ...makeBaseItem(itemId, threadId, input.runId, maxOrdinal, "completed", input.at, input.at, input.at),
        type: "user_message", createdBy: input.createdBy, creationSource: input.creationSource, messageId: input.inputId,
        senderThreadId: input.senderThreadId, inputIntent: "turn_start", text: input.text, attachments: input.attachments,
      }));
      if (Option.isSome(decoded)) projectedItems.push({ item: decoded.value, synthetic: true });
    }
  }

  const handledStreaming = new Set<string>();
  const handledOutputs = new Set<string>();
  for (const [rawId, rItem] of Object.entries(state.running)) {
    const targetId = allocId(rawId, rItem.runId ?? activeRunId);
    const liveText = state.streaming[rawId];
    let enriched: TurnItem = targetId === rItem.id ? rItem : { ...rItem, id: targetId };
    if (liveText !== undefined && isKnownTurnItem(enriched)) {
      if (enriched.type === "assistant_message" || enriched.type === "reasoning") { enriched = { ...enriched, text: liveText, streaming: true }; handledStreaming.add(rawId); }
      else if (enriched.type === "proposed_plan") { enriched = { ...enriched, markdown: liveText, streaming: true }; handledStreaming.add(rawId); }
    }
    const projected = projectTurnItem(enriched);
    if (projected === null) continue;
    const out = state.toolOutput[rawId];
    const item = out !== undefined && out.finishedRunId === undefined ? overlayOutput(projected, out) : projected;
    if (out !== undefined && out.finishedRunId === undefined) handledOutputs.add(rawId);
    if (item.ordinal > maxOrdinal) maxOrdinal = item.ordinal;
    projectedItems.push({ item, synthetic: false });
  }

  for (const [rawId, text] of Object.entries(state.streaming)) {
    if (handledStreaming.has(rawId)) continue;
    const kind = state.streamKinds[rawId] ?? "assistant_text";
    const itemId = allocId(rawId, activeRunId);
    maxOrdinal += 1;
    const base = makeBaseItem(itemId, threadId, activeRunId, maxOrdinal, "running", activeRun?.startedAt ?? effectiveUpdatedAt, null, effectiveUpdatedAt);
    const raw = kind === "reasoning_text" || kind === "reasoning_summary_text" ? { ...base, type: "reasoning", text, streaming: true }
      : kind === "plan_text" ? { ...base, type: "proposed_plan", planId: itemId, markdown: text, streaming: true }
      : { ...base, type: "assistant_message", messageId: itemId, text, streaming: true };
    const decoded = Schema.decodeUnknownOption(OrchestrationV2TurnItem)(raw);
    if (Option.isSome(decoded)) projectedItems.push({ item: decoded.value, synthetic: false });
  }

  for (const [rawId, out] of Object.entries(state.toolOutput)) {
    if (out.finishedRunId !== undefined || handledOutputs.has(rawId)) continue;
    const itemId = allocId(rawId, activeRunId);
    maxOrdinal += 1;
    const base = makeBaseItem(itemId, threadId, activeRunId, maxOrdinal, "running", activeRun?.startedAt ?? effectiveUpdatedAt, null, effectiveUpdatedAt);
    const decoded = Schema.decodeUnknownOption(OrchestrationV2TurnItem)(out.kind === "file_change_output" ? { ...base, type: "file_change", fileName: "file", diffStr: out.text } : { ...base, type: "command_execution", input: "", output: out.text });
    if (Option.isSome(decoded)) projectedItems.push({ item: decoded.value, synthetic: false });
  }

  const runtimeRequests: Array<Record<string, unknown>> = [];
  const requestCards = new Map<string, string>();
  for (const { item } of projectedItems) if (item.type === "approval_request" || item.type === "user_input_request") requestCards.set(item.requestId, item.type);
  for (const req of requests.values()) {
    const kind = mapReqKind(req.opened.kind, req.opened.item);
    if (kind === null) continue;
    if (req.status === "pending" && activeRun !== undefined && activeRun.status === "running") activeRun.status = "waiting";
    runtimeRequests.push(compact({
      id: nonBlank(req.opened.requestId, "request"), nodeId: nonBlank(req.opened.itemId ?? req.opened.requestId, "request"),
      providerTurnId: null, nativeRequestRef: null, kind, status: req.status,
      responseCapability: req.status === "pending" ? { type: "live", providerSessionId: "goat2", supportsFeedback: true } : { type: "message" },
      createdAt: req.createdAt, resolvedAt: req.resolvedAt, decision: req.decision, feedback: req.feedback, answers: req.answers,
    }));
    if (req.status === "pending" && kind !== "auth_refresh") {
      const expected = kind === "user_input" ? "user_input_request" : "approval_request";
      if (requestCards.get(req.opened.requestId) !== expected) {
        let card: OrchestrationV2TurnItem | null = null;
        if (req.opened.item !== undefined) {
          const p = projectTurnItem({ ...req.opened.item, id: allocId(req.opened.item.id, req.opened.runId) });
          if (p !== null && p.type === expected) card = p;
        }
        if (card === null) {
          const cardId = allocId(req.opened.itemId ?? `req-${req.opened.requestId}`, req.opened.runId);
          maxOrdinal += 1;
          const base = makeBaseItem(cardId, threadId, optNull(req.opened.runId), maxOrdinal, "waiting", req.createdAt, null, req.createdAt, optNull(req.opened.summary));
          const isDecision = req.opened.kind === "decision";
          const raw = expected === "user_input_request"
            ? {
                ...base, type: "user_input_request", requestId: nonBlank(req.opened.requestId, cardId),
                questions: isDecision
                  ? [{
                      id: GOAT2_DECISION_QUESTION_ID,
                      header: nonBlank(req.opened.summary, "Decision"),
                      question: nonBlank(req.opened.context ?? req.opened.summary, "Please choose an option"),
                      options: (req.opened.options ?? []).map((o, idx) => { const l = nonBlank(o.label, o.id || `Option ${idx + 1}`); return { label: l, description: nonBlank(o.consequence, l), value: o.id }; }),
                      allowCustomAnswer: false,
                    }]
                  : req.opened.options && req.opened.options.length > 0
                    ? [{ id: "response", header: nonBlank(req.opened.summary, "Question"), question: nonBlank(req.opened.context ?? req.opened.summary, "Please choose an option"), options: req.opened.options.map((o, idx) => { const l = nonBlank(o.label, o.id || `Option ${idx + 1}`); return { label: l, description: nonBlank(o.consequence, l), value: o.id }; }) }]
                    : [{ id: "response", header: nonBlank(req.opened.summary, "Question"), question: nonBlank(req.opened.context ?? req.opened.summary, "Please respond"), options: [], allowCustomAnswer: true }],
              }
            : compact({ ...base, type: "approval_request", requestId: nonBlank(req.opened.requestId, cardId), requestKind: clampReqKind(kind), prompt: req.opened.summary, reason: req.opened.context });
          const decoded = Schema.decodeUnknownOption(OrchestrationV2TurnItem)(raw);
          if (Option.isSome(decoded)) card = decoded.value;
        }
        if (card !== null) { requestCards.set(req.opened.requestId, expected); projectedItems.push({ item: card, synthetic: true }); }
      }
    }
  }

  const messages: Array<Record<string, unknown>> = [];
  const seenMsgIds = new Set<string>();
  for (const { item } of projectedItems) {
    if (item.type !== "user_message" && item.type !== "assistant_message") continue;
    const msgId = seenMsgIds.has(item.messageId) ? item.id : item.messageId;
    seenMsgIds.add(msgId);
    messages.push(item.type === "user_message"
      ? compact({ id: msgId, threadId, runId: item.runId, nodeId: null, role: "user", text: item.text, attachments: item.attachments, streaming: false, createdBy: item.createdBy, creationSource: item.creationSource, senderThreadId: item.senderThreadId, createdAt: item.startedAt ?? item.updatedAt, updatedAt: item.updatedAt })
      : { id: msgId, threadId, runId: item.runId, nodeId: null, role: "assistant", text: item.text, attachments: item.attachments ?? [], streaming: item.streaming, createdBy: "agent", creationSource: "provider", createdAt: item.startedAt ?? item.updatedAt, updatedAt: item.updatedAt });
  }

  const decodedUsage = latestUsage !== undefined ? decodeUsage(latestUsage) : Option.none();
  const providerThreadId = Option.isSome(decodedUsage) ? `${threadId}:provider` : null;
  const providerThreads = Option.isSome(decodedUsage) && providerThreadId !== null
    ? [{ id: providerThreadId, driver: meta.providerInstanceId, providerInstanceId: meta.providerInstanceId, providerSessionId: null, appThreadId: threadId, ownerNodeId: null, nativeThreadRef: null, nativeConversationHeadRef: null, status: activeRunId !== null ? "active" : "idle", firstRunOrdinal: runs.size > 0 ? 1 : null, lastRunOrdinal: runs.size > 0 ? runs.size : null, handoffIds: [], forkedFrom: null, pendingBackgroundTasks: [], contextUsage: decodedUsage.value, nativeMetadata: null, goal: null, createdAt: effectiveCreatedAt, updatedAt: parseDate(state.usage?.updatedAt) ?? effectiveUpdatedAt }]
    : [];

  return Schema.decodeUnknownSync(OrchestrationV2ThreadProjection)({
    thread: {
      createdBy: "user", creationSource: "web", id: threadId, projectId: meta.projectId ?? `${FOLDER_PREFIX}${meta.cwd}`,
      title: meta.title, providerInstanceId: meta.providerInstanceId, modelSelection: meta.modelSelection,
      runtimeMode: meta.runtimeMode, interactionMode: "default", branch: meta.branch, worktreePath: meta.worktreePath,
      activeProviderThreadId: providerThreadId,
      lineage: { parentThreadId: meta.parentThreadId, relationshipToParent: meta.relationshipToParent, rootThreadId: meta.parentThreadId ?? threadId },
      latestAnswerExcerpt: meta.latestAnswerExcerpt, sideChatOf: meta.sideChatOf, forkedFrom: meta.forkedFrom,
      createdAt: effectiveCreatedAt, updatedAt: effectiveUpdatedAt, archivedAt: meta.archivedAt,
      settledOverride: meta.settledOverride, settledAt: meta.settledAt, unsettledAt: meta.unsettledAt,
      snoozedUntil: meta.snoozedUntil, snoozedAt: meta.snoozedAt, lastSnoozeWakeAt: meta.lastSnoozeWakeAt,
      pinnedAt: meta.pinnedAt, pinOrderKey: meta.pinOrderKey, autoSettleDisabledAt: meta.autoSettleDisabledAt,
      lastVisitedAt: null, deletedAt: null,
    },
    runs: [...runs.values()].map((r, i) => ({
      id: nonBlank(r.id, `run-${i + 1}`), threadId, ordinal: i + 1, providerInstanceId: r.providerInstanceId,
      modelSelection: r.modelSelection, providerThreadId, userMessageId: nonBlank(r.userMessageId, r.id),
      rootNodeId: null, activeAttemptId: null, status: r.status, requestedAt: r.requestedAt,
      startedAt: r.startedAt, completedAt: r.completedAt, checkpointId: null, contextHandoffId: null,
    })),
    attempts: [], nodes: [], subagents: [], providerSessions: [], providerThreads, providerTurns: [],
    runtimeRequests, messages, plans: [],
    turnItems: projectedItems.map((e) => e.item),
    checkpointScopes: [], checkpoints: [], contextHandoffs: [], contextTransfers: [],
    visibleTurnItems: projectedItems.map((e, position) => ({ position, visibility: e.synthetic ? "synthetic" : "local", sourceThreadId: threadId, sourceItemId: e.item.id, item: e.item })),
    updatedAt: effectiveUpdatedAt,
  });
}
