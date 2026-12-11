// Phone alerts decided by a GOAT 2 computer (capability phone_alerts/1). The computer runs its full alert rules (output
// gate, bot alert mode, finished-turn mode, quiet hours, the desktop hold and its presence) and sends each alert it
// lets through to this phone's live socket as a phone_alert frame, after its push attempt. The phone only shows it,
// as a push doorbell (doorbell.ts), so taps, foreground silencing and cross-device dismissal treat it like a push.
import type { DoorbellKind } from "./doorbell";
import { BOT_REPLIES_CHANNEL_ID, NEEDS_YOU_CHANNEL_ID, TURN_UPDATES_CHANNEL_ID } from "./pushChannels";

/** A phone_alert frame as the session hands it over (validated by parsePhoneAlert). */
export interface PhoneAlert {
  readonly eventId: string;
  readonly kind: DoorbellKind;
  readonly threadId: string;
  readonly botId?: string;
  readonly requestId?: string;
  /** The push relay accepted it for every device registered with the computer's push account. */
  readonly pushed: boolean;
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
  if (typeof r.pushed !== "boolean") return null;
  const optional = (key: "botId" | "requestId") =>
    typeof r[key] === "string" && ID.test(r[key]) ? { [key]: r[key] } : {};
  return {
    eventId: r.eventId,
    kind: r.kind as DoorbellKind,
    threadId: r.threadId,
    pushed: r.pushed,
    ...optional("botId"),
    ...optional("requestId"),
  };
}

/**
 * Whether this phone shows the alert itself: always, unless the relay delivered it to every registered device and
 * this phone's registration with that computer's push account was confirmed in this app run (then the push shows it).
 */
export function phoneShowsAlert(alert: PhoneAlert, pushReachesThisPhone: boolean): boolean {
  return !(alert.pushed && pushReachesThisPhone);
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
    identifier: "local-" + environmentId + "-" + alert.eventId,
    title: heading,
    body: threadTitle,
    data: {
      v: 1,
      kind: alert.kind,
      eventId: alert.eventId,
      environmentId,
      threadId: alert.threadId,
      ...(alert.botId === undefined ? {} : { botId: alert.botId }),
    },
  };
}
