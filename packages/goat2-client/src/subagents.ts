// Parity-Pair: crates/goat2-client-core/src/internal_delivery/wakes.rs
// Platform-neutral GOAT 2 subagent projection helpers shared by Web
// (apps/web/src/timeline/childSubagentRows.ts, projectThread.ts, apps/web/src/agents/project.ts)
// and Mobile runtime (retired with the React Native app).
// Depends only on @goat2/contracts-rs and ./childSubagents.ts (no React, Effect, or v1 contracts).
import type { ThreadCard } from "@goat2/contracts-rs";
import {
  delegatedTaskSummary,
  mapChildSubagentStatus,
  parseChildCompletionWakeHeader,
  type ChildNotificationOutcome,
  type ParsedChildWakeHeader,
} from "./childSubagents.ts";

const MCP_BY_ITEM_RUN_RE = /^mcp:([^:]+):/;

const optStr = (value: string | null | undefined): string | undefined => {
  const trimmed = typeof value === "string" ? value.trim() : "";
  return trimmed.length > 0 ? trimmed : undefined;
};

export interface ChildCompletionWakeClassification {
  readonly isWake: boolean;
  readonly header: ParsedChildWakeHeader | null;
  readonly reportedStatus: string | undefined;
}

/**
 * Pure classifier for delegated-child completion wakes (`from.kind === "child"` preceded by `child.reported`
 * or carrying the host's `[child thread ... finished: ...]` wake header across a checkpoint). Callers keep their
 * own lookup timing and `childReportStatusById` lifecycle.
 */
export function classifyChildCompletionWake(input: {
  readonly fromKind: string;
  readonly text: string;
  readonly childThreadId?: string | undefined;
  readonly reportedStatus?: string | undefined;
}): ChildCompletionWakeClassification {
  if (input.fromKind !== "child") {
    return { isWake: false, header: null, reportedStatus: undefined };
  }
  const header = parseChildCompletionWakeHeader(input.text, input.childThreadId);
  const isWake = input.reportedStatus !== undefined || header !== null;
  const reportedStatus = input.reportedStatus ?? header?.status;
  return { isWake, header, reportedStatus };
}

/**
 * Resolves the title for a delegated-task wake notification: card title, else fallback title (existing subagent
 * row title / wake header title / task), else the caller-normalized child thread id, else `"subagent"`.
 */
export function resolveChildWakeTitle(
  cardTitle: string | null | undefined,
  fallbackTitle: string | null | undefined,
  childThreadId: string | null | undefined,
): string {
  const card = optStr(cardTitle);
  if (card) return card;
  const fallback = optStr(fallbackTitle);
  if (fallback) return fallback;
  if (typeof childThreadId === "string" && childThreadId.length > 0) return childThreadId;
  return "subagent";
}

export interface DelegatedTaskWakeRecord {
  readonly taskId: string;
  readonly childThreadId?: string | undefined;
  title: string;
  outcome: ChildNotificationOutcome;
}

export interface DelegatedTaskSource {
  readonly kind: "delegated_task";
  readonly taskIds: readonly string[];
  readonly childThreadId?: string;
}

export function formatCoalescedWakeSummary(records: readonly DelegatedTaskWakeRecord[]): string {
  const first = records[0];
  if (records.length === 1 && first) {
    return delegatedTaskSummary(first.title, first.outcome);
  }
  const titles = records.map((record) => record.title).join(", ");
  const allFailed = records.every((record) => record.outcome === "failed");
  if (allFailed) return `${records.length} delegated tasks failed: ${titles}`;
  const allCancelled = records.every((record) => record.outcome === "cancelled");
  if (allCancelled) return `${records.length} delegated tasks stopped: ${titles}`;
  return `${records.length} delegated tasks finished: ${titles}`;
}

export function combineWakeOutcomes(records: readonly DelegatedTaskWakeRecord[]): ChildNotificationOutcome {
  if (records.some((record) => record.outcome === "failed")) return "failed";
  if (records.length > 0 && records.every((record) => record.outcome === "cancelled")) return "cancelled";
  return "completed";
}

