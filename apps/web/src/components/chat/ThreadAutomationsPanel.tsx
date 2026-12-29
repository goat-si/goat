// GOAT 2 seam (lane F, docs/PROVENANCE.md bridge table): v1 components/chat/ThreadAutomationsPanel.tsx @916b5ccc1b2.
import "../../i18n/groups/automations.ts";
import { useState, useSyncExternalStore, type Dispatch, type SetStateAction } from "react";
import type { EnvironmentId, ThreadId } from "@goat2/contracts";
import { isKnownTurnItem } from "@goat2/contracts-rs";
import { useOptionalHostClient } from "../../host/HostProvider.tsx";
import type { LogLine } from "../../host/wire.ts";
import { useWebT, webT, type WebTranslationKey } from "../../i18n/index.ts";
import { CalendarClockIcon, PlayIcon, Settings2Icon } from "../solar";
import { ThreadDetailsControl } from "./ThreadDetailsControl";
import { ThreadDetailsSection } from "./ThreadDetailsSection";
import {
  THREAD_DETAILS_PANEL_ICON_CLASS,
  THREAD_DETAILS_PANEL_ROW_CONTENT_CLASS,
} from "./threadDetailsPanelStyles";
import { cn } from "../../lib/utils";
import { asRecord, asNonEmptyString as readString } from "~/lib/records.ts";

export type ThreadAutomationStatus = "idle" | "running" | "success" | "error" | "paused";

export interface ThreadAutomationItem {
  readonly id: string;
  readonly title: string;
  readonly cadence: string;
  readonly nextRunLabel?: string | null;
  readonly status?: ThreadAutomationStatus;
  readonly enabled: boolean;
}

export interface ThreadAutomationsPanelProps {
  readonly environmentId?: EnvironmentId | string;
  readonly threadId?: ThreadId | string;
  readonly automations?: ReadonlyArray<ThreadAutomationItem>;
  readonly hideWhenEmpty?: boolean;
  readonly error?: string | null;
  readonly onToggleEnabled?: (automationId: string, enabled: boolean) => void | Promise<void>;
  readonly onRunNow?: (automationId: string) => void | Promise<void>;
  readonly onManage?: () => void;
}

const EMPTY_AUTOMATIONS: ReadonlyArray<ThreadAutomationItem> = [];
const EMPTY_LINES: ReadonlyArray<LogLine> = [];
/** The busy mark of "Pause all", beside the ids of single routines. */
const PAUSE_ALL = "pause-all";
const NO_SUBSCRIBE = () => () => {};
const automationsByThread = new Map<string, ReadonlyArray<ThreadAutomationItem>>();
const listeners = new Set<() => void>();

const GOAT_CALL_TOOL_RE =
  /^(?:(?:mcp[-_]{1,2})?goat(?:__|[-_.:/ ]|\s*·\s*)|goat-\S+_)?goat[._]call$/iu;

function formatCadence(rawSchedule: unknown, fallbackCadence: string | null): string {
  if (fallbackCadence) return fallbackCadence;
  if (typeof rawSchedule === "string" && rawSchedule.trim()) return rawSchedule.trim();
  const obj = asRecord(rawSchedule);
  if (!obj) return webT("automations.cadence.scheduled");
  const kind = readString(obj.type)?.toLowerCase();
  if (kind === "interval") {
    const everyMs = typeof obj.everyMs === "number" && Number.isFinite(obj.everyMs) ? obj.everyMs : null;
    if (everyMs !== null && everyMs > 0) {
      if (everyMs >= 86_400_000) {
        const days = Math.round(everyMs / 86_400_000);
        return days === 1
          ? webT("automations.cadence.everyDay")
          : webT("automations.cadence.everyDays", { count: days });
      }
      if (everyMs >= 3_600_000) {
        return webT("automations.cadence.everyHours", { count: Math.round(everyMs / 3_600_000) });
      }
      if (everyMs >= 60_000) {
        return webT("automations.cadence.everyMinutes", { count: Math.round(everyMs / 60_000) });
      }
      return webT("automations.cadence.everySeconds", { count: Math.max(1, Math.round(everyMs / 1000)) });
    }
  }
  const cron = readString(obj.cron) ?? readString(obj.expression);
  if (cron) return cron;
  const at = readString(obj.timeOfDay) ?? readString(obj.at) ?? readString(obj.runAt);
  if (at) return at;
  return webT("automations.cadence.scheduled");
}

