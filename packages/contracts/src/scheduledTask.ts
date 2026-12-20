import { MemoryCurrentAccess, MemoryTaskGrantCeilingField } from "./memory.ts";
import * as Schema from "effect/Schema";

import {
  CommandId,
  ForwardCompatibleArray,
  ForwardCompatibleOptional,
  RunId,
  IsoDateTime,
  ProjectId,
  ScheduledTaskId,
  SecretRef,
  ThreadId,
  TrimmedNonEmptyString,
} from "./baseSchemas.ts";
import { ModelSelection } from "./modelSelection.ts";
import {
  OrchestrationV2Actor,
  OrchestrationV2CreationSource,
  OrchestrationV2ThreadLaunchWorkspaceStrategy,
} from "./orchestrationV2.ts";
import { ProviderInteractionMode, RuntimeMode } from "./providerPolicy.ts";
import { ScheduledTaskRecentRun } from "./scheduledTaskRecentRuns.ts";

const TimeOfDay = TrimmedNonEmptyString.check(
  Schema.isPattern(/^([01]?\d|2[0-3]):([0-5]\d)$/),
).annotate({ description: "Local time as HH:MM, such as 09:30." });

export const MIN_SCHEDULED_TASK_INTERVAL_MS = 60_000;

const ScheduledTaskIntervalMs = Schema.Int.check(Schema.isGreaterThan(0));

const ScheduledTaskIntervalSchedule = Schema.Struct({
  type: Schema.Literal("interval"),
  everyMs: ScheduledTaskIntervalMs,
});

export const ScheduledTaskFixedTimeSchedule = Schema.Struct({
  type: Schema.Literal("fixed_time"),
  timeOfDay: TimeOfDay,
  weekdays: Schema.optional(
    Schema.Array(
      Schema.Int.check(Schema.isBetween({ minimum: 0, maximum: 6 })).annotate({
        description: "Weekday. 0 is Sunday, 6 is Saturday.",
      }),
    ).annotate({
      description: "Default: every day.",
    }),
  ),
});

const ScheduledTaskWebhookSignatureFields = {
  header: TrimmedNonEmptyString.annotate({
    description: "Header with the signature, such as x-hub-signature-256.",
  }),
  encoding: Schema.Literals(["hex", "base64"]),
  prefix: Schema.String.annotate({
    description: "Text before the digest, such as 'sha256='. Empty for none.",
  }),
};

/** HMAC flavour a signed webhook verifies. Omitted on a write means hmac. */
export const ScheduledTaskWebhookSignatureScheme = Schema.Literals([
  "hmac",
  "github",
  "slack",
  "standard_webhooks",
]);
export type ScheduledTaskWebhookSignatureScheme = typeof ScheduledTaskWebhookSignatureScheme.Type;

export const ScheduledTaskWebhookSignature = Schema.Struct({
  ...ScheduledTaskWebhookSignatureFields,
  required: Schema.optional(Schema.Literal(true)),
  secretSet: Schema.optional(Schema.Boolean),
  /**
   * Open string so a scheme added later does not fail the whole task.
   * Writes use the closed list on the upsert schedule.
   */
  scheme: Schema.optional(Schema.String),
}).annotate({ description: "Signature check on the raw body. No scheme means HMAC-SHA256." });
export type ScheduledTaskWebhookSignature = typeof ScheduledTaskWebhookSignature.Type;

/** Matches how long the relay holds a request for an offline environment. */
export const MAX_WEBHOOK_DELIVERY_AGE_MINUTES = 24 * 60;

export const WebhookMaxDeliveryAgeMinutes = Schema.Int.check(
  Schema.isBetween({ minimum: 1, maximum: MAX_WEBHOOK_DELIVERY_AGE_MINUTES }),
).annotate({
  description: "Skip requests held offline over this many minutes. Null: run all.",
});

export function isWebhookDedupeTemplate(template: string): boolean {
  const placeholders = /\{\{\s*(?:(?:body|headers|query)(?:\.[^{}.\s]+)*|request)\s*\}\}/g;
  const matches = [...template.matchAll(placeholders)];
  const remainder = template.replace(placeholders, "");
  return matches.length > 0 && !remainder.includes("{{") && !remainder.includes("}}");
}

const WebhookDedupeTemplate = Schema.String.check(Schema.makeFilter(isWebhookDedupeTemplate));

export const ScheduledTaskWebhookDedupe = Schema.Struct({
  replayKey: Schema.optional(WebhookDedupeTemplate),
  coalesceKey: Schema.optional(WebhookDedupeTemplate),
  coalesceWindowSeconds: Schema.optional(
    Schema.Int.check(Schema.isBetween({ minimum: 10, maximum: 3600 })),
  ),
}).annotate({
  description: "Replay and coalesce key templates. Window in seconds, default 120.",
});

export const MAX_WEBHOOK_FILTERS = 16;

const WebhookFilterPath = TrimmedNonEmptyString.check(
  Schema.isPattern(/^(body|headers|query)(\.|$)/),
);