export function buildDelegatedTaskSource(records: readonly DelegatedTaskWakeRecord[]): DelegatedTaskSource {
  const taskIds = records.map((record) => record.taskId);
  const distinctChildIds = new Set<string>();
  for (const record of records) {
    if (record.childThreadId) distinctChildIds.add(record.childThreadId);
  }
  const soleChildId =
    records.length === 1 && distinctChildIds.size === 1
      ? records[0]?.childThreadId
      : distinctChildIds.size === 1 && records.every((record) => record.childThreadId !== undefined)
        ? records[0]?.childThreadId
        : undefined;
  return soleChildId
    ? { kind: "delegated_task", taskIds, childThreadId: soleChildId }
    : { kind: "delegated_task", taskIds };
}

/** Driver kinds an instance id can name by itself (`codex`, `codex_work`, `claude-work`, `aside-2`, `antigravity-3`), as v1 ProviderDriverKind. */
const INSTANCE_DRIVER_PREFIXES: ReadonlyArray<readonly [string, string]> = [
  ["claudecloud", "claudeCloud"],
  ["claude-cloud", "claudeCloud"],
  ["claude_cloud", "claudeCloud"],
  ["claudeagent", "claudeAgent"],
  ["claude-agent", "claudeAgent"],
  ["claude_agent", "claudeAgent"],
  ["claude", "claudeAgent"],
  ["codex", "codex"],
  ["antigravity", "antigravity"],
  ["aside", "aside"],
  ["grok", "grok"],
  ["devincloud", "devinCloud"],
  ["devin-cloud", "devinCloud"],
  ["devin_cloud", "devinCloud"],
  ["devin", "devinCloud"],
  ["acpregistry", "acpRegistry"],
  ["acp-registry", "acpRegistry"],
  ["acp_registry", "acpRegistry"],
  ["cursorcloud", "cursor"],
  ["cursor", "cursor"],
  ["geminicli", "gemini"],
  ["gemini-cli", "gemini"],
  ["gemini_cli", "gemini"],
  ["gemini", "gemini"],
  ["opencode", "opencode"],
  ["muse", "muse"],
  ["omo", "omo"],
  ["mhc", "mhc"],
  ["pi", "pi"],
  ["fx", "fx"],
];
const INSTANCE_DRIVER_SEPARATORS = new Set(["-", "_", ":"]);
const DIGITS_ONLY_RE = /^\d+$/;
const MODEL_VENDOR_PREFIX_RE = /^(?:anthropic|openai|xai|google|opencodex)\//;
const ANTIGRAVITY_MODEL_RE = /^(?:gemini-4-(?:neon|carbon|helium|hydrogen|argon)|orchestrator-(?:neon|carbon))(?:[-_.\s]|$)/;
const CLAUDE_MODEL_RE = /^claude(?:[-_.\s]|$)/;
const CODEX_MODEL_RE = /^(?:gpt|o1|o3|o4|codex)(?:[-_.\s]|$)/;
const GROK_MODEL_RE = /^grok(?:[-_.\s]|$)/;

export function driverNamedByInstance(providerInstanceId: string): string | null {
  const normalized = providerInstanceId.trim().toLowerCase();
  for (const [prefix, driver] of INSTANCE_DRIVER_PREFIXES) {
    if (normalized === prefix) return driver;
    if (normalized.startsWith(prefix)) {
      const rest = normalized.slice(prefix.length);
      if (INSTANCE_DRIVER_SEPARATORS.has(rest.charAt(0)) || DIGITS_ONLY_RE.test(rest)) {
        return driver;
      }
    }
  }
  return null;
}

