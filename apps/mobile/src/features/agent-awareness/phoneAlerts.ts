// Phone alerts decided by a GOAT 2 computer (capability phone_alerts/1). The computer runs its full alert rules (output
// gate, bot alert mode, finished-turn mode, quiet hours, the desktop hold and its presence) and sends each alert it
// lets through to this phone's live socket as a phone_alert frame, after its push attempt. The phone only shows it,
// as a push doorbell (doorbell.ts), so taps, foreground silencing and cross-device dismissal treat it like a push.
import { doorbellFromNotification, type DoorbellKind } from "./doorbell";
import { BOT_REPLIES_CHANNEL_ID, NEEDS_YOU_CHANNEL_ID, TURN_UPDATES_CHANNEL_ID } from "./pushChannels";

/** A phone_alert frame as the session hands it over (validated by parsePhoneAlert). */
export interface PhoneAlert {
  readonly eventId: string;
  readonly kind: DoorbellKind;
  readonly threadId: string;
  readonly botId?: string;
  readonly requestId?: string;
  /** The computer also sends it to its push relay, under the same event id. */
  readonly viaPush: boolean;
}

const KINDS: ReadonlySet<string> = new Set<DoorbellKind>(["needs_you", "bot_reply", "turn_completed", "turn_failed"]);
const ID = /^[^\s]{1,256}$/u;

/** The frame, or null when it is not a phone alert this app understands. */
export function parsePhoneAlert(value: unknown): PhoneAlert | null {
  if (typeof value !== "object" || value === null) return null;
  const r = value as Record<string, unknown>;
  if (typeof r.kind !== "string" || !KINDS.has(r.kind)) return null;
  if (typeof r.eventId !== "string" || !ID.test(r.eventId)) return null;
  if (typeof r.threadId !== "string" || !ID.test(r.threadId)) return null;
  if (typeof r.viaPush !== "boolean") return null;
  const optional = (key: "botId" | "requestId") =>
    typeof r[key] === "string" && ID.test(r[key]) ? { [key]: r[key] } : {};
  return {
    eventId: r.eventId,
    kind: r.kind as DoorbellKind,
    threadId: r.threadId,
    viaPush: r.viaPush,
    ...optional("botId"),
    ...optional("requestId"),
  };
}

/**
 * Whether this phone shows the alert itself. Always when the computer does not push it; when it does, while the app is
 * in front (the foreground handler drops whichever of push and socket alert comes second, claimAlertEvent) and
 * whenever this app run has not registered the phone with that relay itself, so nothing is lost to a stale or
 * pruned registration. In the background with a fresh registration the push shows it.
 */
export function phoneShowsAlert(
  alert: PhoneAlert,
  phone: { readonly appActive: boolean; readonly pushRegisteredThisRun: boolean },
): boolean {
  return !alert.viaPush || phone.appActive || !phone.pushRegisteredThisRun;
}

const CLAIMED_MAX = 256;
const claimed = new Set<string>();

/**
 * The first of an event's push and socket alert claims it; the second is dropped. The push carries the same event id
 * as the socket alert (the computer picks it when it admits the alert).
 */
export function claimAlertEvent(eventId: string): boolean {
  if (claimed.has(eventId)) return false;
  claimed.add(eventId);
  if (claimed.size > CLAIMED_MAX) {
    const oldest = claimed.values().next().value;
    if (oldest !== undefined) claimed.delete(oldest);
  }
  return true;
}

/** Tests start from no claimed events. */
export function resetClaimedAlertEventsForTests(): void {
  claimed.clear();
}

/**
 * Foreground handler side of claimAlertEvent: a push doorbell for an event this phone already showed from the socket
 * stays hidden; one shown first claims the event so the socket alert stays hidden. Local alerts are marked local.
 */
export function pushRepeatsShownAlert(notification: unknown): boolean {
  const doorbell = doorbellFromNotification(notification);
  if (doorbell === null || isLocalAlert(notification)) return false;
  return !claimAlertEvent(doorbell.eventId);
}

function isLocalAlert(notification: unknown): boolean {
  const data = (notification as { request?: { content?: { data?: unknown } } } | null)?.request?.content?.data;
  return typeof data === "object" && data !== null && (data as Record<string, unknown>).local === true;
}

// The relay's APNs collapse ids (pen relay push.go): a local alert under the same identifier replaces the push on
// iOS instead of showing twice. needs_you has none.
const MAX_COLLAPSE_ID = 64;
function alertIdentifier(environmentId: string, alert: PhoneAlert): string {
  if (alert.kind === "bot_reply") return "goat-bot-reply";
  if ((alert.kind === "turn_completed" || alert.kind === "turn_failed") && ("goat-turn:" + alert.threadId).length <= MAX_COLLAPSE_ID) {
    return "goat-turn:" + alert.threadId;
  }
  return "local-" + environmentId + "-" + alert.eventId;
}

/** The Android channel an alert posts to (pushChannels.ts; the push doorbells use the same ones). */
export function phoneAlertChannelId(kind: DoorbellKind): string {
  if (kind === "needs_you") return NEEDS_YOU_CHANNEL_ID;
  if (kind === "bot_reply") return BOT_REPLIES_CHANNEL_ID;
  return TURN_UPDATES_CHANNEL_ID;
}

export interface PhoneAlertCopy {
  readonly needsYou: string;
  readonly finished: string;
  readonly failed: string;
  readonly botReplied: string;
}

// Alerts are posted outside React, so their headings cannot go through the GT catalogs; like the channel names
// (pushChannels.ts), this table covers every locale in gt.config.json and is checked by phoneAlerts.test.ts.
const COPY: Readonly<Record<string, PhoneAlertCopy>> = {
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

export const PHONE_ALERT_LOCALES = Object.keys(COPY);

export function phoneAlertCopy(locale: string): PhoneAlertCopy {
  const tag = locale.trim().replaceAll("_", "-");
  const exact = COPY[tag];
  if (exact) return exact;
  const language = tag.split("-")[0]?.toLowerCase() ?? "";
  if (language === "pt") return COPY["pt-BR"]!;
  return COPY[language] ?? COPY.en!;
}

/** The local notification: the event as the heading, the thread title as the text, a doorbell as the data. */
export function phoneAlertNotification(
  environmentId: string,
  alert: PhoneAlert,
  threadTitle: string,
  copy: PhoneAlertCopy,
) {
  const heading =
    alert.kind === "needs_you"
      ? copy.needsYou
      : alert.kind === "turn_failed"
        ? copy.failed
        : alert.kind === "bot_reply"
          ? copy.botReplied
          : copy.finished;
  return {
    identifier: alertIdentifier(environmentId, alert),
    title: heading,
    body: threadTitle,
    data: {
      v: 1,
      kind: alert.kind,
      eventId: alert.eventId,
      environmentId,
      threadId: alert.threadId,
      local: true,
      ...(alert.botId === undefined ? {} : { botId: alert.botId }),
      ...(alert.requestId === undefined ? {} : { requestId: alert.requestId }),
    },
  };
}
