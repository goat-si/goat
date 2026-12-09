import {
  AndroidImportance,
  AndroidNotificationVisibility,
  type NotificationChannelGroupInput,
  type NotificationChannelInput,
} from "expo-notifications";

/** Pen push doorbells name one of these channels (FCM `android.notification.channel_id`). */
export const BOT_REPLIES_CHANNEL_ID = "bot_replies";
export const NEEDS_YOU_CHANNEL_ID = "needs_you";
export const TURN_UPDATES_CHANNEL_ID = "turn_updates";
export const PUSH_CHANNEL_GROUP_ID = "goat_bots";

// Android vibration patterns are [wait, buzz, wait, buzz, ...] in ms.
const BOT_REPLIES_VIBRATION = [0, 120];
const NEEDS_YOU_VIBRATION = [0, 250, 150, 250, 150, 400];

export interface PushChannelCopy {
  readonly group: string;
  readonly botReplies: string;
  readonly botRepliesDescription: string;
  readonly needsYou: string;
  readonly needsYouDescription: string;
  readonly turnUpdates: string;
  readonly turnUpdatesDescription: string;
}

// Channels are created outside React (before any screen renders), so their names cannot go through the GT
// catalogs; this table covers every locale in gt.config.json and is checked by pushChannels.test.ts.
const COPY: Readonly<Record<string, PushChannelCopy>> = {
  en: {
    group: "GOAT Bots",
    botReplies: "Bot replies",
    botRepliesDescription: "New replies from your bots.",
    needsYou: "Needs you",
    needsYouDescription: "Approvals and questions waiting for you.",
    turnUpdates: "Finished turns",
    turnUpdatesDescription: "Completed or failed agent turns.",
  },
  es: {
    group: "Bots de GOAT",
    botReplies: "Respuestas de bots",
    botRepliesDescription: "Nuevas respuestas de tus bots.",
    needsYou: "Te necesita",
    needsYouDescription: "Aprobaciones y preguntas que te esperan.",
    turnUpdates: "Turnos terminados",
    turnUpdatesDescription: "Turnos completados o con error.",
  },
  zh: {
    group: "GOAT 机器人",
    botReplies: "机器人回复",
    botRepliesDescription: "来自你的机器人的新回复。",
    needsYou: "需要你处理",
    needsYouDescription: "等待你处理的审批和问题。",
    turnUpdates: "完成的回合",
    turnUpdatesDescription: "已完成或失败的代理回合。",
  },
  "pt-BR": {
    group: "Bots do GOAT",
    botReplies: "Respostas dos bots",
    botRepliesDescription: "Novas respostas dos seus bots.",
    needsYou: "Precisa de você",
    needsYouDescription: "Aprovações e perguntas aguardando você.",
    turnUpdates: "Turnos concluídos",
    turnUpdatesDescription: "Turnos de agente concluídos ou com falha.",
  },
  fr: {
    group: "Bots GOAT",
    botReplies: "Réponses des bots",
    botRepliesDescription: "Nouvelles réponses de vos bots.",
    needsYou: "Vous attend",
    needsYouDescription: "Approbations et questions qui vous attendent.",
    turnUpdates: "Tours terminés",
    turnUpdatesDescription: "Tours d'agent terminés ou en échec.",
  },
  de: {
    group: "GOAT-Bots",
    botReplies: "Bot-Antworten",
    botRepliesDescription: "Neue Antworten deiner Bots.",
    needsYou: "Braucht dich",
    needsYouDescription: "Freigaben und Fragen, die auf dich warten.",
    turnUpdates: "Abgeschlossene Durchläufe",
    turnUpdatesDescription: "Abgeschlossene oder fehlgeschlagene Agenten-Durchläufe.",
  },
  ja: {
    group: "GOAT ボット",
    botReplies: "ボットの返信",
    botRepliesDescription: "ボットからの新しい返信。",
    needsYou: "対応が必要",
    needsYouDescription: "あなたを待っている承認と質問。",
    turnUpdates: "完了したターン",
    turnUpdatesDescription: "完了または失敗したエージェントターン。",
  },
  ko: {
    group: "GOAT 봇",
    botReplies: "봇 답장",
    botRepliesDescription: "봇이 보낸 새 답장입니다.",
    needsYou: "확인 필요",
    needsYouDescription: "나를 기다리는 승인과 질문입니다.",
    turnUpdates: "완료된 턴",
    turnUpdatesDescription: "완료되었거나 실패한 에이전트 턴입니다.",
  },
  ru: {
    group: "Боты GOAT",
    botReplies: "Ответы ботов",
    botRepliesDescription: "Новые ответы ваших ботов.",
    needsYou: "Нужны вы",
    needsYouDescription: "Одобрения и вопросы, которые ждут вас.",
    turnUpdates: "Завершённые ходы",
    turnUpdatesDescription: "Завершённые или завершившиеся ошибкой ходы агента.",
  },
};