/**
 * Forms edit an `in` list as comma-separated text, so a value that has no
 * comma and no surrounding whitespace survives that round trip unchanged.
 */
const WebhookFilterListValue = Schema.String.check(
  Schema.isPattern(/^[^,\s](?:[^,]*[^,\s])?$/),
).annotate({ description: "Non-empty, without commas or surrounding whitespace." });

export const ScheduledTaskWebhookFilter = Schema.Union([
  Schema.Struct({
    path: WebhookFilterPath,
    op: Schema.Literals(["equals", "notEquals", "startsWith"]),
    value: Schema.String,
  }),
  Schema.Struct({
    path: WebhookFilterPath,
    op: Schema.Literal("in"),
    value: Schema.Array(WebhookFilterListValue).check(Schema.isMinLength(1)),
  }),
  Schema.Struct({ path: WebhookFilterPath, op: Schema.Literal("exists") }),
]).annotate({
  description:
    "Path: `headers.x-event` or `body.action`. String compare. Objects pass only 'exists'. A `[]` segment matches any array item. `notEquals` passes only if no item equals.",
});
export type ScheduledTaskWebhookFilter = typeof ScheduledTaskWebhookFilter.Type;
export type ScheduledTaskWebhookFilterOp = ScheduledTaskWebhookFilter["op"];

export const ScheduledTaskWebhookFilters = Schema.Array(ScheduledTaskWebhookFilter)
  .check(Schema.isMaxLength(MAX_WEBHOOK_FILTERS))
  .annotate({
    description: "All must match. Max 16. Omitted: keep stored. [] clears.",
  });

const ScheduledTaskWebhookSchedule = Schema.Struct({
  type: Schema.Literal("webhook"),
  signature: Schema.NullOr(ScheduledTaskWebhookSignature),
  maxDeliveryAgeMinutes: Schema.optional(Schema.NullOr(WebhookMaxDeliveryAgeMinutes)),
  dedupe: Schema.optional(ScheduledTaskWebhookDedupe),
  filters: Schema.optional(ScheduledTaskWebhookFilters),
  allowChecksWithoutPullRequest: Schema.optional(Schema.Boolean),
}).annotate({
  description: "Run on each webhook request.",
});

const ScheduledTaskUpsertWebhookSchedule = Schema.Struct({
  type: Schema.Literal("webhook"),
  signature: Schema.optional(
    Schema.NullOr(
      Schema.Struct({
        ...ScheduledTaskWebhookSignatureFields,
        required: Schema.optional(Schema.Literal(true)),
        secretSet: Schema.optional(Schema.Boolean),
        secret: Schema.optional(TrimmedNonEmptyString).annotate({
          description: "Default: stored secret.",
        }),
        secretRef: Schema.optional(SecretRef).annotate({
          description: "From `goat_handoff_create`. Instead of `secret`. Spent by this save.",
        }),
        scheme: Schema.optional(ScheduledTaskWebhookSignatureScheme).annotate({
          description: "Omitted: hmac. Not returned on the task.",
        }),
      }),
    ),
  ).annotate({
    description: "Null or omitted: URL token only.",
  }),
  maxDeliveryAgeMinutes: Schema.optional(Schema.NullOr(WebhookMaxDeliveryAgeMinutes)),
  dedupe: Schema.optional(ScheduledTaskWebhookDedupe),
  filters: Schema.optional(ScheduledTaskWebhookFilters),
  allowChecksWithoutPullRequest: Schema.optional(Schema.Boolean),
  captureMode: Schema.optional(Schema.Boolean).annotate({
    description: "Store the next request as a sample and do not run it. Turns itself off.",
  }),
}).annotate({
  description:
    "Run per webhook request. Prompt can use {{body.path}}, {{headers.name}}, {{query.name}}, {{body}}, {{request}}.",
});

