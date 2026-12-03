import { isWebhookDedupeTemplate, scheduledTaskThreadMode } from "@goat/contracts";
import {
  EnvironmentId,
  MAX_WEBHOOK_DELIVERY_AGE_MINUTES,
  type ProjectId,
  ScheduledTaskId,
  type ScheduledTask,
  type ScheduledTaskThreadMode,
  type ScheduledTaskUpsertSchedule,
  type ModelSelection,
  type OrchestrationV2ThreadLaunchWorkspaceStrategy,
  type RuntimeMode,
  type ProviderInteractionMode,
  type ServerSettings,
} from "@goat/contracts";
import {
  parseMaxDeliveryAge,
  parseWebhookFilterDrafts,
  webhookFilterDrafts,
  webhookFilterDraftsChanged,
  type WebhookFilterDraft,
} from "@goat/client-runtime/scheduled-task-webhook";

import {
  resolveProjectSettings,
  type LegacyProjectSettingsFields,
} from "@goat/shared/projectSettings";
import type { ProviderInstanceEntry } from "../../providerInstances";

import type { ResolvedSettingsScope } from "./settingsScope";

export function matchesScheduledTaskScope(
  scope: ResolvedSettingsScope,
  environmentId: EnvironmentId,
  projectId: ProjectId,
): boolean {
  if (scope.kind === "unavailable" || !scope.environmentIds.includes(environmentId)) return false;
  if (scope.kind === "project" || scope.kind === "checkout") {
    return scope.members.some(
      (member) => member.environmentId === environmentId && member.id === projectId,
    );
  }
  return true;
}

export function validateScheduledTasksSearch(raw: Record<string, unknown>) {
  return {
    ...(typeof raw.environmentId === "string" && raw.environmentId.trim()
      ? { environmentId: EnvironmentId.make(raw.environmentId) }
      : {}),
    ...(typeof raw.taskId === "string" && raw.taskId.trim()
      ? { taskId: ScheduledTaskId.make(raw.taskId) }
      : {}),
  };
}

export type ScheduleMode = "fixed" | "interval" | "webhook";
export type WorkspaceMode = "root" | "worktree" | "existing_worktree";

export interface DraftState {
  readonly editingId: string | null;
  readonly title: string;
  readonly prompt: string;
  readonly enabled: boolean;
  readonly notificationPolicy: string;
  readonly scheduleMode: ScheduleMode;
  readonly intervalMinutes: string;
  readonly timeOfDay: string;
  readonly weekdays: ReadonlySet<number>;
  readonly projectId: string;
  readonly threadId: string;
  /** The thread the form opened with, so a save can tell a cleared destination from an unbound one. */
  readonly savedThreadId: string;
  readonly threadMode: ScheduledTaskThreadMode;
  /** Set when leaving the thread dropped Important updates, so the form can say so. */
  readonly notificationPolicyReset?: boolean;
  readonly workspaceMode: WorkspaceMode;
  readonly baseRef: string;
  readonly startFromOrigin: boolean;
  readonly existingWorktreePath: string;
  readonly modelSelection: ModelSelection | null;
  readonly runtimeMode: RuntimeMode;
  readonly interactionMode: ProviderInteractionMode;
  readonly signatureEnabled: boolean;
  readonly signatureHeader: string;
  readonly signatureEncoding: "hex" | "base64";
  readonly signaturePrefix: string;
  /** Write-only: empty keeps the secret already stored on the server. */
  readonly signatureSecret: string;
  readonly maxDeliveryAgeMinutes: string;
  readonly replayKey: string;
  readonly coalesceKey: string;
  readonly coalesceWindowSeconds: string;
  readonly filters: ReadonlyArray<WebhookFilterDraft>;
  /** The filter rows the form opened with. */
  readonly savedFilters: ReadonlyArray<WebhookFilterDraft>;
}

const WEBHOOK_SIGNATURE_DEFAULTS = {
  signatureHeader: "x-hub-signature-256",
  signatureEncoding: "hex",
  signaturePrefix: "sha256=",
} as const;

type Translate = (source: string, values?: Record<string, string | number>) => string;
const sourceText: Translate = (source, values) =>
  source.replace(/\{(\w+)\}/gu, (match, key: string) => String(values?.[key] ?? match));

export function localizedWebhookFilters(drafts: ReadonlyArray<WebhookFilterDraft>, gt: Translate) {
  return parseWebhookFilterDrafts(drafts, {
    limit: (max) => gt("Use at most {max} filters.", { max }),
    invalid: (number, op) =>
      op === "exists"
        ? gt("Filter {number} needs a path under body, headers or query.", { number })
        : op === "in"
          ? gt(
              "Filter {number} needs a path under body, headers or query, and at least one value.",
              { number },
            )
          : gt("Filter {number} needs a path under body, headers or query, and a value.", {
              number,
            }),
  });
}

