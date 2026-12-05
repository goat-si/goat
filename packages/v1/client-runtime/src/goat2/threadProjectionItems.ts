import {
  ChatAttachment,
  ModelSelection,
  OrchestrationV2TurnItem,
  type OrchestrationV2ProviderFailureClass,
  type OrchestrationV2TurnItemStatus,
  type ProviderApprovalDecision,
  type ProviderRequestKind,
} from "@goat/contracts";
import { isKnownTurnItem, type TurnItem } from "@goat2/contracts-rs";
import * as DateTime from "effect/DateTime";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import {
  projectScreenCellItem,
  projectWorkspacePreparationItem,
} from "./threadProjectionDetails.ts";

const SLUG_RE = /^[a-zA-Z][a-zA-Z0-9_-]*$/;

const ITEM_STATUSES: ReadonlySet<string> = new Set<OrchestrationV2TurnItemStatus>([
  "idle",
  "pending",
  "running",
  "waiting",
  "completed",
  "failed",
  "cancelled",
  "interrupted",
]);
const REQUEST_KINDS: ReadonlySet<string> = new Set<ProviderRequestKind>([
  "command",
  "file-read",
  "file-change",
  "mcp-elicitation",
  "permission",
]);
const DECISIONS: ReadonlySet<string> = new Set<ProviderApprovalDecision>([
  "accept",
  "acceptForSession",
  "acceptAlways",
  "decline",
  "cancel",
]);
const FAILURE_CLASSES: ReadonlySet<string> = new Set<OrchestrationV2ProviderFailureClass>([
  "usage_limit",
  "provider_error",
  "transport_error",
  "permission_error",
  "validation_error",
  "unknown",
]);
const ACTORS: ReadonlySet<string> = new Set(["user", "agent", "system"]);
const SOURCES: ReadonlySet<string> = new Set(["web", "mobile", "mcp", "provider", "server"]);
const INTENTS: ReadonlySet<string> = new Set([
  "turn_start",
  "queued_turn",
  "steer",
  "promoted_queued_to_steer",
]);
const STEP_STATUSES: ReadonlySet<string> = new Set(["pending", "running", "completed"]);
const STRATEGIES: ReadonlySet<string> = new Set([
  "delta_since_target_last_seen",
  "fork_delta_summary",
  "full_thread_summary",
  "checkpoint_summary",
  "manual_context",
]);

const decodeAttachment = Schema.decodeUnknownOption(ChatAttachment);
const decodeModel = Schema.decodeUnknownOption(ModelSelection);

const compact = (obj: Record<string, unknown>): Record<string, unknown> => {
  const out: Record<string, unknown> = {};
  for (const [k, v] of Object.entries(obj)) if (v !== undefined) out[k] = v;
  return out;
};
const parseDate = (v: string | null | undefined): DateTime.Utc | null => {
  if (v == null) return null;
  try {
    return DateTime.makeUnsafe(v);
  } catch {
    return null;
  }
};
const optStr = (v: string | null | undefined): string | undefined => {
  const s = typeof v === "string" ? v.trim() : "";
  return s.length > 0 ? s : undefined;
};
const nonBlank = (v: string | null | undefined, fb: string): string => optStr(v) ?? fb;
const optNull = (v: string | null | undefined): string | null => optStr(v) ?? null;
const nonNeg = (v: unknown, fb = 0): number =>
  typeof v === "number" && Number.isInteger(v) && v >= 0 ? v : fb;
const optNonNeg = (v: unknown): number | undefined =>
  typeof v === "number" && Number.isInteger(v) && v >= 0 ? v : undefined;
const posInt = (v: unknown, fb = 1): number =>
  typeof v === "number" && Number.isInteger(v) && v >= 1 ? v : fb;
const optPosInt = (v: unknown): number | undefined =>
  typeof v === "number" && Number.isInteger(v) && v >= 1 ? v : undefined;
const slug = (v: string | null | undefined, fb: string): string => {
  const s = optStr(v) ?? "";
  return s.length > 0 && s.length <= 64 && SLUG_RE.test(s) ? s : fb;
};
const clampStatus = (
  s: string | undefined,
  fb: OrchestrationV2TurnItemStatus = "completed",
): OrchestrationV2TurnItemStatus =>
  s !== undefined && ITEM_STATUSES.has(s) ? (s as OrchestrationV2TurnItemStatus) : fb;
