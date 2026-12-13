import { useState, useSyncExternalStore, type ReactNode } from "react";
import { ProviderInstanceId, RunId } from "@goat2/contracts";
import { effectiveSnoozed } from "@goat2/client-runtime/state/thread-settled";
import { isThreadWokeUnseen, snoozeWakeLabel } from "@goat2/client/snooze-presets";
import { isKnownTurnItem } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import type { LogLine, ThreadCard } from "../host/wire.ts";
import { useOptionalHostNow } from "../host/HostProvider.tsx";
import type { HandoffTimelineRun } from "../components/chat/V2LifecycleRow.tsx";
import { ThreadStatusLine } from "../components/chat/ThreadStatusLine.tsx";
import { AlarmClockIcon, CircleCheckIcon } from "../components/solar/index.tsx";
import { scopeThreadRef, scopedThreadKey } from "@goat2/client/scoped-refs";
import { uiStateActions, useUiStateStore } from "../uiStateStore.ts";
import { cardShell, effectiveWokeAt } from "../sidebar/cardShell.ts";
import type { Goat2RunSummary } from "./projectThread.ts";
import { useWebT, useWebLocale, webT, type WebLocale } from "../i18n/index.ts";

function localizedElapsed(iso: string, nowMs: number, locale: WebLocale): string {
  const parsed = Date.parse(iso);
  if (!Number.isFinite(parsed)) return "";
  const seconds = Math.max(0, Math.floor((nowMs - parsed) / 1000));
  if (seconds < 60) return webT("providers.ago.justNow");
  const minutes = Math.floor(seconds / 60);
  const unit = minutes < 60 ? "minute" : minutes < 1440 ? "hour" : "day";
  const amount = unit === "minute" ? minutes : unit === "hour" ? Math.floor(minutes / 60) : Math.floor(minutes / 1440);
  return new Intl.RelativeTimeFormat(locale, { style: "narrow", numeric: "always" }).format(-amount, unit);
}

function localizedSnoozeDuration(label: string, locale: WebLocale): string {
  const match = /^(\d+)([mhd])$/.exec(label);
  if (!match) return label;
  const unit = match[2] === "m" ? "minute" : match[2] === "h" ? "hour" : "day";
  return new Intl.NumberFormat(locale, { style: "unit", unit, unitDisplay: "narrow" }).format(Number(match[1]));
}

function readClockMinuteIso(nowDate: Date): string {
  return `${nowDate.toISOString().slice(0, 16)}:00.000Z`;
}

// Shared external 60s ticker so timeline status labels ("Snoozed, 5m left", "Settled 2m ago") stay fresh
// without adding React effect hooks in mounted timelines.
let tickerTimer: number | null = null;
const clockListeners = new Set<() => void>();
let clockTick = 0;

function subscribeClock(listener: () => void): () => void {
  clockListeners.add(listener);
  if (tickerTimer === null && typeof window !== "undefined") {
    tickerTimer = window.setInterval(() => {
      clockTick += 1;
      for (const cb of clockListeners) cb();
    }, 60_000);
  }
  return () => {
    clockListeners.delete(listener);
    if (clockListeners.size === 0 && tickerTimer !== null && typeof window !== "undefined") {
      window.clearInterval(tickerTimer);
      tickerTimer = null;
    }
  };
}

const subscribeNoClock = (_listener: () => void): (() => void) => () => {};

/**
 * Derives GOAT 1 HandoffTimelineRun[] entries for MessagesTimeline from GOAT 2's projected runs + log lines,
 * attributing each run's providerInstanceId and modelSelection.
 */