/** Infers a built-in provider driver from a model slug when neither catalog nor instance id names one. */
export function driverNamedByModel(model: string | null | undefined): string | null {
  const normalized = model?.trim().toLowerCase() ?? "";
  if (!normalized) return null;
  if (normalized.startsWith("ag/")) return "antigravity";
  const bare = normalized.replace(MODEL_VENDOR_PREFIX_RE, "");
  if (ANTIGRAVITY_MODEL_RE.test(bare)) return "antigravity";
  if (CLAUDE_MODEL_RE.test(bare)) return "claudeAgent";
  if (CODEX_MODEL_RE.test(bare)) return "codex";
  if (GROK_MODEL_RE.test(bare)) return "grok";
  return null;
}

const RETIRED_PROVIDER_COMPACTS = new Set([
  "cursor",
  "cursorcloud",
  "cursoragent",
  "geminicli",
  "acpregistrygemini",
]);

function isRetiredProviderSlug(raw: string | null | undefined): boolean {
  if (!raw) return false;
  const compact = raw.toLowerCase().replace(/[^a-z0-9]/g, "");
  if (!compact) return false;
  const stripped = compact.replace(/\d+$/, "");
  return RETIRED_PROVIDER_COMPACTS.has(compact) || RETIRED_PROVIDER_COMPACTS.has(stripped);
}

/**
 * Resolves a canonical provider driver when a thread's provider instance is absent from the local catalog
 * (for example, a remote machine's numbered `antigravity-3` or custom-named account).
 * Priority: explicit `driver` > `providerInstanceId` prefix > `providerName` prefix > `model` inference.
 */
export function resolveFallbackProviderDriver(input: {
  readonly driver?: string | { readonly acpRegistry: { readonly agentId: string } } | null | undefined;
  readonly providerInstanceId?: string | null | undefined;
  readonly providerName?: string | null | undefined;
  readonly model?: string | null | undefined;
}): string | null {
  if (input.driver !== null && input.driver !== undefined) {
    if (typeof input.driver === "object" && "acpRegistry" in input.driver) {
      return "acpRegistry";
    }
    if (typeof input.driver === "string") {
      const trimmed = input.driver.trim();
      if (trimmed.length > 0) {
        if (isRetiredProviderSlug(trimmed)) return null;
        return driverNamedByInstance(trimmed) ?? trimmed;
      }
    }
  }
  if (isRetiredProviderSlug(input.providerInstanceId)) return null;
  const byInstance = input.providerInstanceId ? driverNamedByInstance(input.providerInstanceId) : null;
  if (byInstance !== null) return byInstance;
  if (input.providerName) {
    if (isRetiredProviderSlug(input.providerName)) return null;
    const normalizedName = input.providerName.trim().replace(/\s+/g, "-");
    const byName = normalizedName ? driverNamedByInstance(normalizedName) : null;
    if (byName !== null) return byName;
  }
  return driverNamedByModel(input.model);
}

/** Guard against zero/negative elapsed durations when `child.reported` carries a timestamp <= `child.started`. */
export function shouldClearChildStartedAt(startedAt: string | null, completedAt: string): boolean {
  return startedAt !== null && Date.parse(startedAt) >= Date.parse(completedAt);
}

export type SubagentStatus =
  | "idle"
  | "pending"
  | "running"
  | "waiting"
  | "completed"
  | "failed"
  | "cancelled"
  | "interrupted";

export type SubagentTurnItemStatus = Exclude<SubagentStatus, "idle">;

export function parseRunIdFromByItemId(byItemId: string | null | undefined): string | null {
  if (!byItemId) return null;
  const match = MCP_BY_ITEM_RUN_RE.exec(byItemId);
  const runId = match?.[1]?.trim();
  return runId && runId.length > 0 ? runId : null;
}

export function mapTurnItemStatusToSubagentStatus(status: string): SubagentStatus {
  switch (status) {
    case "idle":
    case "pending":
    case "running":
    case "waiting":
    case "completed":
    case "failed":
    case "cancelled":
    case "interrupted":
      return status;
    default:
      return "running";
  }
}