const clampReqKind = (k: string | undefined): ProviderRequestKind =>
  k !== undefined && REQUEST_KINDS.has(k) ? (k as ProviderRequestKind) : "permission";

const sanitizeAttachments = (items: ReadonlyArray<unknown> | undefined): Array<ChatAttachment> => {
  if (!Array.isArray(items)) return [];
  const out: Array<ChatAttachment> = [];
  for (const x of items) {
    const d = decodeAttachment(x);
    if (Option.isSome(d)) out.push(d.value);
  }
  return out;
};

const sanitizeModel = (
  raw: { readonly instanceId?: string; readonly model?: string; readonly options?: unknown } | undefined,
  fbInstance = "codex",
) => {
  const instanceId = slug(raw?.instanceId, fbInstance);
  const model = nonBlank(raw?.model, "unknown");
  const full = raw?.options != null ? { instanceId, model, options: raw.options } : { instanceId, model };
  return Option.isSome(decodeModel(full)) ? full : { instanceId, model };
};

const sanitizeNativeRef = (ref: TurnItem["nativeItemRef"]) => {
  if (!ref) return null;
  const driver = slug(ref.driver, "");
  if (driver === "") return null;
  const strength =
    ref.strength === "strong" || ref.strength === "weak" || ref.strength === "none"
      ? ref.strength
      : "none";
  return compact({
    driver,
    nativeId: optNull(ref.nativeId),
    strength,
    fingerprint: optStr(ref.fingerprint),
    ordinal: optNonNeg(ref.ordinal),
  });
};

const sanitizeCmdActions = (
  actions: ReadonlyArray<{ readonly type: string; readonly path?: string; readonly query?: string }> | undefined,
) => {
  if (!Array.isArray(actions)) return undefined;
  const out: Array<Record<string, unknown>> = [];
  for (const a of actions) {
    if (out.length >= 16) break;
    const path = optStr(a.path)?.slice(0, 4096);
    if (a.type === "read" && path !== undefined) out.push({ type: "read", path });
    else if (a.type === "list") out.push(compact({ type: "list", path }));
    else if (a.type === "search") {
      out.push(compact({ type: "search", query: optStr(a.query)?.slice(0, 1024), path }));
    }
  }
  return out;
};

