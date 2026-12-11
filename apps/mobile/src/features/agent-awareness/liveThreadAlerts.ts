// Local alerts from a GOAT 2 computer. GOAT 2 hosts do not serve the older bot attention feed
// (channel.listBotAttention), so the phone reads its paired computer's live thread list instead, the way the web and
// desktop coordinator reads host cards (apps/web/src/notifications/coordinator.ts): a thread that starts waiting on
// the person raises "needs you", a finished turn raises "finished" or "failed", and a bot that finishes raises a bot
// reply. The computer's notification settings decide which of those show, as they do for desktop banners and pushes.
// Alerts carry the push doorbell shape (doorbell.ts), so taps, foreground silencing and cross-device dismissal treat
// them as they treat pushes.
import { isMutedByQuietHours } from "@goat2/client";
import { hasUnseenCompletion } from "@goat2/client-runtime/state/thread-list-priority";
import type { GoatBotAlerts, HostNotificationSettings } from "@goat2/client/notifications";
import * as DateTime from "effect/DateTime";

import type { DoorbellKind } from "./doorbell";
import { BOT_REPLIES_CHANNEL_ID, NEEDS_YOU_CHANNEL_ID, TURN_UPDATES_CHANNEL_ID } from "./pushChannels";

/** The fields of a thread shell the alerts read (EnvironmentThreadShell and its OrchestrationV2ThreadShell source). */
export interface LiveThreadShellLike {
  readonly environmentId: string;
  readonly id: string;
  readonly title: string;
  readonly sideChatOf?: string | null | undefined;
  readonly archivedAt?: string | null | undefined;
  readonly snoozedUntil?: string | null | undefined;
  readonly markedUnreadCompletionAt?: string | null | undefined;
  readonly lastVisitedAt?: string | null | undefined;
  readonly notificationCompletedAt?: string | null | undefined;
  readonly latestRun?: { readonly completedAt: string | null; readonly status?: string } | null | undefined;
  readonly lineage: { readonly parentThreadId: string | null };
  readonly source: {
    readonly status: string;
    readonly botSession?: boolean | undefined;
    readonly botId?: string | undefined;
    readonly latestRunCompletedAt?: unknown;
    readonly activityRunStartedAt?: unknown;
    readonly pendingRuntimeRequest: { readonly id: string } | null;
  };
}

interface ThreadMark {
  readonly requestId: string | null;
  readonly completedAtMs: number | null;
  readonly startedAtMs: number | null;
}

export interface LiveThreadAlert {
  readonly kind: DoorbellKind;
  readonly environmentId: string;
  readonly threadId: string;
  readonly title: string;
  readonly botId?: string;
  /** The waiting request of a needs-you alert. */
  readonly requestId?: string;
  /** Unique per event: the waiting request, or the finished turn's completion time. */
  readonly eventId: string;
  readonly botSession: boolean;
  /** How long the finished turn ran, when the phone saw it start. */
  readonly durationMs: number | null;
}

export interface LiveAlertSettings {
  readonly notifications: HostNotificationSettings;
  readonly goatBotAlerts: GoatBotAlerts;
}

/** The web coordinator's threshold for turnCompleteMode "long_only". */
export const LONG_TURN_THRESHOLD_MS = 60_000;

function epochMs(value: unknown): number | null {
  if (DateTime.isDateTime(value)) return DateTime.toEpochMillis(value);
  if (typeof value === "string") {
    const ms = Date.parse(value);
    return Number.isNaN(ms) ? null : ms;
  }
  return null;
}

/**
 * Turns successive thread lists of one computer into alerts. The first list of a connection is the baseline: what was
 * already waiting or finished then raises nothing, so opening the app never replays old work.
 */