export function mapSubagentStatusToTurnItemStatus(status: SubagentStatus): SubagentTurnItemStatus {
  switch (status) {
    case "pending":
    case "running":
    case "waiting":
    case "completed":
    case "failed":
    case "cancelled":
    case "interrupted":
      return status;
    case "idle":
      return "completed";
  }
}

export function isTerminalSubagentStatus(status: SubagentStatus): boolean {
  return status === "completed" || status === "failed" || status === "cancelled" || status === "interrupted";
}

export function resolveChildCardSubagentStatus(
  card: ThreadCard,
  reportedStatus?: string,
): SubagentStatus {
  if (card.fenced) return "interrupted";
  if (card.archivedAt !== null) {
    if (card.latestRunOutcome) return mapChildSubagentStatus(card.latestRunOutcome);
    if (reportedStatus) return mapChildSubagentStatus(reportedStatus);
    return "completed";
  }
  if (card.status === "needs_you") return "waiting";
  if (card.status === "queued") return "pending";
  if (card.activeRunId != null || card.status === "running") return "running";
  if (card.status === "failed") return "failed";
  if (reportedStatus) return mapChildSubagentStatus(reportedStatus);
  if (card.latestRunOutcome) return mapChildSubagentStatus(card.latestRunOutcome);
  return "idle";
}

export interface SubagentPrecedenceKey {
  readonly lastSeq: number;
  readonly updatedAtMs: number;
  readonly isTerminal: boolean;
}

/**
 * Shared native subagent tie-breaker: higher `lastSeq` wins, then higher `updatedAtMs`, then a terminal record
 * wins over a non-terminal record. Callers pass their own `isTerminal` classification so both Web's extended
 * status vocabulary (`interrupted_by_restart`, `stopped_by_person`) and the phone's normalized status union
 * preserve their exact semantics.
 */
export function isNewerSubagentRecord(prev: SubagentPrecedenceKey, next: SubagentPrecedenceKey): boolean {
  return (
    next.lastSeq > prev.lastSeq ||
    (next.lastSeq === prev.lastSeq &&
      (next.updatedAtMs > prev.updatedAtMs ||
        (next.updatedAtMs === prev.updatedAtMs && next.isTerminal && !prev.isTerminal)))
  );
}

export interface SubagentTimePort<At> {
  readonly parse: (value: string | null | undefined) => At | null;
  readonly toEpochMs: (value: At) => number;
}

export interface ChildSubagentDraft<At> {
  readonly seq: number;
  lastSeq: number;
  readonly childThreadId: string;
  runId: string | null;
  task: string;
  status: SubagentStatus;
  reportedStatus?: string | undefined;
  result: string | null;
  startedAt: At | null;
  completedAt: At | null;
  updatedAt: At;
}

/** Applies a `child.started` line into a seq-guarded draft map and clears any stale report status. */
export function applyChildStartedDraft<At>(
  drafts: Map<string, ChildSubagentDraft<At>>,
  reportStatusById: Map<string, string>,
  input: {
    readonly seq: number;
    readonly childThreadId: string;
    readonly runId: string | null;
    readonly task: string;
    readonly at: At;
  },
): boolean {
  const existing = drafts.get(input.childThreadId);
  if (existing) {
    // Ignore duplicate or older replayed child.started lines so they never wipe newer report state.
    if (existing.lastSeq >= input.seq) return false;
    reportStatusById.delete(input.childThreadId);
    existing.lastSeq = input.seq;
    existing.runId = input.runId ?? existing.runId;
    existing.task = input.task;
    existing.status = "running";
    delete existing.reportedStatus;
    existing.result = null;
    existing.startedAt = input.at;
    existing.completedAt = null;
    existing.updatedAt = input.at;
    return true;
  }
  reportStatusById.delete(input.childThreadId);
  drafts.set(input.childThreadId, {
    seq: input.seq,
    lastSeq: input.seq,
    childThreadId: input.childThreadId,
    runId: input.runId,
    task: input.task,
    status: "running",
    result: null,
    startedAt: input.at,
    completedAt: null,
    updatedAt: input.at,
  });
  return true;
}