/** Maps a GOAT 2 TurnItem into a schema-validated v1 OrchestrationV2TurnItem, or null for unknown/invalid items. */
export function projectTurnItem(item: TurnItem): OrchestrationV2TurnItem | null {
  if (!isKnownTurnItem(item)) return null;
  const updatedAt = parseDate(item.updatedAt);
  const id = optStr(item.id);
  const threadId = optStr(item.threadId);
  if (updatedAt === null || id === undefined || threadId === undefined) return null;

  const base = {
    id,
    threadId,
    runId: optNull(item.runId),
    nodeId: null,
    providerThreadId: optNull(item.providerThreadId),
    providerTurnId: optNull(item.providerTurnId),
    nativeItemRef: sanitizeNativeRef(item.nativeItemRef),
    parentItemId: optNull(item.parentItemId),
    ordinal: nonNeg(item.ordinal),
    status: clampStatus(item.status),
    title: item.title ?? null,
    startedAt: parseDate(item.startedAt),
    completedAt: parseDate(item.completedAt),
    updatedAt,
  };

  let body: Record<string, unknown>;
  switch (item.type) {
    case "user_message":
      body = compact({
        type: "user_message",
        messageId: nonBlank(item.messageId, id),
        senderThreadId: optStr(item.senderThreadId),
        createdBy: ACTORS.has(item.createdBy) ? item.createdBy : "user",
        creationSource: SOURCES.has(item.creationSource) ? item.creationSource : "web",
        inputIntent: INTENTS.has(item.inputIntent) ? item.inputIntent : "turn_start",
        text: item.text,
        attachments: sanitizeAttachments(item.attachments),
      });
      break;
    case "assistant_message":
      body = compact({
        type: "assistant_message",
        phase: item.phase,
        delivery: item.delivery === "async" ? "async" : undefined,
        messageId: nonBlank(item.messageId, id),
        text: item.text,
        attachments: item.attachments !== undefined ? sanitizeAttachments(item.attachments) : undefined,
        streaming: Boolean(item.streaming),
      });
      break;
    case "reasoning":
      body = { type: "reasoning", text: item.text, streaming: Boolean(item.streaming) };
      break;
    case "proposed_plan":
      body = {
        type: "proposed_plan",
        planId: nonBlank(item.planId, id),
        markdown: item.markdown,
        streaming: Boolean(item.streaming),
      };
      break;
    case "todo_list":
      body = compact({
        type: "todo_list",
        planId: nonBlank(item.planId, id),
        explanation: item.explanation,
        steps: item.steps.map((s, i) =>
          compact({
            id: nonBlank(s.id, `step-${i + 1}`),
            text: nonBlank(s.text, "Step"),
            status: STEP_STATUSES.has(s.status) ? s.status : "pending",
            durationAnchorAt: s.durationAnchorAt,
            durationMs: optNonNeg(s.durationMs),
          }),
        ),
      });
      break;
    case "user_input_request":
      body = {
        type: "user_input_request",
        requestId: nonBlank(item.requestId, id),
        questions: item.questions.map((q, i) =>
          compact({
            id: nonBlank(q.id, `q-${i + 1}`),
            header: nonBlank(q.header, "Question"),
            question: nonBlank(q.question, "Please respond"),
            options: q.options.map((o, j) => {
              const label = nonBlank(o.label, `Option ${j + 1}`);
              return compact({
                label,
                description: nonBlank(o.description, label),
                value: o.value,
                preview: o.preview,
              });
            }),
            multiSelect: q.multiSelect,
            allowCustomAnswer: q.allowCustomAnswer,
            initialAnswer: q.initialAnswer,
            required: q.required,
          }),
        ),
      };
      break;
    case "approval_request":
      body = compact({
        type: "approval_request",
        requestId: nonBlank(item.requestId, id),
        requestKind: clampReqKind(item.requestKind),
        prompt: item.prompt,
        reason: item.reason,
        options: item.options
          ?.filter((o) => DECISIONS.has(o.decision))
          .map((o) =>
            compact({
              decision: o.decision,
              label: nonBlank(o.label, o.decision),
              warning: optStr(o.warning),
            }),
          ),
      });
      break;
    case "file_change": {
      const fileName = nonBlank(item.fileName, "file");
      body = compact({
        type: "file_change",
        fileName,
        additions: optNonNeg(item.additions),
        deletions: optNonNeg(item.deletions),
        diffStr: item.diffStr,
        patch: item.patch,
        patchOmitted: item.patchOmitted,
        changes: item.changes?.map((c) =>
          compact({
            operation: nonBlank(c.operation, "modify"),
            path: nonBlank(c.path, fileName),
            oldPath: optStr(c.oldPath),
            fileType: optStr(c.fileType),
            mimeType: optStr(c.mimeType),
          }),
        ),
      });
      break;
    }
    case "command_execution":
      body = compact({
        type: "command_execution",
        input: item.input,
        commandActions: sanitizeCmdActions(item.commandActions),
        output: item.output,
        outputOmitted: item.outputOmitted,
        outputIndicatesFailure: item.outputIndicatesFailure,
        exitCode: typeof item.exitCode === "number" && Number.isInteger(item.exitCode) ? item.exitCode : undefined,
      });
      break;
    case "web_search":
      body = compact({
        type: "web_search",
        patterns: item.patterns,
        results: item.results?.map((r) =>
          compact({ title: r.title, url: optStr(r.url), snippet: r.snippet }),
        ),
      });
      break;
    case "file_search":
      body = compact({
        type: "file_search",
        pattern: item.pattern,
        results: item.results?.map((r) =>
          compact({
            fileName: nonBlank(r.fileName, "file"),
            line: optPosInt(r.line),
            column: optPosInt(r.column),
            preview: r.preview,
          }),
        ),
      });
      break;
    case "checkpoint":
      body = compact({
        type: "checkpoint",
        checkpointId: nonBlank(item.checkpointId, id),
        scopeId: nonBlank(item.scopeId, "scope"),
        files: item.files.map((f) => ({
          path: nonBlank(f.path, "file"),
          kind: nonBlank(f.kind, "modified"),
          additions: nonNeg(f.additions),
          deletions: nonNeg(f.deletions),
        })),
        filesTotal: item.filesTotal
          ? {
              count: nonNeg(item.filesTotal.count),
              additions: nonNeg(item.filesTotal.additions),
              deletions: nonNeg(item.filesTotal.deletions),
            }
          : undefined,
      });
      break;
    case "thread_created":
      body = {
        type: "thread_created",
        targetThreadId: nonBlank(item.targetThreadId, threadId),
        targetRunId: optNull(item.targetRunId),
        targetProviderInstanceId: slug(item.targetProviderInstanceId, "unknown"),
        targetModel: nonBlank(item.targetModel, "unknown"),
      };
      break;
    case "dynamic_tool":
      body = compact({
        type: "dynamic_tool",
        toolName: optNull(item.toolName),
        input: item.input,
        // The log keeps a tool's output out of the line (thread-store blob.rs prepare_item); its compact metadata
        // (outputMeta: thread ids, an html.render page, ...) is what GOAT 1's wire carried as the output, so readers
        // find them there, as on the web (projectThread.ts). It stays marked omitted: detail reads still fetch it.
        output: item.output ?? (item.outputOmitted === true ? item.outputMeta : undefined),
        outputOmitted: item.outputOmitted,
        toolSummary: optStr(item.toolSummary),
      });
      break;
    case "compaction":
      body = compact({
        type: "compaction",
        driver: item.driver != null ? slug(item.driver, "unknown") : null,
        summary: item.summary,
        beforeTokenCount: optNonNeg(item.beforeTokenCount),
        afterTokenCount: optNonNeg(item.afterTokenCount),
      });
      break;
    case "handoff": {
      const hid = nonBlank(item.contextHandoffId, id);
      body = compact({
        type: "handoff",
        contextHandoffId: hid,
        fromProviderThreadIds: [],
        toProviderThreadId: optStr(item.providerThreadId) ?? hid,
        fromProviderInstanceIds: item.fromProviderInstanceIds.map((p) => slug(p, "unknown")),
        toProviderInstanceId: slug(item.toProviderInstanceId, "unknown"),
        fromModelSelections: item.fromModelSelections?.map((ms) => sanitizeModel(ms)),
        toModel: item.toModel,
        strategy: STRATEGIES.has(item.strategy) ? item.strategy : "full_thread_summary",
        summary: item.summary,
      });
      break;
    }
    case "system_notice":
      body = compact({
        type: "system_notice",
        message: item.message,
        severity: item.severity === "info" || item.severity === "warning" ? item.severity : undefined,
      });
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
        retry: item.retry
          ? {
              attempt: posInt(item.retry.attempt),
              maxAttempts: item.retry.maxAttempts == null ? null : posInt(item.retry.maxAttempts),
              retryDelayMs: item.retry.retryDelayMs == null ? null : nonNeg(item.retry.retryDelayMs),
            }
          : undefined,
      });
      break;
    }
    case "subagent":
      body = compact({
        type: "subagent",
        subagentId: nonBlank(item.subagentId, id),
        origin:
          item.origin === "provider_native" || item.origin === "app_owned"
            ? item.origin
            : "app_owned",
        driver: slug(item.driver, "unknown"),
        providerInstanceId: slug(item.providerInstanceId, "unknown"),
        childThreadId: optNull(item.childThreadId),
        prompt: item.prompt,
        progress: item.progress,
        result: item.result ?? null,
      });
      break;
    case "screen_cell":
      body = projectScreenCellItem(item, base);
      break;
    case "workspace_preparation":
      body = projectWorkspacePreparationItem(item, base);
      break;
    default:
      return null;
  }

  try {
    return Schema.decodeUnknownSync(OrchestrationV2TurnItem)({ ...base, ...body });
  } catch {
    return null;
  }
}