const AppEventConfigString = Schema.String.check(Schema.isMaxLength(256));
const AppEventConfigList = Schema.Array(AppEventConfigString).check(Schema.isMaxLength(32));
export const AppEventProvider = Schema.Literals([
  "email",
  "slack",
  "discord",
  "telegram",
  "github",
  "sidecar",
  "connector",
]);
export type AppEventProvider = typeof AppEventProvider.Type;
export const AppEventTransport = Schema.Literals(["push", "poll"]);
export type AppEventTransport = typeof AppEventTransport.Type;
export const AppEventSourceConfig = Schema.Struct({
  allowedSenders: Schema.optional(AppEventConfigList),
  recipientFilter: Schema.optional(AppEventConfigString),
  subjectContains: Schema.optional(AppEventConfigString),
  selfAddress: Schema.optional(AppEventConfigString),
  requireVerifiedAuth: Schema.optional(Schema.Boolean),
  channelIds: Schema.optional(AppEventConfigList),
  keywords: Schema.optional(AppEventConfigList),
  emoji: Schema.optional(AppEventConfigList),
  repositories: Schema.optional(AppEventConfigList),
  branches: Schema.optional(AppEventConfigList),
  transport: Schema.optional(AppEventTransport),
});
export type AppEventSourceConfig = typeof AppEventSourceConfig.Type;
export const ScheduledTaskAppEventSchedule = Schema.Struct({
  type: Schema.Literal("app_event"),
  provider: AppEventProvider,
  connectionId: TrimmedNonEmptyString.check(Schema.isMaxLength(256)),
  accountId: Schema.optional(TrimmedNonEmptyString.check(Schema.isMaxLength(256))),
  eventType: TrimmedNonEmptyString.check(Schema.isMaxLength(128)),
  config: AppEventSourceConfig,
  filters: Schema.optional(ScheduledTaskWebhookFilters),
  coalesceWindowSeconds: Schema.optional(
    Schema.Int.check(Schema.isGreaterThanOrEqualTo(0), Schema.isLessThanOrEqualTo(3600)),
  ),
  sameConversation: Schema.Boolean,
});
export type ScheduledTaskAppEventSchedule = typeof ScheduledTaskAppEventSchedule.Type;
export const AppEventCatalogItem = Schema.Struct({
  provider: AppEventProvider,
  connectionId: Schema.String,
  accountId: Schema.optional(Schema.String),
  label: Schema.String,
  eventTypes: Schema.Array(Schema.String),
  transport: AppEventTransport,
  available: Schema.Boolean,
  unavailableReason: Schema.optional(Schema.String),
});
export type AppEventCatalogItem = typeof AppEventCatalogItem.Type;
export const AppEventAttemptOutcome = Schema.Literals([
  "started",
  "joined",
  "filtered",
  "duplicate",
  "skipped",
  "rejected",
  "failed",
]);
export type AppEventAttemptOutcome = typeof AppEventAttemptOutcome.Type;
export const AppEventAttempt = Schema.Struct({
  id: Schema.String,
  taskId: Schema.String,
  provider: AppEventProvider,
  eventType: Schema.String,
  receivedAt: Schema.String,
  outcome: AppEventAttemptOutcome,
  reason: Schema.optional(Schema.String),
  firingId: Schema.optional(Schema.String),
  summary: Schema.optional(Schema.String),
});
export type AppEventAttempt = typeof AppEventAttempt.Type;

const MCP_EVENT_SERVER_MAX_BYTES = 128;
const MCP_EVENT_METHOD_MAX_BYTES = 128;
const MCP_EVENT_URI_PREFIX_MAX_BYTES = 512;
const MCP_EVENT_PAYLOAD_MAX = 16;
const MCP_EVENT_PAYLOAD_PATH_MAX_BYTES = 256;
const MCP_EVENT_FILTER_IN_MAX = 64;

const hasNoControlCharacter = Schema.makeFilter((value: string) => !hasControlCharacter(value));

function hasControlCharacter(value: string): boolean {
  for (let index = 0; index < value.length; index++) {
    const code = value.charCodeAt(index);
    if (code <= 0x1f || (code >= 0x7f && code <= 0x9f)) return true;
  }
  return false;
}

function atMostUtf8Bytes(maxBytes: number) {
  return Schema.makeFilter(
    (value: string) => new TextEncoder().encode(value).length <= maxBytes,
  );
}

/** 1-128 bytes of ASCII letters, digits, `.`, `_`, `-` or `:`, never `..`. */
function isMcpEventServerName(value: string): boolean {
  if (value === "." || value.includes("..")) return false;
  for (let index = 0; index < value.length; index++) {
    const code = value.charCodeAt(index);
    const digit = code >= 48 && code <= 57;
    const upper = code >= 65 && code <= 90;
    const lower = code >= 97 && code <= 122;
    const mark = code === 46 || code === 95 || code === 45 || code === 58;
    if (!(digit || upper || lower || mark)) return false;
  }
  return value.length > 0;
}

const McpEventServerName = TrimmedNonEmptyString.check(
  Schema.isMaxLength(MCP_EVENT_SERVER_MAX_BYTES),
  atMostUtf8Bytes(MCP_EVENT_SERVER_MAX_BYTES),
  Schema.makeFilter(isMcpEventServerName),
);

function boundedMcpEventText(maxBytes: number) {
  return TrimmedNonEmptyString.check(hasNoControlCharacter, atMostUtf8Bytes(maxBytes));
}

export const ScheduledTaskMcpEventKind = Schema.Literals([
  "tools_list_changed",
  "resources_updated",
  "resources_list_changed",
  "prompts_list_changed",
  "server_state_changed",
  "tool_approval_blocked",
  "notification",
]);
export type ScheduledTaskMcpEventKind = typeof ScheduledTaskMcpEventKind.Type;

function isMcpEventPayloadPath(path: string): boolean {
  if (path.length === 0 || path.trim() !== path) return false;
  if (new TextEncoder().encode(path).length > MCP_EVENT_PAYLOAD_PATH_MAX_BYTES) return false;
  if (hasControlCharacter(path)) return false;
  return path.split(".").every((segment) => segment.length > 0);
}

const McpEventPayloadPath = Schema.String.check(Schema.makeFilter(isMcpEventPayloadPath));

