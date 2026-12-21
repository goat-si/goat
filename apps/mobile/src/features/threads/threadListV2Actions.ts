import {
  hasQueuedTurnStart,
  pickSnoozePreset,
  QUEUED_TURN_START_GRACE_MS,
  resolveSnoozePresets,
} from "@goat2/client-runtime/state/thread-settled";
import type { SnoozePreset } from "@goat2/client-runtime/state/thread-settled";
import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/shell";
import { resolveThreadProviderStack } from "@goat2/client-runtime/state/models";
import { createInboxReturnTracker } from "@goat2/client-runtime/state/thread-inbox";
import {
  resolveThreadListStatus,
  type ThreadListStatus,
} from "@goat2/client-runtime/state/thread-list-priority";
import type { SnoozePresetSetting } from "@goat2/contracts";

import type { SafeGTFn } from "../../i18n/safeGT";
import type { ThreadListProvider } from "../../state/thread-list-environments";
import { threadHasUnseenCompletion } from "./threadListV2LaunchFold";

export const threadListInboxReturns = createInboxReturnTracker();

export function resolveThreadListV2ProviderDrivers(
  thread: Pick<EnvironmentThreadShell, "providerInstanceHistory" | "modelSelection" | "runtime">,
  providers: ReadonlyArray<ThreadListProvider> | undefined,
): ReadonlyArray<string> {
  if (providers === undefined) return [];
  const stack = resolveThreadProviderStack(thread);
  const drivers = stack.flatMap((instanceId) => {
    const driver = providers.find((provider) => provider.instanceId === instanceId)?.driver;
    return driver === undefined ? [] : [driver];
  });
  const currentDriver = providers.find(
    (provider) => provider.instanceId === stack[stack.length - 1],
  )?.driver;
  return currentDriver === undefined ? [] : drivers;
}

export type ThreadListV2Status = ThreadListStatus;
export const resolveThreadListV2Status = resolveThreadListStatus;
export type ThreadListV2SwipeAction = "archive" | "settle" | "unsettle" | "snooze" | "unsnooze";
export type ThreadListV2SnoozePresetSettings = ReadonlyArray<SnoozePresetSetting> | undefined;

/** The row's snooze menu, from its environment's presets (undefined before its config loads). */
export function resolveThreadListV2SnoozePresets(
  secondary: ThreadListV2SwipeAction | null,
  now: Date,
  presets: ThreadListV2SnoozePresetSettings,
): ReadonlyArray<SnoozePreset> {
  return secondary === "snooze" ? resolveSnoozePresets(now, presets ? { presets } : {}) : [];
}

export function resolveThreadListV2SnoozeMenuSelection(input: {
  readonly event: string;
  readonly displayedPresets: ReadonlyArray<SnoozePreset>;
  readonly now: Date;
  readonly presets: ThreadListV2SnoozePresetSettings;
}):
  | { readonly _tag: "selected"; readonly preset: SnoozePreset }
  | { readonly _tag: "expired" }
  | { readonly _tag: "not-snooze" } {
  if (!input.event.startsWith("snooze:")) return { _tag: "not-snooze" };
  const preset = pickSnoozePreset({
    shown: input.displayedPresets,
    id: input.event.slice("snooze:".length),
    now: input.now,
    ...(input.presets ? { presets: input.presets } : {}),
  });
  return preset ? { _tag: "selected", preset } : { _tag: "expired" };
}

export function resolveThreadListV2SwipeActions(input: {
  readonly variant: "card" | "slim";
  readonly settlementSupported: boolean;
  readonly snoozeSupported: boolean;
  readonly snoozable: boolean;
  readonly snoozed?: boolean;
  /** Settled, though a Priority row shows it as a card. */
  readonly settled?: boolean;
}): {
  readonly primary: Exclude<ThreadListV2SwipeAction, "snooze">;
  readonly secondary: "snooze" | null;
} {
  if (input.snoozed === true) {
    return { primary: "unsnooze", secondary: null };
  }
  const primary = input.settlementSupported
    ? input.variant === "slim" || input.settled === true
      ? "unsettle"
      : "settle"
    : "archive";
  return {
    primary,
    secondary: input.snoozeSupported && input.snoozable ? "snooze" : null,
  };
}

export function resolveThreadListV2SnoozeGateExpiryMs(
  thread: Pick<
    EnvironmentThreadShell,
    | "hasPendingApprovals"
    | "hasPendingUserInput"
    | "pendingSubagentRequest"
    | "latestRun"
    | "latestUserMessageAt"
    | "runtime"
  >,
  options: { readonly now: string },
): number | null {
  if (thread.hasPendingApprovals) return null;
  if (thread.pendingSubagentRequest != null) return null;
  if (!hasQueuedTurnStart(thread, options)) return null;
  const messageAtMs = Date.parse(thread.latestUserMessageAt ?? "");
  if (Number.isNaN(messageAtMs)) return null;
  return messageAtMs + QUEUED_TURN_START_GRACE_MS;
}

/** The earliest `snoozedUntil` strictly after `nowMs`, in epoch ms. */
export function nextSnoozeWakeAfter(
  threads: ReadonlyArray<{ readonly snoozedUntil?: string | null }>,
  nowMs: number,
): number | null {
  let next: number | null = null;
  for (const thread of threads) {
    if (thread.snoozedUntil == null) continue;
    const wakeAtMs = Date.parse(thread.snoozedUntil);
    if (wakeAtMs > nowMs && (next === null || wakeAtMs < next)) next = wakeAtMs;
  }
  return next;
}

export const THREAD_LIST_V2_SETTLED_INITIAL_COUNT = 10;
export const THREAD_LIST_V2_SETTLED_PAGE_COUNT = 25;

export const PROJECT_THREAD_PAGE_COUNT = 20;

export function threadListV2ShowMoreAccessibilityLabel(hiddenCount: number, gt?: SafeGTFn): string {
  if (gt) return gt("Show {count} more", { count: Math.min(hiddenCount, PROJECT_THREAD_PAGE_COUNT) });
  // Legacy settled-only lists use their original page size.
  const count = Math.min(hiddenCount, THREAD_LIST_V2_SETTLED_PAGE_COUNT);
  return `Show ${count} more settled ${count === 1 ? "thread" : "threads"}`;
}

/** The server marks unread only after a completed run, and only a recorded visit makes a thread read. */
export function canMarkThreadUnread(
  thread: Pick<
    EnvironmentThreadShell,
    "latestRun" | "lastVisitedAt" | "notificationCompletedAt" | "markedUnreadCompletionAt"
  >,
): boolean {
  return (
    Boolean(thread.lastVisitedAt) &&
    thread.latestRun?.completedAt != null &&
    !threadHasUnseenCompletion(thread)
  );
}
