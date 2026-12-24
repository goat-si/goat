// Copy for the bot home's Work Peek, task list states, Computers and Routines cards and rail status (owner D3/D4 2026-12-04).
// The text lives in the GOAT 2 web catalogs under botHome.*; this module builds the object for one language at call time.
import { t, useWebLocale, type WebLocale } from "../i18n/index.ts";

function buildBotHomeCopy(locale: WebLocale) {
  return {
    tasksLoading: t("botHome.tasksLoading", undefined, locale),
    transcriptLoading: t("botHome.transcriptLoading", undefined, locale),
    panelLoading: t("botHome.panelLoading", undefined, locale),
    tasksOffline: t("botHome.tasksOffline", undefined, locale),
    tasksOfflineSaved: t("botHome.tasksOfflineSaved", undefined, locale),
    tasksEmptyHint: t("botHome.tasksEmptyHint", undefined, locale),
    peekLoading: t("botHome.peekLoading", undefined, locale),
    peekMissing: t("botHome.peekMissing", undefined, locale),
    peekBack: t("botHome.peekBack", undefined, locale),
    peekOpenInThreads: t("botHome.peekOpenInThreads", undefined, locale),
    peekLoadingActivity: t("botHome.peekLoadingActivity", undefined, locale),
    peekLoadingRequest: t("botHome.peekLoadingRequest", undefined, locale),
    peekAnswerInThread: t("botHome.peekAnswerInThread", undefined, locale),
    peekAnswerLabel: t("botHome.peekAnswerLabel", undefined, locale),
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
    workerWorkingFor: t("botHome.worker.workingFor", undefined, locale),
    workerStoppedAfter: t("botHome.worker.stoppedAfter", undefined, locale),
    workerWorkedFor: t("botHome.worker.workedFor", undefined, locale),
    workerStepsOne: t("botHome.worker.stepsOne", undefined, locale),
    workerStepsOther: t("botHome.worker.stepsOther", undefined, locale),
    workerStatusWorking: t("botHome.liveWorking", undefined, locale),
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
    emptyGreeting: t("botHome.emptyGreeting", undefined, locale),
    emptySubtitle: t("botHome.emptySubtitle", undefined, locale),
    emptyStartersLabel: t("botHome.emptyStartersLabel", undefined, locale),
    starterSummarizeTitle: t("botHome.starterSummarizeTitle", undefined, locale),
    starterSummarizeHint: t("botHome.starterSummarizeHint", undefined, locale),
    starterSummarizePrompt: t("botHome.starterSummarizePrompt", undefined, locale),
    starterPlanTitle: t("botHome.starterPlanTitle", undefined, locale),
    starterPlanHint: t("botHome.starterPlanHint", undefined, locale),
    starterPlanPrompt: t("botHome.starterPlanPrompt", undefined, locale),
    starterRoutineTitle: t("botHome.starterRoutineTitle", undefined, locale),
    starterRoutineHint: t("botHome.starterRoutineHint", undefined, locale),
    starterRoutinePrompt: t("botHome.starterRoutinePrompt", undefined, locale),
    starterCodeTitle: t("botHome.starterCodeTitle", undefined, locale),
    starterCodeHint: t("botHome.starterCodeHint", undefined, locale),
    starterCodePrompt: t("botHome.starterCodePrompt", undefined, locale),
    starterMemberTaskTitle: t("botHome.starterMemberTaskTitle", undefined, locale),
    starterMemberTaskHint: t("botHome.starterMemberTaskHint", undefined, locale),
    starterMemberTaskPrompt: t("botHome.starterMemberTaskPrompt", undefined, locale),
    starterMemberStatusTitle: t("botHome.starterMemberStatusTitle", undefined, locale),
    starterMemberStatusHint: t("botHome.starterMemberStatusHint", undefined, locale),
    starterMemberStatusPrompt: t("botHome.starterMemberStatusPrompt", undefined, locale),
    starterMemberRoutineTitle: t("botHome.starterMemberRoutineTitle", undefined, locale),
    starterMemberRoutineHint: t("botHome.starterMemberRoutineHint", undefined, locale),
    starterMemberRoutinePrompt: t("botHome.starterMemberRoutinePrompt", undefined, locale),
    starterMemberBriefTitle: t("botHome.starterMemberBriefTitle", undefined, locale),
    starterMemberBriefHint: t("botHome.starterMemberBriefHint", undefined, locale),
    starterMemberBriefPrompt: t("botHome.starterMemberBriefPrompt", undefined, locale),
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
    computersManageShort: t("botHome.computersManageShort", undefined, locale),
    computerThis: t("botHome.computerThis", undefined, locale),
    computerHome: t("botHome.computerHome", undefined, locale),
    computerOnline: t("botHome.computerOnline", undefined, locale),
    computerOffline: t("botHome.computerOffline", undefined, locale),
    computerGoatOff: t("botHome.computerGoatOff", undefined, locale),
    // Its link is switched Off here; GOAT may still run there (#4778).
    computerSwitchedOff: t("fleet.status.switchedOff", undefined, locale),
    computerUpdateNeeded: t("botHome.computerUpdateNeeded", undefined, locale),
    computerBlocked: t("botHome.computerBlocked", undefined, locale),
    computerReconnecting: t("botHome.computerReconnecting", undefined, locale),
    routinesTitle: t("botHome.routinesTitle", undefined, locale),
    routinesNew: t("botHome.routinesNew", undefined, locale),
    routinesNewShort: t("botHome.routinesNewShort", undefined, locale),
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
    liveThinking: t("botHome.liveThinking", undefined, locale),
    liveWorking: t("botHome.liveWorking", undefined, locale),
    liveWrappingUp: t("botHome.liveWrappingUp", undefined, locale),
    showMore: t("botHome.showMore", undefined, locale),
    showLess: t("botHome.showLess", undefined, locale),
    readReceipt: t("botHome.readReceipt", undefined, locale),
    readReceiptAt: t("botHome.readReceiptAt", undefined, locale),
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

// The main bot's purpose as the person reads it (#5620). The host writes a new main bot's purpose in English ("Your main
// bot", crates/goat2-host-core/src/bot/registry.rs, pinned by koreanShell.test.tsx) and stores it with the bot, so every
// language saw that English line. Read-only views show the localized default for exactly that stored text on the main
// bot; edit forms and saved data keep the stored string, so no profile is rewritten. A person who typed exactly the same
// English line also sees the localized default.
export const HOST_DEFAULT_MAIN_BOT_PURPOSE = "Your main bot";

export function displayBotPurpose(
  bot: { readonly purpose: string; readonly role?: string | null | undefined },
  translate: (key: "botHome.mainBotPurpose") => string,
): string {
  const purpose = bot.purpose.trim();
  return bot.role === "main" && purpose === HOST_DEFAULT_MAIN_BOT_PURPOSE ? translate("botHome.mainBotPurpose") : purpose;
}