/** No `null`: the host refuses it (a stored null reads back as no value); use `exists`. */
const McpEventScalar = Schema.Union([Schema.String, Schema.Number, Schema.Boolean]);

/** Payload predicates. Paths are dot paths from the event payload root, not webhook paths. */
export const ScheduledTaskMcpEventPayloadFilter = Schema.Union([
  Schema.Struct({
    path: McpEventPayloadPath,
    op: Schema.Literals(["equals", "notEquals"]),
    value: McpEventScalar,
  }),
  Schema.Struct({
    path: McpEventPayloadPath,
    op: Schema.Literal("startsWith"),
    value: Schema.String.check(Schema.isMinLength(1)),
  }),
  Schema.Struct({
    path: McpEventPayloadPath,
    op: Schema.Literal("in"),
    value: Schema.Array(McpEventScalar).check(
      Schema.isMinLength(1),
      Schema.isMaxLength(MCP_EVENT_FILTER_IN_MAX),
    ),
  }),
  Schema.Struct({
    path: McpEventPayloadPath,
    op: Schema.Literal("exists"),
    value: Schema.optional(Schema.Boolean),
  }),
]);
export type ScheduledTaskMcpEventPayloadFilter = typeof ScheduledTaskMcpEventPayloadFilter.Type;

export const ScheduledTaskMcpEventFilter = Schema.Struct({
  method: Schema.optional(boundedMcpEventText(MCP_EVENT_METHOD_MAX_BYTES)).annotate({
    description: "Exact JSON-RPC notification method.",
  }),
  uriPrefix: Schema.optional(boundedMcpEventText(MCP_EVENT_URI_PREFIX_MAX_BYTES)).annotate({
    description: "Resource URI prefix the event must start with.",
  }),
  payload: Schema.optional(
    Schema.Array(ScheduledTaskMcpEventPayloadFilter).check(
      Schema.isMaxLength(MCP_EVENT_PAYLOAD_MAX),
    ),
  ).annotate({
    description: "Predicates over the event payload. Max 16. Paths are relative to the payload root.",
  }),
}).annotate({
  description: "Every set field must match.",
});
export type ScheduledTaskMcpEventFilter = typeof ScheduledTaskMcpEventFilter.Type;

/**
 * Not part of {@link ScheduledTaskSchedule} yet: the host leaves `mcp_event` routines out of the
 * app task list until the routine screens can show them (agents use MCP `schedule.list`).
 */
export const ScheduledTaskMcpEventSchedule = Schema.Struct({
  type: Schema.Literal("mcp_event"),
  server: McpEventServerName,
  eventKind: ScheduledTaskMcpEventKind,
  filter: Schema.optional(ScheduledTaskMcpEventFilter),
}).annotate({
  description: "Run when this host's MCP server publishes a matching event.",
});

/** Create/update form: `filter: null` clears the stored filter on update; omitted keeps it. */
const ScheduledTaskUpsertMcpEventSchedule = Schema.Struct({
  type: Schema.Literal("mcp_event"),
  server: McpEventServerName,
  eventKind: ScheduledTaskMcpEventKind,
  filter: Schema.optional(Schema.NullOr(ScheduledTaskMcpEventFilter)),
}).annotate({
  description:
    "Run when this host's MCP server publishes a matching event. On update, filter null clears it and omitted keeps it.",
});

// Mobile narrows the legacy view union; app events use the web routines raw frames.
/** Accept legacy sub-minute schedules so users can still manage them. */
export const ScheduledTaskSchedule = Schema.Union([
  ScheduledTaskIntervalSchedule,
  ScheduledTaskFixedTimeSchedule,
  ScheduledTaskWebhookSchedule,
]);
export type ScheduledTaskSchedule = typeof ScheduledTaskSchedule.Type;

export const ScheduledTaskThreadEventKind = Schema.Literals([
  "thread.completed",
  "thread.needs_input",
  "thread.failed",
  "approval.requested",
  "pr.updated",
]);
export type ScheduledTaskThreadEventKind = typeof ScheduledTaskThreadEventKind.Type;

/** Predicates over the safe_generic payload (ids, kinds, status, outcome, request kind, PR state). */
export const ScheduledTaskThreadEventFilter = Schema.Struct({
  payload: Schema.optional(
    Schema.Array(ScheduledTaskMcpEventPayloadFilter).check(
      Schema.isMaxLength(MCP_EVENT_PAYLOAD_MAX),
    ),
  ).annotate({
    description: "Predicates over the safe_generic payload. Max 16.",
  }),
}).annotate({
  description: "Every predicate must match.",
});
export type ScheduledTaskThreadEventFilter = typeof ScheduledTaskThreadEventFilter.Type;

/**
 * Opt-in thread lifecycle trigger: threads of the routine's own project, never bot threads or the
 * routine's own runs. Not part of {@link ScheduledTaskSchedule} yet (agents use MCP schedule.list).
 */
export const ScheduledTaskThreadEventSchedule = Schema.Struct({
  type: Schema.Literal("thread_event"),
  eventKind: ScheduledTaskThreadEventKind,
  filter: Schema.optional(ScheduledTaskThreadEventFilter),
}).annotate({
  description: "Run on a lifecycle event of a thread in this project.",
});