export function deriveHandoffTimelineRuns(
  projectedRuns: ReadonlyArray<Goat2RunSummary>,
  lines: ReadonlyArray<LogLine>,
  fallbackEngine?: ThreadCard["engine"] | null,
): ReadonlyArray<HandoffTimelineRun> {
  if (projectedRuns.length === 0) return [];
  let currentInstanceId: string | null = fallbackEngine?.providerInstanceId ?? null;
  let currentModelSelection: ThreadCard["engine"]["modelSelection"] | null = fallbackEngine?.modelSelection ?? null;
  const byRunId = new Map<
    string,
    {
      readonly providerInstanceId: string;
      readonly modelSelection: ThreadCard["engine"]["modelSelection"] | null;
    }
  >();

  for (const line of lines) {
    if (line.type === "thread.created") {
      currentInstanceId = line.engine.providerInstanceId;
      currentModelSelection = line.engine.modelSelection ?? null;
    } else if (line.type === "checkpoint") {
      currentInstanceId = line.card.engine.providerInstanceId;
      currentModelSelection = line.card.engine.modelSelection ?? null;
    } else if (line.type === "thread.changed") {
      if (line.modelSelection) {
        currentModelSelection = line.modelSelection;
        currentInstanceId = line.providerInstanceId ?? line.modelSelection.instanceId;
      } else if (line.providerInstanceId) {
        currentInstanceId = line.providerInstanceId;
      }
    } else if (line.type === "provider.switched") {
      currentInstanceId = line.providerInstanceId;
      currentModelSelection = line.modelSelection;
    } else if (line.type === "item.completed") {
      if (isKnownTurnItem(line.item) && line.item.type === "handoff" && line.item.toProviderInstanceId) {
        currentInstanceId = line.item.toProviderInstanceId;
      }
    } else if (line.type === "run.started") {
      const driverId =
        typeof line.engineRef?.driver === "string"
          ? line.engineRef.driver
          : line.engineRef?.driver?.acpRegistry?.agentId ?? null;
      const inst = currentInstanceId ?? driverId ?? fallbackEngine?.providerInstanceId ?? "unknown";
      byRunId.set(line.runId, {
        providerInstanceId: inst,
        modelSelection:
          currentModelSelection ??
          (fallbackEngine && fallbackEngine.providerInstanceId === inst ? fallbackEngine.modelSelection : null),
      });
    }
  }

  return projectedRuns.map((run, ordinal) => {
    const meta = byRunId.get(run.runId);
    const providerInstanceId = meta?.providerInstanceId ?? fallbackEngine?.providerInstanceId ?? "unknown";
    const rawSelection = meta?.modelSelection ?? fallbackEngine?.modelSelection ?? null;
    const modelSelection: HandoffTimelineRun["modelSelection"] = rawSelection
      ? {
          instanceId: ProviderInstanceId.make(rawSelection.instanceId),
          model: rawSelection.model,
          ...(rawSelection.options && rawSelection.options.length > 0 ? { options: rawSelection.options } : {}),
        }
      : {
          instanceId: ProviderInstanceId.make(providerInstanceId),
          model: "unknown",
        };
    return {
      id: RunId.make(run.runId),
      ordinal,
      providerInstanceId: ProviderInstanceId.make(providerInstanceId),
      modelSelection,
    };
  });
}

/** The local visit-time key of the thread a status line shows (its shell's scoped thread key), or null without a shell. */
function statusLineVisitedKey(card: ThreadCard): string | null {
  const shell = cardShell(card, { [card.id]: card });
  return shell ? scopedThreadKey(scopeThreadRef(shell.environmentId, shell.id)) : null;
}

/**
 * Computes GOAT 1 ThreadStatusLine (useThreadLifecycle.tsx:673-700, ChatView.tsx:3526):
 * - Snoozed ("Snoozed, ... left" + "Wake now")
 * - Settled ("Settled ..." + "Un-settle")
 * - Woke ("Woke from snooze" + "Dismiss")
 */
