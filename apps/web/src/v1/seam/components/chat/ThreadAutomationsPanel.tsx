// GOAT 2 seam (lane F, docs/PROVENANCE.md bridge table): v1 components/chat/ThreadAutomationsPanel.tsx @916b5ccc1b2.
import { useState, useSyncExternalStore } from "react";
import type { EnvironmentId, ThreadId } from "@goat/contracts";
import { CalendarClockIcon, PlayIcon, Settings2Icon } from "../../../components/solar";
import { ThreadDetailsControl } from "../../../components/chat/ThreadDetailsControl";
import { ThreadDetailsSection } from "../../../components/chat/ThreadDetailsSection";
import {
  THREAD_DETAILS_PANEL_ICON_CLASS,
  THREAD_DETAILS_PANEL_ROW_CONTENT_CLASS,
} from "../../../components/chat/threadDetailsPanelStyles";
import { cn } from "../../../lib/utils";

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
const automationsByThread = new Map<string, ReadonlyArray<ThreadAutomationItem>>();
const listeners = new Set<() => void>();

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

const STATUS_DOT_CLASS: Record<ThreadAutomationStatus, string> = {
  idle: "bg-muted-foreground/45",
  running: "bg-info",
  success: "bg-success",
  error: "bg-destructive",
  paused: "bg-muted-foreground/35",
};

const STATUS_LABEL: Record<ThreadAutomationStatus, string> = {
  idle: "Ready",
  running: "Running",
  success: "Active",
  error: "Failed",
  paused: "Paused",
};

function resolvedStatus(item: ThreadAutomationItem): ThreadAutomationStatus {
  if (!item.enabled) return "paused";
  return item.status ?? "idle";
}

function scheduleSubtitle(item: ThreadAutomationItem): string {
  if (!item.enabled) return `${item.cadence} · paused`;
  if (item.nextRunLabel) return `${item.cadence} · next ${item.nextRunLabel}`;
  return item.cadence;
}

export function ThreadAutomationsPanel(props: ThreadAutomationsPanelProps) {
  const threadKey = typeof props.threadId === "string" ? props.threadId : undefined;
  const storedItems = useStoredThreadAutomations(threadKey);
  const items = props.automations ?? storedItems;
  const [busyId, setBusyId] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);

  const displayError = props.error ?? actionError;
  const hideWhenEmpty = props.hideWhenEmpty ?? true;
  if (hideWhenEmpty && items.length === 0 && !displayError) {
    return null;
  }

  const handleToggle = async (item: ThreadAutomationItem) => {
    if (!props.onToggleEnabled || busyId !== null) return;
    setBusyId(item.id);
    setActionError(null);
    try {
      await props.onToggleEnabled(item.id, !item.enabled);
    } catch (error) {
      setActionError(error instanceof Error ? error.message : "Could not update automation.");
    } finally {
      setBusyId(null);
    }
  };

  const handleRunNow = async (item: ThreadAutomationItem) => {
    if (!props.onRunNow || busyId !== null) return;
    setBusyId(item.id);
    setActionError(null);
    try {
      await props.onRunNow(item.id);
    } catch (error) {
      setActionError(error instanceof Error ? error.message : "Could not run automation.");
    } finally {
      setBusyId(null);
    }
  };

  return (
    <ThreadDetailsSection
      headingId="thread-details-automations-heading"
      title="Automations"
      data-thread-automations-panel=""
      actions={
        props.onManage ? (
          <ThreadDetailsControl
            size="icon-xs"
            variant="ghost"
            part="icon"
            aria-label="Manage automations"
            onClick={props.onManage}
          >
            <Settings2Icon className="size-3.5" aria-hidden />
          </ThreadDetailsControl>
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
            <p className="text-xs font-medium text-foreground/80">No automations configured</p>
            <p className="mt-0.5 text-2xs text-muted-foreground">
              Automations run scheduled tasks on this thread.
            </p>
          </div>
        </div>
      ) : (
        <ul className="m-0 max-h-[13.5rem] list-none overflow-y-auto p-0">
          {items.map((item) => {
            const status = resolvedStatus(item);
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
                <span className="relative inline-flex size-4 shrink-0 items-center justify-center">
                  <CalendarClockIcon className={THREAD_DETAILS_PANEL_ICON_CLASS} aria-hidden />
                  <span
                    className={cn(
                      "absolute -right-1 -top-1 size-1.5 rounded-full",
                      STATUS_DOT_CLASS[status],
                    )}
                    aria-hidden
                  />
                </span>
                <div className="min-w-0 flex-1">
                  <div className="flex items-center gap-1.5">
                    <span className="min-w-0 truncate text-xs font-medium text-foreground/85">
                      {item.title}
                    </span>
                    <span
                      data-automation-status={status}
                      className="shrink-0 rounded-md border border-border/70 px-1.5 py-px text-[10px] font-medium text-muted-foreground"
                    >
                      {STATUS_LABEL[status]}
                    </span>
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
                      aria-label={`Run ${item.title} now`}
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
                      aria-label={`${item.enabled ? "Pause" : "Enable"} ${item.title}`}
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