/** Create/update form: `filter: null` clears the stored filter on update; omitted keeps it. */
const ScheduledTaskUpsertThreadEventSchedule = Schema.Struct({
  type: Schema.Literal("thread_event"),
  eventKind: ScheduledTaskThreadEventKind,
  filter: Schema.optional(Schema.NullOr(ScheduledTaskThreadEventFilter)),
}).annotate({
  description:
    "Run on a lifecycle event of a thread in this project. On update, filter null clears it and omitted keeps it.",
});

/**
 * The schedule an agent reads in MCP `schedule.*` results: every kind, including `mcp_event` and
 * `thread_event`, which the app task list ({@link ScheduledTaskSchedule}) leaves out for now.
 */
export const ScheduledTaskAgentSchedule = Schema.Union([
  ScheduledTaskIntervalSchedule,
  ScheduledTaskFixedTimeSchedule,
  ScheduledTaskWebhookSchedule,
  ScheduledTaskAppEventSchedule,
  ScheduledTaskMcpEventSchedule,
  ScheduledTaskThreadEventSchedule,
]);
export type ScheduledTaskAgentSchedule = typeof ScheduledTaskAgentSchedule.Type;

export const ScheduledTaskUpsertSchedule = Schema.Union([
  Schema.Struct({
    type: Schema.Literal("interval"),
    everyMs: ScheduledTaskIntervalMs.check(
      Schema.isGreaterThanOrEqualTo(MIN_SCHEDULED_TASK_INTERVAL_MS),
    ).annotate({
      description: "Min 60000.",
    }),
  }),
  ScheduledTaskFixedTimeSchedule,
  ScheduledTaskUpsertWebhookSchedule,
  ScheduledTaskAppEventSchedule,
  ScheduledTaskUpsertMcpEventSchedule,
  ScheduledTaskUpsertThreadEventSchedule,
]);
export type ScheduledTaskUpsertSchedule = typeof ScheduledTaskUpsertSchedule.Type;

export const ScheduledTaskRun = Schema.Struct({
  firingId: CommandId,
  dispatchStatus: Schema.Literals(["dispatching", "accepted", "failed", "unknown"]),
  status: Schema.Literals([
    "dispatching",
    "queued",
    "running",
    "completed",
    "failed",
    "interrupted",
    "cancelled",
    "rolled_back",
    "unknown",
  ]),
  threadId: Schema.NullOr(ThreadId),
  runId: Schema.NullOr(RunId),
  requestedAt: IsoDateTime,
  dispatchedAt: Schema.NullOr(IsoDateTime),
  startedAt: Schema.NullOr(IsoDateTime),
  completedAt: Schema.NullOr(IsoDateTime),
});
export type ScheduledTaskRun = typeof ScheduledTaskRun.Type;

export const ScheduledTaskRunStatus = Schema.Literals(["never", "running", "succeeded", "failed"]);
export type ScheduledTaskRunStatus = typeof ScheduledTaskRunStatus.Type;

export const ScheduledTaskNotificationPolicy = Schema.Literals([
  "all_runs",
  "failed_runs_only",
  "important_updates",
]);
export type ScheduledTaskNotificationPolicy = typeof ScheduledTaskNotificationPolicy.Type;

/**
 * Why a webhook task has no public URL. relay_not_linked: the environment is
 * not linked to GOAT Connect. managed_tunnel_not_configured: it is linked, but
 * remote access has not created its managed tunnel. managed_tunnel_unrecognized:
 * the tunnel's name does not carry the key the relay routes by.
 */
export const ScheduledTaskWebhookUrlUnavailableReason = Schema.Literals([
  "relay_not_linked",
  "managed_tunnel_not_configured",
  "managed_tunnel_unrecognized",
]);
export type ScheduledTaskWebhookUrlUnavailableReason =
  typeof ScheduledTaskWebhookUrlUnavailableReason.Type;

export const ScheduledTaskWebhookEndpoint = Schema.Struct({
  path: TrimmedNonEmptyString,
  url: Schema.NullOr(TrimmedNonEmptyString),
  /** Set when url is null and the cause is known. */
  urlUnavailableReason: Schema.optional(ScheduledTaskWebhookUrlUnavailableReason),
  hasSecret: Schema.Boolean,
  /** The secretRef the stored signing secret came from; absent for an inline secret. */
  secretRef: Schema.optional(SecretRef),
});
export type ScheduledTaskWebhookEndpoint = typeof ScheduledTaskWebhookEndpoint.Type;

/**
 * How a webhook routine proves the caller. `url_token` is the path token, a Bearer token,
 * or `X-Webhook-Secret`. The others are signature schemes.
 */
export const ScheduledTaskWebhookAuth = Schema.Literals([
  "url_token",
  "hmac",
  "github",
  "slack",
  "standard_webhooks",
]);
export type ScheduledTaskWebhookAuth = typeof ScheduledTaskWebhookAuth.Type;