export function pushChannelCopy(locale: string): PushChannelCopy {
  const tag = locale.trim().replaceAll("_", "-");
  const exact = COPY[tag];
  if (exact) return exact;
  const language = tag.split("-")[0]?.toLowerCase() ?? "";
  if (language === "pt") return COPY["pt-BR"]!;
  return COPY[language] ?? COPY.en!;
}

export function goatPushChannels(
  locale: string,
): ReadonlyArray<{ readonly id: string; readonly input: NotificationChannelInput }> {
  const copy = pushChannelCopy(locale);
  return [
    {
      id: BOT_REPLIES_CHANNEL_ID,
      input: {
        name: copy.botReplies,
        description: copy.botRepliesDescription,
        importance: AndroidImportance.DEFAULT,
        groupId: PUSH_CHANNEL_GROUP_ID,
        enableVibrate: true,
        vibrationPattern: BOT_REPLIES_VIBRATION,
        showBadge: true,
        lockscreenVisibility: AndroidNotificationVisibility.PRIVATE,
      },
    },
    {
      id: NEEDS_YOU_CHANNEL_ID,
      input: {
        name: copy.needsYou,
        description: copy.needsYouDescription,
        importance: AndroidImportance.HIGH,
        groupId: PUSH_CHANNEL_GROUP_ID,
        enableVibrate: true,
        vibrationPattern: NEEDS_YOU_VIBRATION,
        enableLights: true,
        showBadge: true,
        lockscreenVisibility: AndroidNotificationVisibility.PRIVATE,
      },
    },
    {
      id: TURN_UPDATES_CHANNEL_ID,
      input: {
        name: copy.turnUpdates,
        description: copy.turnUpdatesDescription,
        importance: AndroidImportance.DEFAULT,
        groupId: PUSH_CHANNEL_GROUP_ID,
        enableVibrate: true,
        vibrationPattern: BOT_REPLIES_VIBRATION,
        showBadge: true,
        lockscreenVisibility: AndroidNotificationVisibility.PRIVATE,
      },
    },
  ];
}

export interface PushChannelApi {
  setNotificationChannelGroupAsync(id: string, group: NotificationChannelGroupInput): Promise<unknown>;
  setNotificationChannelAsync(id: string, channel: NotificationChannelInput): Promise<unknown>;
}

/**
 * Creates (or renames, on a language change) the Pen push channels. Android keeps a channel's importance and
 * vibration once the person has seen it, so later calls only update names. The older agent-alerts, agent-activity
 * and goat-bot-alerts channels belong to the native modules and are left alone. Returns false off Android or on a
 * failure, which is logged by the caller; startup goes on either way.
 */
export async function ensureGoatPushChannels(
  platform: string,
  locale: string,
  api: PushChannelApi,
): Promise<boolean> {
  if (platform !== "android") return false;
  try {
    await api.setNotificationChannelGroupAsync(PUSH_CHANNEL_GROUP_ID, { name: pushChannelCopy(locale).group });
    for (const channel of goatPushChannels(locale)) {
      await api.setNotificationChannelAsync(channel.id, channel.input);
    }
    return true;
  } catch {
    return false;
  }
}