export function createLiveThreadAlertTracker() {
  const known = new Map<string, Map<string, ThreadMark>>();
  return {
    observe(environmentId: string, shells: ReadonlyArray<LiveThreadShellLike>): LiveThreadAlert[] {
      const previous = known.get(environmentId);
      const next = new Map<string, ThreadMark>();
      const alerts: LiveThreadAlert[] = [];
      for (const shell of shells) {
        if (shell.environmentId !== environmentId) continue;
        const before = previous?.get(shell.id);
        const requestId = shell.source.pendingRuntimeRequest?.id ?? null;
        const completedAtMs = epochMs(shell.source.latestRunCompletedAt);
        const startedAtMs = epochMs(shell.source.activityRunStartedAt) ?? before?.startedAtMs ?? null;
        next.set(shell.id, { requestId, completedAtMs, startedAtMs });
        if (previous === undefined) continue;
        const botSession = shell.source.botSession === true;
        const base = {
          environmentId,
          threadId: shell.id,
          title: shell.title,
          botSession,
          ...(shell.source.botId ? { botId: shell.source.botId } : {}),
        };
        if (requestId !== null && requestId !== (before?.requestId ?? null)) {
          alerts.push({
            ...base,
            kind: "needs_you",
            requestId,
            eventId: "ask:" + shell.id + ":" + requestId,
            durationMs: null,
          });
        }
        // Subagent and side-chat turns report through their parent thread. Like the computer's pushes
        // (goat2-host-ports push/ring.rs), archived and snoozed threads stay quiet, and a stopped turn (a fenced card
        // projects as "interrupted") is not reported as finished.
        const topLevel = shell.lineage.parentThreadId === null && !shell.sideChatOf;
        const quiet =
          (shell.archivedAt ?? null) !== null ||
          (epochMs(shell.snoozedUntil) ?? 0) > (completedAtMs ?? 0) ||
          shell.source.status === "interrupted";
        if (
          topLevel &&
          !quiet &&
          before !== undefined &&
          completedAtMs !== null &&
          completedAtMs !== before.completedAtMs
        ) {
          const failed = shell.source.status === "failed";
          alerts.push({
            ...base,
            kind: failed ? "turn_failed" : botSession ? "bot_reply" : "turn_completed",
            eventId: "done:" + shell.id + ":" + completedAtMs,
            durationMs: startedAtMs !== null && startedAtMs <= completedAtMs ? completedAtMs - startedAtMs : null,
          });
        }
      }
      known.set(environmentId, next);
      return alerts;
    },
    /** The connection ended: the next list is a new baseline. */
    forget(environmentId: string): void {
      known.delete(environmentId);
    },
  };
}

/** Whether the computer's notification settings let this alert show now (web coordinator rules). */
export function allowsLiveThreadAlert(alert: LiveThreadAlert, settings: LiveAlertSettings, now: Date): boolean {
  const { turnCompleteMode } = settings.notifications;
  if (alert.botSession) {
    if (settings.goatBotAlerts === "off") return false;
    if (alert.kind !== "needs_you" && settings.goatBotAlerts !== "needs_you_and_results") return false;
  } else if (alert.kind === "turn_completed") {
    if (turnCompleteMode === "off") return false;
    if (turnCompleteMode === "long_only" && (alert.durationMs ?? 0) < LONG_TURN_THRESHOLD_MS) return false;
  } else if (alert.kind === "turn_failed" && turnCompleteMode === "off") {
    return false;
  }
  return !isMutedByQuietHours(settings.notifications, alert.kind, now);
}

/**
 * When an allowed alert posts, given what the phone can see of the computer's holds. The phone cannot see whether the
 * person is at the desktop, so with the app in front it posts now (the person is on the phone), and in the background
 * it waits as the computer would for a person at the desktop and then checks what the computer reports: an ask waits
 * out the desktop grace (heldEscalationSecs) and posts only if still open; with phoneOnlyWhenAway, other alerts wait
 * the away time (awayAfterSecs) and post only if the thread is still unseen, since reading it on the desktop means the
 * person is there.
 */
export function localAlertTiming(
  alert: LiveThreadAlert,
  settings: LiveAlertSettings,
  appActive: boolean,
): { readonly kind: "now" } | { readonly kind: "hold"; readonly ms: number; readonly until: "answered" | "seen" } {
  if (appActive) return { kind: "now" };
  if (alert.kind === "needs_you") {
    const secs = settings.notifications.heldEscalationSecs;
    return secs > 0 ? { kind: "hold", ms: secs * 1000, until: "answered" } : { kind: "now" };
  }
  if (!settings.notifications.phoneOnlyWhenAway) return { kind: "now" };
  // The computer's own floor for the away window (goat2-host-ports push/doorbell.rs).
  return { kind: "hold", ms: Math.max(settings.notifications.awayAfterSecs, 5) * 1000, until: "seen" };
}