/**
 * Where runs go. One-thread modes launch their thread on the first run and keep it; fresh_session
 * starts each later run in a new provider session there.
 */
export const ScheduledTaskThreadMode = Schema.Literals(["new_thread", "continue", "fresh_session"]);
export type ScheduledTaskThreadMode = typeof ScheduledTaskThreadMode.Type;

/** Servers before thread modes omit it; their bound tasks continue the conversation. */
export function scheduledTaskThreadMode(
  task: Pick<ScheduledTask, "threadId" | "threadMode">,
): ScheduledTaskThreadMode {
  return task.threadMode ?? (task.threadId === null ? "new_thread" : "continue");
}

const RoutineMode = Schema.Literals(["check_in", "work"]);

export const ScheduledTask = Schema.Struct({
  routineMode: ForwardCompatibleOptional(RoutineMode),
  memoryGrantCeiling: MemoryTaskGrantCeilingField,
  currentMemoryAccess: Schema.optionalKey(MemoryCurrentAccess),
  id: ScheduledTaskId,
  title: TrimmedNonEmptyString,
  prompt: TrimmedNonEmptyString,
  enabled: Schema.Boolean,
  notificationPolicy: Schema.optional(Schema.String),
  schedule: ScheduledTaskSchedule,
  projectId: ProjectId,
  threadId: Schema.NullOr(ThreadId),
  /** Absent from older servers; a mode this client does not know reads as absent. */
  threadMode: ForwardCompatibleOptional(ScheduledTaskThreadMode),
  workspaceStrategy: OrchestrationV2ThreadLaunchWorkspaceStrategy,
  modelSelection: ModelSelection,
  runtimeMode: RuntimeMode,
  interactionMode: ProviderInteractionMode,
  createdBy: OrchestrationV2Actor,
  creationSource: OrchestrationV2CreationSource,
  createdAt: IsoDateTime,
  updatedAt: IsoDateTime,
  nextRunAt: Schema.NullOr(IsoDateTime),
  lastRunAt: Schema.NullOr(IsoDateTime),
  lastRunStatus: ScheduledTaskRunStatus,
  lastRun: ForwardCompatibleOptional(ScheduledTaskRun),
  lastRunError: Schema.NullOr(Schema.String),
  runCount: Schema.Int.check(Schema.isGreaterThanOrEqualTo(0)),
  webhook: Schema.optional(ScheduledTaskWebhookEndpoint),
  /**
   * Open string so an auth value added later does not fail the whole task.
   * Known values are ScheduledTaskWebhookAuth.
   */
  webhookAuth: Schema.optional(Schema.String),
  /** Host-relative path `/v1/hooks/<id>/<token>`. Only the owner's clients receive it. */
  webhookPath: Schema.optional(TrimmedNonEmptyString),
  /** The next webhook request is stored as a sample and does not start a run. */
  captureMode: Schema.optional(Schema.Boolean),
  /** GOAT Bot answers this routine with its own model: it was set up in a GOAT Bot conversation,
      even one replaced since. Absent for other tasks and from older servers. */
  goatBotRoutine: Schema.optionalKey(Schema.Literal(true)),
  /** Newest first, at most SCHEDULED_TASK_RECENT_RUNS. GOAT Bot routines only; absent from older servers. */
  recentRunsIncomplete: ForwardCompatibleOptional(Schema.Literal(true)),
  recentRuns: ForwardCompatibleOptional(ForwardCompatibleArray(ScheduledTaskRecentRun)),
});
export type ScheduledTask = typeof ScheduledTask.Type;

export const ScheduledTaskListInput = Schema.Struct({});
export type ScheduledTaskListInput = typeof ScheduledTaskListInput.Type;

export const ScheduledTaskListResult = Schema.Struct({
  tasks: ForwardCompatibleArray(ScheduledTask),
  /** The server's IANA zone for fixed-time schedules. Absent from older servers. */
  timeZone: Schema.optional(TrimmedNonEmptyString),
});
export type ScheduledTaskListResult = typeof ScheduledTaskListResult.Type;

const ScheduledTaskUpsertInputFields = Schema.Struct({
  routineMode: Schema.optional(RoutineMode),
  /**
   * The task as the editor loaded it. A GOAT 2 host's edit sends only the fields the person changed
   * against it, so a stale editor never restores an older prompt or re-enables a paused task.
   */
  baselineTask: Schema.optional(ScheduledTask),
  id: Schema.optional(ScheduledTaskId),
  requireExisting: Schema.optional(Schema.Boolean).annotate({
    description:
      "Reject the save if the task no longer exists, for edits based on an earlier read.",
  }),
  commandId: Schema.optional(CommandId),
  title: TrimmedNonEmptyString,
  prompt: TrimmedNonEmptyString,
  enabled: Schema.Boolean,
  notificationPolicy: Schema.optional(ScheduledTaskNotificationPolicy),
  schedule: ScheduledTaskUpsertSchedule,
  projectId: ProjectId,
  threadId: Schema.optional(Schema.NullOr(ThreadId)),
  unbindThread: Schema.optional(Schema.Boolean),
  /** Omitted: keep the stored mode, or derive it from threadId for a new or rebound task. */
  threadMode: Schema.optional(ScheduledTaskThreadMode),
  workspaceStrategy: OrchestrationV2ThreadLaunchWorkspaceStrategy,
  modelSelection: ModelSelection,
  runtimeMode: RuntimeMode,
  interactionMode: ProviderInteractionMode,
  createdBy: Schema.optional(OrchestrationV2Actor),
  creationSource: Schema.optional(OrchestrationV2CreationSource),
});
// Memory ceiling is captured from the authenticated caller, never public task input.
export const ScheduledTaskUpsertInput = Schema.Unknown.check(
  Schema.makeFilter(
    (value) =>
      typeof value !== "object" || value === null || !Object.hasOwn(value, "memoryGrantCeiling"),
  ),
).pipe(Schema.decodeTo(ScheduledTaskUpsertInputFields));
export type ScheduledTaskUpsertInput = typeof ScheduledTaskUpsertInput.Type;