/** Applies a `child.reported` line into a seq-guarded draft map and updates `reportStatusById`. */
export function applyChildReportedDraft<At>(
  drafts: Map<string, ChildSubagentDraft<At>>,
  reportStatusById: Map<string, string>,
  input: {
    readonly seq: number;
    readonly childThreadId: string;
    readonly runId: string | null;
    readonly status: string;
    readonly summary: string;
    readonly at: At;
  },
): boolean {
  const existing = drafts.get(input.childThreadId);
  if (existing && existing.lastSeq > input.seq) return false;
  reportStatusById.set(input.childThreadId, input.status);
  const mappedStatus = mapChildSubagentStatus(input.status);
  const result = input.summary.length > 0 ? input.summary : null;
  if (existing) {
    existing.lastSeq = input.seq;
    existing.status = mappedStatus;
    existing.reportedStatus = input.status;
    existing.result = result;
    existing.completedAt = input.at;
    existing.updatedAt = input.at;
    return true;
  }
  drafts.set(input.childThreadId, {
    seq: input.seq,
    lastSeq: input.seq,
    childThreadId: input.childThreadId,
    runId: input.runId,
    task: "",
    status: mappedStatus,
    reportedStatus: input.status,
    result,
    startedAt: null,
    completedAt: input.at,
    updatedAt: input.at,
  });
  return true;
}

export interface EffectiveChildTiming<At> {
  readonly status: SubagentStatus;
  readonly startedAt: At | null;
  readonly completedAt: At | null;
  readonly updatedAt: At;
  readonly result: string | null;
}

/** Reconciles a `ChildSubagentDraft` with an optional child `ThreadCard` for status, timestamps, and result text. */
export function resolveEffectiveChildTiming<At>(
  draft: ChildSubagentDraft<At>,
  card: ThreadCard | undefined,
  time: SubagentTimePort<At>,
): EffectiveChildTiming<At> {
  const cardUpdatedAt = time.parse(card?.updatedAt);
  const cardStatus = card ? resolveChildCardSubagentStatus(card, draft.reportedStatus) : undefined;
  const cardCompletionAt =
    card !== undefined ? (time.parse(card.latestRunCompletedAt) ?? cardUpdatedAt) : null;
  const cardOlderThanRestart =
    !card?.fenced &&
    draft.status === "running" &&
    draft.startedAt !== null &&
    cardCompletionAt !== null &&
    time.toEpochMs(cardCompletionAt) < time.toEpochMs(draft.startedAt);

  let status: SubagentStatus = draft.status;
  if (cardStatus !== undefined) {
    if (cardStatus === "running" || cardStatus === "pending" || cardStatus === "waiting") {
      status = cardStatus;
    } else if (cardOlderThanRestart) {
      // Child was restarted (new `child.started` after the cached card's last finished run):
      // keep the new run active until a fresh card or wake arrives.
      status = draft.status;
    } else if (
      (cardStatus === "failed" || cardStatus === "interrupted") &&
      cardUpdatedAt !== null &&
      time.toEpochMs(cardUpdatedAt) > time.toEpochMs(draft.updatedAt)
    ) {
      status = cardStatus;
    } else if (draft.reportedStatus !== undefined) {
      status = mapChildSubagentStatus(draft.reportedStatus);
    } else if (cardStatus !== "idle") {
      status = cardStatus;
    } else if (draft.status === "running" && card !== undefined && card.activeRunId == null) {
      // Child card is settled idle with no active run (e.g., report line missing/trimmed on replay).
      status = card.latestRunCompletedAt != null ? "completed" : "idle";
    }
  }
  const startedAt = draft.startedAt ?? time.parse(card?.activeRunStartedAt) ?? time.parse(card?.createdAt);
  const completedAt = isTerminalSubagentStatus(status)
    ? (draft.completedAt ?? time.parse(card?.latestRunCompletedAt) ?? time.parse(card?.updatedAt))
    : null;
  const updatedAt =
    cardUpdatedAt !== null && time.toEpochMs(cardUpdatedAt) > time.toEpochMs(draft.updatedAt)
      ? cardUpdatedAt
      : draft.updatedAt;
  const excerpt = optStr(card?.latestAnswerExcerpt) ?? null;
  const result = draft.result ?? (isTerminalSubagentStatus(status) ? excerpt : null);
  return { status, startedAt, completedAt, updatedAt, result };
}