/**
 * Whether a held alert still stands against the thread as the computer now reports it: the ask still waits, or the
 * same finished turn is still unseen (the thread list's own unseen rule, so a read on any device counts).
 */
export function heldAlertStands(alert: LiveThreadAlert, until: "answered" | "seen", shell: LiveThreadShellLike | undefined) {
  if (shell === undefined) return false;
  if (until === "answered") return shell.source.pendingRuntimeRequest?.id === alert.requestId;
  if (alert.eventId !== "done:" + shell.id + ":" + epochMs(shell.source.latestRunCompletedAt)) return false;
  return hasUnseenCompletion(shell);
}

/** The Android channel an alert posts to (pushChannels.ts; the push doorbells use the same ones). */
export function liveAlertChannelId(kind: DoorbellKind): string {
  if (kind === "needs_you") return NEEDS_YOU_CHANNEL_ID;
  if (kind === "bot_reply") return BOT_REPLIES_CHANNEL_ID;
  return TURN_UPDATES_CHANNEL_ID;
}

export interface LiveAlertCopy {
  readonly needsYou: string;
  readonly finished: string;
  readonly failed: string;
  readonly botReplied: string;
}

// Alerts are posted outside React, so their headings cannot go through the GT catalogs; like the channel names
// (pushChannels.ts), this table covers every locale in gt.config.json and is checked by liveThreadAlerts.test.ts.
const COPY: Readonly<Record<string, LiveAlertCopy>> = {
  en: { needsYou: "Needs you", finished: "Finished", failed: "Failed", botReplied: "Bot replied" },
  es: { needsYou: "Te necesita", finished: "Terminado", failed: "Con error", botReplied: "El bot respondió" },
  zh: { needsYou: "需要你处理", finished: "已完成", failed: "失败", botReplied: "机器人已回复" },
  "pt-BR": { needsYou: "Precisa de você", finished: "Concluído", failed: "Falhou", botReplied: "O bot respondeu" },
  fr: { needsYou: "Vous attend", finished: "Terminé", failed: "Échec", botReplied: "Le bot a répondu" },
  de: { needsYou: "Braucht dich", finished: "Fertig", failed: "Fehlgeschlagen", botReplied: "Bot hat geantwortet" },
  ja: { needsYou: "対応が必要", finished: "完了", failed: "失敗", botReplied: "ボットが返信しました" },
  ko: { needsYou: "확인 필요", finished: "완료", failed: "실패", botReplied: "봇이 답장했습니다" },
  ru: { needsYou: "Нужны вы", finished: "Готово", failed: "Ошибка", botReplied: "Бот ответил" },
};

export const LIVE_ALERT_LOCALES = Object.keys(COPY);

export function liveAlertCopy(locale: string): LiveAlertCopy {
  const tag = locale.trim().replaceAll("_", "-");
  const exact = COPY[tag];
  if (exact) return exact;
  const language = tag.split("-")[0]?.toLowerCase() ?? "";
  if (language === "pt") return COPY["pt-BR"]!;
  return COPY[language] ?? COPY.en!;
}

/** The local notification for an alert: the event as the heading, the thread as the text, a doorbell as the data. */
export function liveAlertNotification(alert: LiveThreadAlert, copy: LiveAlertCopy) {
  const heading =
    alert.kind === "needs_you"
      ? copy.needsYou
      : alert.kind === "turn_failed"
        ? copy.failed
        : alert.kind === "bot_reply"
          ? copy.botReplied
          : copy.finished;
  return {
    identifier: "local-" + alert.environmentId + "-" + alert.eventId,
    title: heading,
    body: alert.title,
    data: {
      v: 1,
      kind: alert.kind,
      eventId: alert.eventId,
      environmentId: alert.environmentId,
      threadId: alert.threadId,
      ...(alert.botId === undefined ? {} : { botId: alert.botId }),
    },
  };
}