export const ScheduledTaskSetEnabledInput = Schema.Struct({
  id: ScheduledTaskId,
  enabled: Schema.Boolean,
});
export type ScheduledTaskSetEnabledInput = typeof ScheduledTaskSetEnabledInput.Type;

export const ScheduledTaskDeleteInput = Schema.Struct({
  id: ScheduledTaskId,
});
export type ScheduledTaskDeleteInput = typeof ScheduledTaskDeleteInput.Type;

export const ScheduledTaskRunNowInput = Schema.Struct({
  id: ScheduledTaskId,
});
export type ScheduledTaskRunNowInput = typeof ScheduledTaskRunNowInput.Type;

export const ScheduledTaskRotateWebhookTokenInput = Schema.Struct({
  id: ScheduledTaskId,
});
export type ScheduledTaskRotateWebhookTokenInput = typeof ScheduledTaskRotateWebhookTokenInput.Type;

export const ScheduledTaskWebhookDeliveryId = TrimmedNonEmptyString.pipe(
  Schema.brand("ScheduledTaskWebhookDeliveryId"),
);
export type ScheduledTaskWebhookDeliveryId = typeof ScheduledTaskWebhookDeliveryId.Type;

export const ScheduledTaskWebhookDeliveryOutcome = Schema.Literals([
  "accepted",
  "dispatch_failed",
  "duplicate",
  "coalesced",
  "rejected_signature",
  "disabled",
  "rate_limited",
  "expired",
  "filtered",
  "captured",
]);
export type ScheduledTaskWebhookDeliveryOutcome = typeof ScheduledTaskWebhookDeliveryOutcome.Type;

export const ScheduledTaskWebhookDeliverySummary = Schema.Struct({
  id: ScheduledTaskWebhookDeliveryId,
  taskId: ScheduledTaskId,
  receivedAt: IsoDateTime,
  method: TrimmedNonEmptyString,
  contentType: Schema.NullOr(Schema.String),
  bodyBytes: Schema.Int.check(Schema.isGreaterThanOrEqualTo(0)),
  // Any string, so an outcome added later doesn't break a client's whole list.
  outcome: Schema.Union([ScheduledTaskWebhookDeliveryOutcome, Schema.String]),
  signatureVerified: Schema.Boolean,
  pendingWindow: Schema.optional(Schema.Boolean),
  firingAccepted: Schema.optional(Schema.Boolean),
  missingFields: Schema.Array(Schema.String),
  error: Schema.NullOr(Schema.String),
});
export type ScheduledTaskWebhookDeliverySummary = typeof ScheduledTaskWebhookDeliverySummary.Type;

export const ScheduledTaskWebhookDelivery = Schema.Struct({
  ...ScheduledTaskWebhookDeliverySummary.fields,
  query: Schema.String,
  headers: Schema.Record(Schema.String, Schema.String),
  body: Schema.String,
  bodyTruncated: Schema.Boolean,
  renderedPrompt: Schema.NullOr(Schema.String),
});
export type ScheduledTaskWebhookDelivery = typeof ScheduledTaskWebhookDelivery.Type;

export const ScheduledTaskListWebhookDeliveriesInput = Schema.Struct({
  id: ScheduledTaskId,
  /**
   * Sent by clients that decode any outcome. Shipped clients decode a closed
   * list and fail on the whole response, so without it the server leaves out
   * rows with outcomes they don't know.
   */
  acceptAnyOutcome: Schema.optional(Schema.Boolean),
});
export type ScheduledTaskListWebhookDeliveriesInput =
  typeof ScheduledTaskListWebhookDeliveriesInput.Type;

export const ScheduledTaskListWebhookDeliveriesResult = Schema.Struct({
  deliveries: Schema.Array(ScheduledTaskWebhookDeliverySummary),
});
export type ScheduledTaskListWebhookDeliveriesResult =
  typeof ScheduledTaskListWebhookDeliveriesResult.Type;

export const ScheduledTaskMcpListWebhookDeliveriesInput = Schema.Struct({
  scheduledTaskId: ScheduledTaskId,
});