export function useThreadStatusLineNode(input: {
  readonly card: ThreadCard | null | undefined;
  readonly client: HostClient | null;
  readonly onUnsnooze?: (() => void) | undefined;
  readonly onUnsettle?: (() => void) | undefined;
}): ReactNode {
  // Keep snooze deadlines subscribed even when the banner is absent or already woke.
  // A later tick (or a host clock adjustment) can change the visible state.
  const ticking = input.card != null &&
    (input.card.snoozedUntil != null || input.card.settledOverride === "settled");
  useSyncExternalStore(
    ticking ? subscribeClock : subscribeNoClock,
    () => clockTick,
    () => 0,
  );
  const hostNow = useOptionalHostNow();
  // Only this thread's local visit time: visiting other threads does not re-render the banner.
  const visitedKey = input.card ? statusLineVisitedKey(input.card) : null;
  const localVisited = useUiStateStore((s) => (visitedKey === null ? undefined : s.threadLastVisitedAtById[visitedKey]));
  const [busyAction, setBusyAction] = useState<"unsnooze" | "unsettle" | null>(null);
  const t = useWebT();
  const locale = useWebLocale();

  const card = input.card;
  if (!card) return null;

  const cardsMap: Record<string, ThreadCard> = { [card.id]: card };
  const shell = cardShell(card, cardsMap);
  if (!shell) return null;

  const nowDate = hostNow();
  const nowIso = nowDate.toISOString();
  const nowMinute = readClockMinuteIso(nowDate);
  const canOperate = Boolean(input.onUnsnooze || input.onUnsettle || input.client);
  const snoozed = effectiveSnoozed(shell, { now: nowIso });
  const settled = shell.settledOverride === "settled";
  const shellVisitedKey = scopedThreadKey(scopeThreadRef(shell.environmentId, shell.id));
  const rawWokeAt = effectiveWokeAt(shell, nowIso, localVisited === undefined ? {} : { [shellVisitedKey]: localVisited });
  const effectiveVisited =
    localVisited && Number.isFinite(Date.parse(localVisited)) ? localVisited : shell.lastVisitedAt;
  const wokeVisible =
    !settled &&
    rawWokeAt !== null &&
    isThreadWokeUnseen({
      wokeAt: rawWokeAt,
      settled: false,
      lastVisitedAt: effectiveVisited,
      latestRunCompletedAt: shell.latestRun?.completedAt ?? null,
    });

  if (snoozed) {
    if (shell.limitRecovery) return null;
    const snoozeWake = shell.snoozedUntil ? snoozeWakeLabel(shell.snoozedUntil, { now: nowIso }) : "";
    const handleWakeNow = () => {
      if (busyAction || !canOperate) return;
      if (input.onUnsnooze) {
        input.onUnsnooze();
        return;
      }
      if (!input.client) return;
      setBusyAction("unsnooze");
      void input.client
        .command({
          type: "unsnooze_thread",
          threadId: card.id,
          ...(card.machine ? { machine: card.machine } : {}),
        })
        .finally(() => setBusyAction(null));
    };
    return (
      <ThreadStatusLine
        icon={<AlarmClockIcon />}
        label={snoozeWake && snoozeWake !== "now" ? t("timeline.status.snoozedLeft", { time: localizedSnoozeDuration(snoozeWake, locale) }) : t("timeline.status.snoozed")}
        clockMinute={nowMinute}
        actionLabel={busyAction === "unsnooze" ? t("timeline.status.waking") : t("timeline.status.wakeNow")}
        actionDisabled={!canOperate || busyAction === "unsnooze"}
        onAction={handleWakeNow}
      />
    );
  }

  if (settled) {
    const settledAt = shell.settledAt;
    const handleUnsettle = () => {
      if (busyAction || !canOperate) return;
      if (input.onUnsettle) {
        input.onUnsettle();
        return;
      }
      if (!input.client) return;
      setBusyAction("unsettle");
      void input.client
        .command({
          type: "unsettle_thread",
          threadId: card.id,
          ...(card.machine ? { machine: card.machine } : {}),
        })
        .finally(() => setBusyAction(null));
    };
    return (
      <ThreadStatusLine
        icon={<CircleCheckIcon />}
        label={settledAt ? t("timeline.status.settledAt", { time: localizedElapsed(settledAt, nowDate.getTime(), locale) }) : t("timeline.status.settled")}
        clockMinute={nowMinute}
        actionLabel={busyAction === "unsettle" ? t("timeline.status.unsettling") : t("timeline.status.unsettle")}
        actionDisabled={!canOperate || busyAction === "unsettle"}
        onAction={handleUnsettle}
      />
    );
  }

  if (wokeVisible && rawWokeAt) {
    return (
      <ThreadStatusLine
        icon={<AlarmClockIcon />}
        label={t("timeline.status.wokeFromSnooze")}
        actionLabel={t("thread.dismiss")}
        onAction={() => uiStateActions.markThreadVisited(shellVisitedKey, rawWokeAt)}
      />
    );
  }

  return null;
}