export function webhookDraftErrors(draft: DraftState, gt: Translate = sourceText) {
  if (draft.scheduleMode !== "webhook") return [];
  if (parseMaxDeliveryAge(draft.maxDeliveryAgeMinutes) === undefined)
    return [
      {
        title: gt("Invalid age limit"),
        description: gt("Enter whole minutes from 1 to {max}, or leave it blank.", {
          max: MAX_WEBHOOK_DELIVERY_AGE_MINUTES,
        }),
      },
    ];
  const errors: Array<{ title: string; description: string }> = [];
  for (const [label, value] of [
    [gt("Duplicate request key"), draft.replayKey],
    [gt("Coalesce key"), draft.coalesceKey],
  ] as const) {
    if (value.trim() && !isWebhookDedupeTemplate(value.trim()))
      errors.push({
        title: gt("Invalid webhook settings"),
        description: gt("{label} must contain a valid request placeholder.", { label }),
      });
  }
  const window = draft.coalesceWindowSeconds.trim();
  if (window && (!Number.isInteger(Number(window)) || Number(window) < 10 || Number(window) > 3600))
    errors.push({
      title: gt("Invalid webhook settings"),
      description: gt("Coalesce window must be whole seconds from 10 to 3600."),
    });
  return errors;
}

export function webhookDeliveryLabel(
  delivery: {
    readonly outcome: string;
    readonly pendingWindow?: boolean | undefined;
    readonly firingAccepted?: boolean | undefined;
  },
  routineMode?: ScheduledTask["routineMode"],
  gt: Translate = sourceText,
) {
  if (delivery.outcome === "accepted") {
    if (delivery.pendingWindow) return gt("Opened window");
    return routineMode === "work" && delivery.firingAccepted !== true ? gt("Accepted") : gt("Ran");
  }
  const labels: Record<string, string> = {
    dispatch_failed: gt("Run failed"),
    duplicate: gt("Duplicate"),
    coalesced: gt("Coalesced"),
    filtered: gt("Filtered"),
    rejected_signature: gt("Bad signature"),
    disabled: gt("Task paused"),
    rate_limited: gt("Rate limited"),
    expired: gt("Too old"),
  };
  return labels[delivery.outcome] ?? delivery.outcome.replaceAll("_", " ");
}

export function scheduleFromDraft(draft: DraftState): ScheduledTaskUpsertSchedule | null {
  if (draft.scheduleMode === "webhook") {
    if (webhookDraftErrors(draft).length > 0) return null;
    const maxDeliveryAgeMinutes = parseMaxDeliveryAge(draft.maxDeliveryAgeMinutes);
    const replayKey = draft.replayKey.trim();
    const coalesceKey = draft.coalesceKey.trim();
    const coalesceWindowSeconds = draft.coalesceWindowSeconds.trim()
      ? Number(draft.coalesceWindowSeconds)
      : undefined;
    if (maxDeliveryAgeMinutes === undefined) return null;
    const parsedFilters = parseWebhookFilterDrafts(draft.filters);
    if (!("filters" in parsedFilters)) return null;
    const secret = draft.signatureSecret.trim();
    return {
      type: "webhook",
      signature: draft.signatureEnabled
        ? {
            header: draft.signatureHeader.trim(),
            encoding: draft.signatureEncoding,
            prefix: draft.signaturePrefix,
            ...(secret ? { secret } : {}),
          }
        : null,
      maxDeliveryAgeMinutes,
      ...(replayKey || coalesceKey || coalesceWindowSeconds !== undefined
        ? {
            dedupe: {
              ...(replayKey ? { replayKey } : {}),
              ...(coalesceKey ? { coalesceKey } : {}),
              ...(coalesceWindowSeconds === undefined ? {} : { coalesceWindowSeconds }),
            },
          }
        : { dedupe: {} }),
      // Only edited filters are sent; the server keeps the stored ones otherwise.
      ...(webhookFilterDraftsChanged(draft.savedFilters, draft.filters)
        ? { filters: parsedFilters.filters }
        : {}),
    };
  }
  if (draft.scheduleMode === "interval") {
    const everyMs = Math.round(Number(draft.intervalMinutes) * 60_000);
    return { type: "interval", everyMs };
  }
  const selectedEveryDay = draft.weekdays.size === 0 || draft.weekdays.size === 7;
  return {
    type: "fixed_time",
    timeOfDay: draft.timeOfDay || "09:00",
    ...(selectedEveryDay ? {} : { weekdays: [...draft.weekdays].toSorted() }),
  };
}