export interface NativeSubagentCandidate<At> {
  readonly subagentId: string;
  readonly origin: "provider_native" | "app_owned";
  readonly driver: string;
  readonly providerInstanceId: string;
  readonly runId: string | null;
  readonly childThreadId: string | null;
  readonly status: SubagentStatus;
  readonly title: string | null;
  readonly prompt: string;
  readonly model: string | null;
  readonly progress?: string | undefined;
  readonly result: string | null;
  readonly startedAt: At | null;
  readonly completedAt: At | null;
  readonly updatedAt: At;
  readonly lastSeq: number;
}

function earliestAt<At>(a: At | null, b: At | null, toEpochMs: (value: At) => number): At | null {
  if (a === null) return b;
  if (b === null) return a;
  return toEpochMs(a) <= toEpochMs(b) ? a : b;
}

function latestAt<At>(a: At, b: At, toEpochMs: (value: At) => number): At {
  return toEpochMs(a) >= toEpochMs(b) ? a : b;
}

/** Merges a native/direct subagent candidate across caught-up summaries, completed items, and live running items. */
export function mergeNativeSubagentCandidate<At>(
  prev: NativeSubagentCandidate<At> | undefined,
  next: NativeSubagentCandidate<At>,
  options: {
    readonly isLive: boolean;
    readonly activeRunId: string | null;
    readonly toEpochMs: (value: At) => number;
  },
): NativeSubagentCandidate<At> {
  if (!prev) return next;
  const prevMs = options.toEpochMs(prev.updatedAt);
  const nextMs = options.toEpochMs(next.updatedAt);
  if (options.isLive) {
    const reopens = prev.status === "completed" && next.status === "running" && nextMs > prevMs;
    const sameOrNewerRun =
      !prev.runId || !next.runId || prev.runId === next.runId || next.runId === options.activeRunId;
    if (!reopens && (isTerminalSubagentStatus(prev.status) || !sameOrNewerRun || prevMs > nextMs)) {
      return prev;
    }
    return {
      ...next,
      title: next.title ?? prev.title,
      prompt: next.prompt || prev.prompt,
      model: next.model ?? prev.model,
      startedAt: earliestAt(prev.startedAt, next.startedAt, options.toEpochMs),
      updatedAt: latestAt(prev.updatedAt, next.updatedAt, options.toEpochMs),
      lastSeq: prev.lastSeq,
    };
  }
  const newer = isNewerSubagentRecord(
    { lastSeq: prev.lastSeq, updatedAtMs: prevMs, isTerminal: isTerminalSubagentStatus(prev.status) },
    { lastSeq: next.lastSeq, updatedAtMs: nextMs, isTerminal: isTerminalSubagentStatus(next.status) },
  );
  const base = newer ? next : prev;
  const other = newer ? prev : next;
  return {
    ...base,
    title: base.title ?? other.title,
    prompt: base.prompt || other.prompt,
    model: base.model ?? other.model,
    progress: base.progress ?? other.progress,
    result: base.result ?? other.result,
    childThreadId: base.childThreadId ?? other.childThreadId,
    startedAt: earliestAt(prev.startedAt, next.startedAt, options.toEpochMs),
    updatedAt: latestAt(prev.updatedAt, next.updatedAt, options.toEpochMs),
  };
}