export const ScheduledTaskGetWebhookDeliveryInput = Schema.Struct({
  id: ScheduledTaskId,
  deliveryId: ScheduledTaskWebhookDeliveryId,
  acceptAnyOutcome: Schema.optional(Schema.Boolean),
});
export type ScheduledTaskGetWebhookDeliveryInput = typeof ScheduledTaskGetWebhookDeliveryInput.Type;

export const ScheduledTaskGetWebhookDeliveryResult = Schema.Struct({
  delivery: ScheduledTaskWebhookDelivery,
});
export type ScheduledTaskGetWebhookDeliveryResult =
  typeof ScheduledTaskGetWebhookDeliveryResult.Type;

/** A test body is the raw request, cut at the same 64 KiB the host stores. */
export const WEBHOOK_TEST_BODY_MAX_LENGTH = 65_536;

export const ScheduledTaskTestWebhookInput = Schema.Struct({
  id: ScheduledTaskId,
  body: Schema.optional(Schema.String.check(Schema.isMaxLength(WEBHOOK_TEST_BODY_MAX_LENGTH))),
});
export type ScheduledTaskTestWebhookInput = typeof ScheduledTaskTestWebhookInput.Type;

export const ScheduledTaskReplayWebhookDeliveryInput = Schema.Struct({
  id: ScheduledTaskId,
  deliveryId: ScheduledTaskWebhookDeliveryId,
});
export type ScheduledTaskReplayWebhookDeliveryInput =
  typeof ScheduledTaskReplayWebhookDeliveryInput.Type;

/** Id of the request queued by a webhook test or replay. */
export const ScheduledTaskWebhookQueuedDeliveryResult = Schema.Struct({
  deliveryId: ScheduledTaskWebhookDeliveryId,
});
export type ScheduledTaskWebhookQueuedDeliveryResult =
  typeof ScheduledTaskWebhookQueuedDeliveryResult.Type;

export const ScheduledTaskMutationResult = Schema.Struct({
  task: ScheduledTask,
});
export type ScheduledTaskMutationResult = typeof ScheduledTaskMutationResult.Type;

/**
 * A signed webhook routine's new signing secret (`scheduledTasks.rotateWebhookSecret`, host frame
 * `rotate_scheduled_task_webhook_token`; the URL token is rotated by
 * `scheduledTasks.rotateWebhookToken`). webhookSecretOnce is present only in the reply to the
 * request that minted it; a repeat of that request answers secretAlreadyRevealed: true without it.
 * Clients show it once and never store it.
 */
export const ScheduledTaskRotateWebhookSecretResult = Schema.Struct({
  task: ScheduledTask,
  webhookSecretOnce: Schema.optional(Schema.String),
  secretAlreadyRevealed: Schema.Boolean,
});
export type ScheduledTaskRotateWebhookSecretResult =
  typeof ScheduledTaskRotateWebhookSecretResult.Type;

export const ScheduledTaskDeleteResult = Schema.Struct({
  id: ScheduledTaskId,
});
export type ScheduledTaskDeleteResult = typeof ScheduledTaskDeleteResult.Type;

export const ScheduledTaskRunNowResult = Schema.Struct({
  task: ScheduledTask,
});
export type ScheduledTaskRunNowResult = typeof ScheduledTaskRunNowResult.Type;

export class ScheduledTaskError extends Schema.TaggedError<ScheduledTaskError>()(
  "ScheduledTaskError",
  {
    message: Schema.String,
    taskId: Schema.optional(ScheduledTaskId),
    cause: Schema.optional(Schema.Defect()),
  },
) {}

export const ScheduledTaskListAppEventCatalogInput = Schema.Struct({});
export const ScheduledTaskListAppEventCatalogResult = Schema.Struct({
  catalog: Schema.Array(AppEventCatalogItem),
});
export const ScheduledTaskListAppEventAttemptsInput = Schema.Struct({ id: ScheduledTaskId });
export const ScheduledTaskListAppEventAttemptsResult = Schema.Struct({
  attempts: Schema.Array(AppEventAttempt),
});
export const ScheduledTaskTestAppEventInput = Schema.Struct({
  id: ScheduledTaskId,
  text: Schema.optional(Schema.String),
});
export const ScheduledTaskTestAppEventResult = Schema.Struct({ attempt: AppEventAttempt });

export type ScheduledTaskListAppEventCatalogInput =
  typeof ScheduledTaskListAppEventCatalogInput.Type;
export type ScheduledTaskListAppEventCatalogResult =
  typeof ScheduledTaskListAppEventCatalogResult.Type;
export type ScheduledTaskListAppEventAttemptsInput =
  typeof ScheduledTaskListAppEventAttemptsInput.Type;
export type ScheduledTaskListAppEventAttemptsResult =
  typeof ScheduledTaskListAppEventAttemptsResult.Type;
export type ScheduledTaskTestAppEventInput = typeof ScheduledTaskTestAppEventInput.Type;
export type ScheduledTaskTestAppEventResult = typeof ScheduledTaskTestAppEventResult.Type;