export function taskToDraft(task: ScheduledTask): DraftState {
  const schedule = task.schedule;
  const filters = webhookFilterDrafts(schedule.type === "webhook" ? schedule.filters : undefined);
  const weekdays =
    schedule.type === "fixed_time" && schedule.weekdays && schedule.weekdays.length > 0
      ? new Set(schedule.weekdays)
      : new Set([0, 1, 2, 3, 4, 5, 6]);
  return {
    editingId: task.id,
    title: task.title,
    prompt: task.prompt,
    enabled: task.enabled,
    notificationPolicy: task.notificationPolicy ?? "all_runs",
    scheduleMode:
      schedule.type === "interval" ? "interval" : schedule.type === "webhook" ? "webhook" : "fixed",
    intervalMinutes:
      schedule.type === "interval" ? String(Math.max(1, schedule.everyMs / 60_000)) : "15",
    // A time input shows nothing for an unpadded hour such as 9:05, which agents may save.
    timeOfDay: schedule.type === "fixed_time" ? schedule.timeOfDay.padStart(5, "0") : "09:00",
    weekdays,
    projectId: task.projectId,
    threadId: task.threadId ?? "",
    savedThreadId: task.threadId ?? "",
    threadMode: scheduledTaskThreadMode(task),
    workspaceMode: task.workspaceStrategy.type,
    baseRef: task.workspaceStrategy.type === "worktree" ? task.workspaceStrategy.baseRef : "",
    startFromOrigin:
      task.workspaceStrategy.type === "worktree"
        ? (task.workspaceStrategy.startFromOrigin ?? false)
        : true,
    existingWorktreePath:
      task.workspaceStrategy.type === "existing_worktree"
        ? task.workspaceStrategy.worktreePath
        : "",
    modelSelection: task.modelSelection,
    runtimeMode: task.runtimeMode,
    interactionMode: task.interactionMode,
    ...(schedule.type === "webhook" && schedule.signature !== null
      ? {
          signatureEnabled: true,
          signatureHeader: schedule.signature.header,
          signatureEncoding: schedule.signature.encoding,
          signaturePrefix: schedule.signature.prefix,
        }
      : { signatureEnabled: false, ...WEBHOOK_SIGNATURE_DEFAULTS }),
    signatureSecret: "",
    replayKey: schedule.type === "webhook" ? (schedule.dedupe?.replayKey ?? "") : "",
    coalesceKey: schedule.type === "webhook" ? (schedule.dedupe?.coalesceKey ?? "") : "",
    coalesceWindowSeconds:
      schedule.type === "webhook" && schedule.dedupe?.coalesceWindowSeconds !== undefined
        ? String(schedule.dedupe.coalesceWindowSeconds)
        : "",
    maxDeliveryAgeMinutes:
      schedule.type === "webhook" && schedule.maxDeliveryAgeMinutes != null
        ? String(schedule.maxDeliveryAgeMinutes)
        : "",
    filters,
    savedFilters: filters,
  };
}

export function scheduledTaskDefaultModel(
  settings: ServerSettings,
  project: (LegacyProjectSettingsFields & { readonly id: ProjectId }) | null,
  entries: readonly ProviderInstanceEntry[],
): ModelSelection | null {
  const available = entries.filter(
    (entry) =>
      entry.enabled &&
      entry.installed &&
      entry.isAvailable &&
      entry.snapshot.auth.status !== "unauthenticated",
  );
  const configured = resolveProjectSettings(settings, project?.id ?? null, project).settings
    .defaultModelSelection;
  for (const selection of [configured, settings.defaultModelSelection]) {
    if (
      selection &&
      available.some(
        (entry) =>
          entry.instanceId === selection.instanceId &&
          entry.models.find((model) => model.slug === selection.model)?.isLegacy !== true,
      )
    )
      return selection;
  }
  const models = available.flatMap((entry) =>
    entry.models
      .filter((model) => !model.isLegacy)
      .map((model) => ({ instanceId: entry.instanceId, model })),
  );
  const fallback = models.find(({ model }) => model.isDefault) ?? models[0];
  return fallback ? { instanceId: fallback.instanceId, model: fallback.model.slug } : null;
}

/**
 * A new task's project: a pinned open project, then any open one. An archived
 * project only when Settings is scoped to it, so that scope can still save.
 */
export function defaultScheduledTaskProjectId<
  TProject extends {
    readonly id: ProjectId;
    readonly pinnedAt?: string | null | undefined;
    readonly archivedAt?: string | null | undefined;
  },