function mapAutomationStatus(raw: unknown): ThreadAutomationStatus {
  if (typeof raw !== "string") return "idle";
  const lower = raw.toLowerCase();
  if (lower === "running" || lower === "in_progress") return "running";
  if (lower === "success" || lower === "succeeded" || lower === "completed" || lower === "active") {
    return "success";
  }
  if (lower === "error" || lower === "failed") return "error";
  if (lower === "paused" || lower === "disabled") return "paused";
  return "idle";
}

function classifyScheduleAction(
  toolName: string,
  rawInput: Record<string, unknown> | null,
): { readonly op: "create" | "list" | "update" | "delete" | "run"; readonly args: Record<string, unknown> | null } | null {
  const direct = toolName.trim().toLowerCase();
  const resolveOp = (name: string): "create" | "list" | "update" | "delete" | "run" | null => {
    if (name.includes("schedule.create") || name.includes("schedule_create") || name.includes("create_scheduled_task")) {
      return "create";
    }
    if (name.includes("schedule.list") || name.includes("schedule_list") || name.includes("list_scheduled_tasks")) {
      return "list";
    }
    if (name.includes("schedule.update") || name.includes("schedule_update") || name.includes("update_scheduled_task")) {
      return "update";
    }
    if (
      name.includes("schedule.delete") ||
      name.includes("schedule_delete") ||
      name.includes("schedule.cancel") ||
      name.includes("schedule_cancel") ||
      name.includes("delete_scheduled_task")
    ) {
      return "delete";
    }
    if (name.includes("schedule.run") || name.includes("schedule_run") || name.includes("run_scheduled_task")) {
      return "run";
    }
    return null;
  };
  const directOp = resolveOp(direct);
  if (directOp) return { op: directOp, args: rawInput };
  if (GOAT_CALL_TOOL_RE.test(toolName.trim())) {
    const path = readString(rawInput?.path)?.toLowerCase();
    if (path) {
      const pathOp = resolveOp(path);
      if (pathOp) {
        return { op: pathOp, args: asRecord(rawInput?.args) ?? rawInput };
      }
    }
  }
  return null;
}

function unwrapOutputPayload(output: unknown): Record<string, unknown> | null {
  const root = asRecord(output);
  if (!root) return null;
  if (root.status === "error" || root.isError === true) return null;
  const structured = asRecord(root.structuredContent);
  if (structured) {
    if (structured.status === "error") return null;
    return asRecord(structured.value) ?? asRecord(structured.result) ?? structured;
  }
  return asRecord(root.value) ?? asRecord(root.result) ?? root;
}

function taskRecordToItem(
  task: Record<string, unknown>,
  fallbackArgs: Record<string, unknown> | null,
  fallbackId: string,
): ThreadAutomationItem | null {
  const id =
    readString(task.scheduledTaskId) ??
    readString(task.id) ??
    readString(fallbackArgs?.scheduledTaskId) ??
    fallbackId;
  const title =
    readString(task.title) ??
    readString(fallbackArgs?.title) ??
    readString(task.prompt) ??
    readString(fallbackArgs?.prompt);
  if (!title) return null;
  const cadence = formatCadence(
    task.schedule ?? fallbackArgs?.schedule,
    readString(task.cadence) ?? readString(fallbackArgs?.cadence),
  );
  const enabled =
    typeof task.enabled === "boolean"
      ? task.enabled
      : typeof fallbackArgs?.enabled === "boolean"
        ? fallbackArgs.enabled
        : true;
  const nextRunLabel = readString(task.nextRunLabel) ?? readString(task.nextRunAt);
  const status = mapAutomationStatus(task.lastRunStatus ?? task.status);
  return {
    id,
    title,
    cadence,
    ...(nextRunLabel ? { nextRunLabel } : {}),
    status,
    enabled,
  };
}

