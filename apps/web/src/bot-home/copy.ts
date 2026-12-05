// Copy for the bot home's Work Peek, task list states, Computers and Routines cards and rail status (owner D3/D4 2026-12-04).
// The text lives in the GOAT 2 web catalogs under botHome.*; this module builds the object for one language at call time.
import { t, useWebLocale, type WebLocale } from "../i18n/index.ts";

function buildBotHomeCopy(locale: WebLocale) {
  return {
    tasksLoading: t("botHome.tasksLoading", undefined, locale),
    tasksOffline: t("botHome.tasksOffline", undefined, locale),
    tasksOfflineSaved: t("botHome.tasksOfflineSaved", undefined, locale),
    tasksEmptyHint: t("botHome.tasksEmptyHint", undefined, locale),
    peekLoading: t("botHome.peekLoading", undefined, locale),
    peekMissing: t("botHome.peekMissing", undefined, locale),
    peekBack: t("botHome.peekBack", undefined, locale),
    peekOpenInThreads: t("botHome.peekOpenInThreads", undefined, locale),
    peekLoadingActivity: t("botHome.peekLoadingActivity", undefined, locale),
    peekOfflineMissing: t("botHome.peekOfflineMissing", undefined, locale),
    peekOfflineActivity: t("botHome.peekOfflineActivity", undefined, locale),
    peekLoadError: t("botHome.peekLoadError", undefined, locale),
    peekRetry: t("botHome.peekRetry", undefined, locale),
    peekGoal: t("botHome.peekGoal", undefined, locale),
    peekLatestStep: t("botHome.peekLatestStep", undefined, locale),
    peekStarting: t("botHome.peekStarting", undefined, locale),
    peekStop: t("botHome.peekStop", undefined, locale),
    peekStopping: t("botHome.peekStopping", undefined, locale),
    peekStopNote: t("botHome.peekStopNote", undefined, locale),
    peekStopFailed: t("botHome.peekStopFailed", undefined, locale),
    peekResult: t("botHome.peekResult", undefined, locale),
    peekActivity: t("botHome.peekActivity", undefined, locale),
    peekOutcomeDone: t("botHome.peekOutcomeDone", undefined, locale),
    peekOutcomeFailed: t("botHome.peekOutcomeFailed", undefined, locale),
    peekOutcomeStopped: t("botHome.peekOutcomeStopped", undefined, locale),
    peekOutcomeToolsChanged: t("botHome.tasks.statusToolsChanged", undefined, locale),
    peekOutcomeNeedsYou: t("botHome.peekOutcomeNeedsYou", undefined, locale),
    peekFailedNext: t("botHome.peekFailedNext", undefined, locale),
    copyTable: t("botHome.copyTable", undefined, locale),
    copy: t("botHome.copy", undefined, locale),
    copied: t("botHome.copied", undefined, locale),
    copyFailed: t("botHome.copyFailed", undefined, locale),
    copyMessageLabel: t("botHome.copyMessageLabel", undefined, locale),
    reply: t("botHome.reply", undefined, locale),
    replyLabel: t("botHome.replyLabel", undefined, locale),
    replyingTo: t("botHome.replyingTo", undefined, locale),
    cancelReply: t("botHome.cancelReply", undefined, locale),
    newMessagesOne: t("botHome.newMessagesOne", undefined, locale),
    newMessagesMany: t("botHome.newMessagesMany", undefined, locale),
    jumpToNewLabel: t("botHome.jumpToNewLabel", undefined, locale),
    dismissNew: t("botHome.dismissNew", undefined, locale),
    newDivider: t("botHome.newDivider", undefined, locale),
    newDividerLabel: t("botHome.newDividerLabel", undefined, locale),
    docSectionsOne: t("botHome.docSectionsOne", undefined, locale),
    docSectionsMany: t("botHome.docSectionsMany", undefined, locale),
    docTablesOne: t("botHome.docTablesOne", undefined, locale),
    docTablesMany: t("botHome.docTablesMany", undefined, locale),
    docOpen: t("botHome.docOpen", undefined, locale),
    docOpenLabel: t("botHome.docOpenLabel", undefined, locale),
    docAsk: t("botHome.docAsk", undefined, locale),
    docCopyFormatted: t("botHome.docCopyFormatted", undefined, locale),
    docClose: t("botHome.docClose", undefined, locale),
    computersTitle: t("botHome.computersTitle", undefined, locale),
    computersOnlineCount: t("botHome.computersOnlineCount", undefined, locale),
    computersLoading: t("botHome.computersLoading", undefined, locale),
    computersOffline: t("botHome.computersOffline", undefined, locale),
    computersOfflineSaved: t("botHome.computersOfflineSaved", undefined, locale),
    computersUnavailable: t("botHome.computersUnavailable", undefined, locale),
    computersEmpty: t("botHome.computersEmpty", undefined, locale),
    computersEmptyHint: t("botHome.computersEmptyHint", undefined, locale),
    computersMore: t("botHome.computersMore", undefined, locale),
    computersManage: t("botHome.computersManage", undefined, locale),
    computerThis: t("botHome.computerThis", undefined, locale),
    computerHome: t("botHome.computerHome", undefined, locale),
    computerOnline: t("botHome.computerOnline", undefined, locale),
    computerOffline: t("botHome.computerOffline", undefined, locale),
    computerGoatOff: t("botHome.computerGoatOff", undefined, locale),
    computerUpdateNeeded: t("botHome.computerUpdateNeeded", undefined, locale),
    computerBlocked: t("botHome.computerBlocked", undefined, locale),
    computerReconnecting: t("botHome.computerReconnecting", undefined, locale),
    routinesTitle: t("botHome.routinesTitle", undefined, locale),
    routinesNew: t("botHome.routinesNew", undefined, locale),
    routinesNewLabel: t("botHome.routinesNewLabel", undefined, locale),
    routinesLoading: t("botHome.routinesLoading", undefined, locale),
    routinesOffline: t("botHome.routinesOffline", undefined, locale),
    routinesOfflineSaved: t("botHome.routinesOfflineSaved", undefined, locale),
    routinesUnavailable: t("botHome.routinesUnavailable", undefined, locale),
    routinesError: t("botHome.routinesError", undefined, locale),
    routinesRetry: t("botHome.routinesRetry", undefined, locale),
    routinesEmpty: t("botHome.routinesEmpty", undefined, locale),
    routinesEmptyHint: t("botHome.routinesEmptyHint", undefined, locale),
    routinesShowMore: t("botHome.routinesShowMore", undefined, locale),
    routinesShowLess: t("botHome.routinesShowLess", undefined, locale),
    routineSwitchLabel: t("botHome.routineSwitchLabel", undefined, locale),
    routinePaused: t("botHome.routinePaused", undefined, locale),
    routineNeverRun: t("botHome.routineNeverRun", undefined, locale),
    routineRunning: t("botHome.routineRunning", undefined, locale),
    routineSucceeded: t("botHome.routineSucceeded", undefined, locale),
    routineFailed: t("botHome.routineFailed", undefined, locale),
    routineToggleFailed: t("botHome.routineToggleFailed", undefined, locale),
  };
}

export type BotHomeCopy = { readonly [K in keyof ReturnType<typeof buildBotHomeCopy>]: string };

export function botHomeCopy(locale: WebLocale): BotHomeCopy {
  return buildBotHomeCopy(locale);
}

export function useBotHomeCopy(): BotHomeCopy {
  return botHomeCopy(useWebLocale());
}

/** Fills {name} slots in a copy string; a slot without a value stays as written so a missing value shows. */
export function fillCopy(template: string, vars: Readonly<Record<string, string | number>>): string {
  return template.replace(/\{(\w+)\}/g, (slot, name: string) => (name in vars ? String(vars[name]) : slot));
}