>(scopedProjects: ReadonlyArray<TProject>, scope: ResolvedSettingsScope): ProjectId | "" {
  const open = scopedProjects.filter((project) => project.archivedAt == null);
  const scopedToProject = scope.kind === "project" || scope.kind === "checkout";
  return (
    (
      open.find((project) => project.pinnedAt != null) ??
      open[0] ??
      (scopedToProject ? scopedProjects[0] : undefined)
    )?.id ?? ""
  );
}
export const EMPTY_DRAFT: DraftState = {
  editingId: null,
  title: "",
  prompt: "",
  enabled: true,
  notificationPolicy: "all_runs",
  scheduleMode: "fixed",
  intervalMinutes: "15",
  timeOfDay: "09:00",
  weekdays: new Set([1, 2, 3, 4, 5]),
  projectId: "",
  threadId: "",
  savedThreadId: "",
  threadMode: "new_thread",
  workspaceMode: "worktree",
  baseRef: "",
  startFromOrigin: true,
  existingWorktreePath: "",
  modelSelection: null,
  runtimeMode: "full-access",
  interactionMode: "default",
  signatureEnabled: false,
  ...WEBHOOK_SIGNATURE_DEFAULTS,
  signatureSecret: "",
  maxDeliveryAgeMinutes: "",
  replayKey: "",
  coalesceKey: "",
  coalesceWindowSeconds: "",
  filters: [],
  savedFilters: [],
};

export function workspaceStrategyFromDraft(
  draft: DraftState,
): OrchestrationV2ThreadLaunchWorkspaceStrategy {
  if (draft.workspaceMode === "root") return { type: "root" };
  if (draft.workspaceMode === "existing_worktree")
    return { type: "existing_worktree", worktreePath: draft.existingWorktreePath.trim() };
  return {
    type: "worktree",
    baseRef: draft.baseRef.trim() || "main",
    startFromOrigin: draft.startFromOrigin,
  };
}

/** A draft that keeps a thread again drops the reset notice: its reason no longer holds. */
const settleNotice = (draft: DraftState): DraftState =>
  draft.threadId !== "" && draft.threadMode !== "new_thread"
    ? { ...draft, notificationPolicyReset: false }
    : draft;

/**
 * Destination shows what the save stores. Important updates needs a thread, so a new thread each
 * run drops it to All runs. A one-thread mode keeps the saved thread unless the project changed,
 * as the server does, so a draft cleared by "Run in new threads" gets it back.
 */
export const withThreadMode = (
  draft: DraftState,
  threadMode: ScheduledTaskThreadMode,
  saved?: Pick<ScheduledTask, "threadId" | "projectId"> | null,
): DraftState =>
  threadMode === "new_thread"
    ? draft.notificationPolicy === "important_updates"
      ? { ...draft, threadMode, notificationPolicy: "all_runs", notificationPolicyReset: true }
      : { ...draft, threadMode }
    : settleNotice(
        draft.threadId === "" && saved?.threadId && draft.projectId === saved.projectId
          ? { ...draft, threadMode, threadId: saved.threadId }
          : { ...draft, threadMode },
      );

/**
 * A task moved to another project leaves its thread on save, as the server does, so the draft
 * leaves it now, with the same Important updates reset; the saved project gets it back. Callers
 * pass the saved task only for a server with thread modes; an older server keeps the thread.
 */
export const withProject = (
  draft: DraftState,
  projectId: string,
  saved?: Pick<ScheduledTask, "threadId" | "projectId"> | null,
): DraftState => {
  if (projectId === draft.projectId) return draft;
  const moved = { ...draft, projectId, baseRef: "", existingWorktreePath: "" };
  if (!saved?.threadId) return moved;
  if (projectId === saved.projectId)
    return draft.threadId === "" && draft.threadMode !== "new_thread"
      ? settleNotice({ ...moved, threadId: saved.threadId })
      : moved;
  if (draft.threadId === "") return moved;
  return draft.notificationPolicy === "important_updates"
    ? { ...moved, threadId: "", notificationPolicy: "all_runs", notificationPolicyReset: true }
    : { ...moved, threadId: "" };
};

// Still bound to its GOAT Bot conversation; moved to new threads it is an ordinary task again.
export const isBotRoutineDraft = (
  liveTask: ScheduledTask | null | undefined,
  draft: Pick<DraftState, "threadId">,
) =>
  liveTask?.goatBotRoutine === true &&
  draft.threadId !== "" &&
  draft.threadId === liveTask.threadId;

/** A run time as "in 5 min", "in 23 hours" or "in 2 days". Days stay numeric: a run later today is never "tomorrow". */
export function formatScheduledRelativeTime(diffMs: number, locale: string): string {
  const auto = new Intl.RelativeTimeFormat(locale, { numeric: "auto", style: "short" });
  const minutes = Math.ceil(diffMs / 60_000);
  if (minutes === 0) return auto.format(0, "second");
  if (Math.abs(minutes) < 60) return auto.format(minutes, "minute");
  const always = new Intl.RelativeTimeFormat(locale, { numeric: "always", style: "short" });
  const round = (value: number) => (diffMs > 0 ? Math.round(value) : Math.ceil(value));
  if (Math.abs(diffMs) < 86_400_000) return always.format(round(diffMs / 3_600_000), "hour");
  return always.format(round(diffMs / 86_400_000), "day");
}