/** Extracts active thread automations from live host schedule.* tool invocations in thread log lines. */
export function extractThreadAutomationsFromLines(
  lines: ReadonlyArray<LogLine>,
  threadId?: string,
): ReadonlyArray<ThreadAutomationItem> {
  if (lines.length === 0) return EMPTY_AUTOMATIONS;
  const byId = new Map<string, ThreadAutomationItem>();
  for (const line of lines) {
    if (line.type !== "item.completed" || !isKnownTurnItem(line.item)) continue;
    const item = line.item;
    if (item.type !== "dynamic_tool" || !item.toolName || item.status === "failed") continue;
    const rawInput = asRecord(item.input);
    const classified = classifyScheduleAction(item.toolName, rawInput);
    if (!classified) continue;
    const payload = unwrapOutputPayload(item.output);
    const rawOutput = asRecord(item.output);
    if (rawOutput && (rawOutput.status === "error" || rawOutput.isError === true)) continue;

    if (classified.op === "delete") {
      const targetId =
        readString(payload?.scheduledTaskId) ??
        readString(payload?.id) ??
        readString(classified.args?.scheduledTaskId) ??
        readString(classified.args?.id);
      if (targetId) byId.delete(targetId);
      continue;
    }

    if (classified.op === "list") {
      const list = Array.isArray(payload?.tasks)
        ? payload.tasks
        : Array.isArray(payload?.automations)
          ? payload.automations
          : null;
      if (!list) continue;
      for (let i = 0; i < list.length; i += 1) {
        const taskRec = asRecord(list[i]);
        if (!taskRec) continue;
        const bound = readString(taskRec.boundThreadId);
        // Only surface schedules explicitly bound to this thread so global/other-thread schedules never bleed across threads.
        if (threadId && bound !== threadId) continue;
        const mapped = taskRecordToItem(taskRec, null, `${item.id}:${i}`);
        if (mapped) byId.set(mapped.id, mapped);
      }
      continue;
    }

    if (classified.op === "run") {
      const targetId =
        readString(payload?.scheduledTaskId) ??
        readString(classified.args?.scheduledTaskId);
      if (targetId) {
        const existing = byId.get(targetId);
        if (existing) {
          byId.set(targetId, {
            ...existing,
            status: mapAutomationStatus(payload?.lastRunStatus ?? payload?.status ?? "running"),
          });
        }
      }
      continue;
    }

    // create or update
    const taskObj = asRecord(payload?.task) ?? payload ?? {};
    const bound = readString(taskObj.boundThreadId);
    if (threadId && bound && bound !== threadId) continue;
    const targetId =
      readString(taskObj.scheduledTaskId) ??
      readString(taskObj.id) ??
      readString(classified.args?.scheduledTaskId) ??
      item.id;
    const existing = byId.get(targetId);
    if (classified.op === "update" && existing) {
      const nextEnabled =
        typeof taskObj.enabled === "boolean"
          ? taskObj.enabled
          : typeof classified.args?.enabled === "boolean"
            ? classified.args.enabled
            : existing.enabled;
      const nextTitle =
        readString(taskObj.title) ?? readString(classified.args?.title) ?? existing.title;
      const nextCadence =
        taskObj.schedule !== undefined || classified.args?.schedule !== undefined
          ? formatCadence(taskObj.schedule ?? classified.args?.schedule, readString(taskObj.cadence))
          : existing.cadence;
      const nextRunLabel =
        readString(taskObj.nextRunLabel) ?? readString(taskObj.nextRunAt) ?? existing.nextRunLabel;
      const nextStatus =
        taskObj.lastRunStatus !== undefined || taskObj.status !== undefined
          ? mapAutomationStatus(taskObj.lastRunStatus ?? taskObj.status)
          : existing.status;
      byId.set(targetId, {
        ...existing,
        title: nextTitle,
        cadence: nextCadence,
        enabled: nextEnabled,
        ...(nextRunLabel !== undefined ? { nextRunLabel } : {}),
        ...(nextStatus !== undefined ? { status: nextStatus } : {}),
      });
    } else {
      const mapped = taskRecordToItem(taskObj, classified.args, targetId);
      if (mapped) byId.set(mapped.id, mapped);
    }
  }
  return byId.size > 0 ? [...byId.values()] : EMPTY_AUTOMATIONS;
}

function notifyListeners() {
  for (const listener of listeners) listener();
}

export function setThreadAutomations(
  threadId: string,
  items: ReadonlyArray<ThreadAutomationItem>,
): void {
  if (items.length === 0) {
    automationsByThread.delete(threadId);
  } else {
    automationsByThread.set(threadId, [...items]);
  }
  notifyListeners();
}

export function clearThreadAutomations(threadId?: string): void {
  if (threadId === undefined) {
    automationsByThread.clear();
  } else {
    automationsByThread.delete(threadId);
  }
  notifyListeners();
}

function subscribeAutomations(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

function useStoredThreadAutomations(
  threadId: string | undefined,
): ReadonlyArray<ThreadAutomationItem> {
  return useSyncExternalStore(
    subscribeAutomations,
    () => (threadId ? (automationsByThread.get(threadId) ?? EMPTY_AUTOMATIONS) : EMPTY_AUTOMATIONS),
    () => EMPTY_AUTOMATIONS,
  );
}

const STATUS_LABEL_KEY: Record<ThreadAutomationStatus, WebTranslationKey> = {
  idle: "automations.status.idle",
  running: "automations.status.running",
  success: "automations.status.success",
  error: "automations.status.error",
  paused: "automations.status.paused",
};

function resolvedStatus(item: ThreadAutomationItem): ThreadAutomationStatus {
  if (!item.enabled) return "paused";
  return item.status ?? "idle";
}

/**
 * PHIL-02 Default Is Silent: a schedule waiting for its next run (idle) or whose last run went fine (success) shows
 * nothing. Running and paused name themselves in muted ink, a failed run in danger red (PHIL-03, INV-03: no badge
 * border, no colored dot).
 */
function automationStatusTone(status: ThreadAutomationStatus): string | null {
  if (status === "idle" || status === "success") return null;
  return status === "error" ? "text-destructive" : "text-muted-foreground";
}

/** The routines "Pause all" turned off, and how long the thread's log was then. */
interface PausedAll {
  readonly thread: string;
  readonly ids: ReadonlySet<string>;
  readonly lineCount: number;
}

/** Shows what "Pause all" did: the log does not tell. A schedule call after it does, and wins. */
function withPausedAll(
  items: ReadonlyArray<ThreadAutomationItem>,
  paused: PausedAll | null,
  thread: string | undefined,
  lines: ReadonlyArray<LogLine>,
): ReadonlyArray<ThreadAutomationItem> {
  if (paused === null || paused.thread !== thread) return items;
  const since = extractThreadAutomationsFromLines(lines.slice(paused.lineCount), thread);
  const changed = new Set(since.map((item) => item.id));
  return items.map((item) => (paused.ids.has(item.id) && !changed.has(item.id) ? { ...item, enabled: false } : item));
}

interface AutomationActionContext {
  readonly props: ThreadAutomationsPanelProps;
  readonly busyId: string | null;
  readonly t: ReturnType<typeof useWebT>;
  readonly setBusyId: Dispatch<SetStateAction<string | null>>;
  readonly setActionError: Dispatch<SetStateAction<string | null>>;
}

// The panel's async handlers live outside the component: React Compiler does not compile try/finally.
async function toggleAutomation({ props, busyId, t, setBusyId, setActionError }: AutomationActionContext, item: ThreadAutomationItem) {
  if (!props.onToggleEnabled || busyId !== null) return;
  setBusyId(item.id);
  setActionError(null);
  try {
    await props.onToggleEnabled(item.id, !item.enabled);
  } catch (error) {
    setActionError(error instanceof Error ? error.message : t("automations.error.update"));
  } finally {
    setBusyId(null);
  }
}

async function runAutomationNow({ props, busyId, t, setBusyId, setActionError }: AutomationActionContext, item: ThreadAutomationItem) {
  if (!props.onRunNow || busyId !== null) return;
  setBusyId(item.id);
  setActionError(null);
  try {
    await props.onRunNow(item.id);
  } catch (error) {
    setActionError(error instanceof Error ? error.message : t("automations.error.run"));
  } finally {
    setBusyId(null);
  }
}

export function ThreadAutomationsPanel(props: ThreadAutomationsPanelProps) {
  const t = useWebT();
  const client = useOptionalHostClient();
  const threadKey = typeof props.threadId === "string" ? props.threadId : undefined;
  const storedItems = useStoredThreadAutomations(threadKey);

  const canReadSnapshot =
    client !== null &&
    threadKey !== undefined &&
    typeof client.subscribe === "function" &&
    typeof client.getSnapshot === "function";

  const [pausedAll, setPausedAll] = useState<PausedAll | null>(null);
  const needsLiveLines =
    canReadSnapshot &&
    ((props.automations === undefined && storedItems.length === 0) ||
      (pausedAll !== null && pausedAll.thread === threadKey));

  const liveLines = useSyncExternalStore(
    needsLiveLines ? client.subscribe : NO_SUBSCRIBE,
    () =>
      needsLiveLines
        ? (client.getSnapshot().state.threads[threadKey]?.lines ?? EMPTY_LINES)
        : EMPTY_LINES,
    () => EMPTY_LINES,
  );

  const liveItems =
    props.automations === undefined && storedItems.length === 0
      ? extractThreadAutomationsFromLines(liveLines, threadKey)
      : EMPTY_AUTOMATIONS;
  const items = withPausedAll(
    props.automations ?? (storedItems.length > 0 ? storedItems : liveItems),
    pausedAll,
    threadKey,
    liveLines,
  );
  const [busyId, setBusyId] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);

  const displayError = props.error ?? actionError;
  const hideWhenEmpty = props.hideWhenEmpty ?? true;
  if (hideWhenEmpty && items.length === 0 && !displayError) {
    return null;
  }

  const scheduleSubtitle = (item: ThreadAutomationItem): string => {
    if (!item.enabled) return t("automations.cadence.paused", { cadence: item.cadence });
    if (item.nextRunLabel) {
      return t("automations.cadence.next", { cadence: item.cadence, next: item.nextRunLabel });
    }
    return item.cadence;
  };

  // The routines of a thread on another machine are that machine's.
  const remote = canReadSnapshot && client.getSnapshot().state.cards[threadKey]?.machine !== undefined;
  const canPauseAll = canReadSnapshot && !remote && items.some((item) => item.enabled);
  const handlePauseAll = async () => {
    if (!canPauseAll || busyId !== null) return;
    setBusyId(PAUSE_ALL);
    setActionError(null);
    await client.command({ type: "pause_thread_automations", threadId: threadKey }).then(
      (result) => {
        const ids = result.ok ? result.value?.pausedScheduledTaskIds : undefined;
        const lineCount = client.getSnapshot().state.threads[threadKey]?.lines.length ?? 0;
        if (ids) setPausedAll({ thread: threadKey, ids: new Set(ids), lineCount });
        else setActionError(result.error?.message ?? t("automations.error.update"));
      },
      () => setActionError(t("automations.error.update")),
    );
    setBusyId(null);
  };

  const handleToggle = (item: ThreadAutomationItem) => toggleAutomation({ props, busyId, t, setBusyId, setActionError }, item);
  const handleRunNow = (item: ThreadAutomationItem) => runAutomationNow({ props, busyId, t, setBusyId, setActionError }, item);

  return (
    <ThreadDetailsSection
      headingId="thread-details-automations-heading"
      title={t("automations.title")}
      data-thread-automations-panel=""
      actions={
        canPauseAll || props.onManage ? (
          <>
            {canPauseAll ? (
              <ThreadDetailsControl
                size="xs"
                variant="ghost"
                part="meta"
                data-thread-automations-pause-all=""
                disabled={busyId !== null}
                onClick={() => void handlePauseAll()}
              >
                {t("automations.action.pauseAll")}
              </ThreadDetailsControl>
            ) : null}
            {props.onManage ? (
              <ThreadDetailsControl
                size="icon-xs"
                variant="ghost"
                part="icon"
                aria-label={t("automations.manageAria")}
                onClick={props.onManage}
              >
                <Settings2Icon className="size-3.5" aria-hidden />
              </ThreadDetailsControl>
            ) : null}
          </>
        ) : undefined
      }
    >
      {displayError ? (
        <p role="alert" className="px-2.5 py-1.5 text-2xs text-destructive">
          {displayError}
        </p>
      ) : null}

      {items.length === 0 ? (
        <div
          data-thread-automations-empty=""
          className="flex items-start gap-2.5 rounded-lg px-2.5 py-2 text-left"
        >
          <CalendarClockIcon
            className={cn(THREAD_DETAILS_PANEL_ICON_CLASS, "mt-0.5")}
            aria-hidden
          />
          <div className="min-w-0 flex-1">
            <p className="text-xs font-medium text-foreground/80">{t("automations.emptyTitle")}</p>
            <p className="mt-0.5 text-2xs text-muted-foreground">
              {t("automations.emptyDescription")}
            </p>
          </div>
        </div>
      ) : (
        <ul className="m-0 max-h-[13.5rem] list-none overflow-y-auto p-0">
          {items.map((item) => {
            const status = resolvedStatus(item);
            const statusTone = automationStatusTone(status);
            const busy = busyId === item.id;
            return (
              <li
                key={item.id}
                data-thread-automation-row={item.id}
                className={cn(
                  "flex items-center rounded-lg py-1.5",
                  THREAD_DETAILS_PANEL_ROW_CONTENT_CLASS,
                )}
              >
                <span className="inline-flex size-4 shrink-0 items-center justify-center">
                  <CalendarClockIcon className={THREAD_DETAILS_PANEL_ICON_CLASS} aria-hidden />
                </span>
                <div className="min-w-0 flex-1">
                  <div className="flex items-center gap-1.5">
                    <span className="min-w-0 truncate text-xs font-medium text-foreground/85">
                      {item.title}
                    </span>
                    {statusTone !== null ? (
                      <span
                        data-automation-status={status}
                        className={cn("shrink-0 text-xs font-medium", statusTone)}
                      >
                        {t(STATUS_LABEL_KEY[status])}
                      </span>
                    ) : null}
                  </div>
                  <p className="truncate text-2xs text-muted-foreground">
                    {scheduleSubtitle(item)}
                  </p>
                </div>
                <div className="flex shrink-0 items-center gap-1">
                  {props.onRunNow ? (
                    <ThreadDetailsControl
                      size="icon-xs"
                      variant="ghost"
                      part="icon"
                      disabled={busy || !item.enabled}
                      aria-label={t("automations.action.runNowAria", { title: item.title })}
                      onClick={() => void handleRunNow(item)}
                    >
                      <PlayIcon className="size-3" aria-hidden />
                    </ThreadDetailsControl>
                  ) : null}
                  {props.onToggleEnabled ? (
                    <button
                      type="button"
                      role="switch"
                      aria-checked={item.enabled}
                      aria-label={
                        item.enabled
                          ? t("automations.action.pauseAria", { title: item.title })
                          : t("automations.action.enableAria", { title: item.title })
                      }
                      disabled={busy}
                      onClick={() => void handleToggle(item)}
                      className={cn(
                        "inline-flex h-5 w-8 shrink-0 cursor-pointer items-center rounded-full border border-border/80 px-0.5 transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:cursor-not-allowed disabled:opacity-50",
                        item.enabled ? "justify-end bg-foreground/85" : "justify-start bg-muted",
                      )}
                    >
                      <span
                        aria-hidden
                        className="block size-3.5 rounded-full bg-background shadow-xs"
                      />
                    </button>
                  ) : null}
                </div>
              </li>
            );
          })}
        </ul>
      )}
    </ThreadDetailsSection>
  );
}
