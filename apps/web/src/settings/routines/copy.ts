import { t, type WebLocale } from "../../i18n/index.ts";
import type {
  RoutineLastRunStatus,
  RoutineNotificationPolicy,
  RoutineScheduleType,
  RoutineStatusFilter,
} from "./types.ts";

export interface RoutinesCopy {
  readonly pageTitle: string;
  readonly pageSubtitle: string;
  readonly createRoutineButton: string;
  readonly closeFormButton: string;
  readonly loadingLabel: string;
  readonly retryButton: string;
  readonly disconnectedTitle: string;
  readonly disconnectedBody: string;
  readonly unavailableTitle: string;
  readonly unavailableBody: string;
  readonly errorTitle: string;
  readonly errorBody: string;
  readonly emptyTitle: string;
  readonly emptyBody: string;
  readonly filteredEmptyTitle: string;
  readonly filteredEmptyBody: string;
  readonly clearFiltersButton: string;
  readonly summaryTotalLabel: string;
  readonly summaryActiveLabel: string;
  readonly summaryPausedLabel: string;
  readonly summaryFailedLabel: string;
  readonly statusFilterLabel: string;
  readonly statusFilters: Readonly<Record<RoutineStatusFilter, string>>;
  readonly searchLabel: string;
  readonly searchPlaceholder: string;
  readonly scheduleTypes: Readonly<Record<RoutineScheduleType, string>>;
  readonly lastRunStatuses: Readonly<Record<RoutineLastRunStatus, string>>;
  readonly notificationPolicies: Readonly<Record<RoutineNotificationPolicy, string>>;
  readonly nextRunLabel: string;
  readonly lastRunLabel: string;
  readonly notificationsLabel: string;
  readonly pausedText: string;
  readonly enabledText: string;
  readonly webhookTriggerText: string;
  readonly webhookSignatureSet: string;
  readonly webhookSignatureNone: string;
  readonly openLastRunThreadButton: string;
  readonly createdByAgentPrefix: string;
  readonly fallbackThreadLabel: string;
  readonly toggleLabel: (title: string) => string;
  readonly runNowButton: string;
  readonly runningNowButton: string;
  readonly pauseButton: string;
  readonly resumeButton: string;
  readonly deleteButton: string;
  readonly deleteConfirmPrompt: (title: string) => string;
  readonly confirmDeleteButton: string;
  readonly deletingButton: string;
  readonly cancelButton: string;
  readonly createTitle: string;
  readonly createSubtitle: string;
  readonly titleFieldLabel: string;
  readonly titleFieldPlaceholder: string;
  readonly promptFieldLabel: string;
  readonly promptFieldPlaceholder: string;
  readonly scheduleTypeFieldLabel: string;
  readonly intervalMinutesLabel: string;
  readonly intervalMinutesHint: string;
  readonly timeOfDayLabel: string;
  readonly timeOfDayHint: string;
  readonly weekdaysLabel: string;
  readonly weekdaysHint: string;
  readonly webhookHeaderLabel: string;
  readonly webhookHeaderPlaceholder: string;
  readonly webhookHint: string;
  readonly notificationPolicyFieldLabel: string;
  readonly botFieldLabel: string;
  readonly botFieldHint: string;
  readonly botNone: string;
  readonly botOtherThread: string;
  readonly botSelectLabel: (title: string) => string;
  readonly genericBotUpdateError: string;
  readonly saveRoutineButton: string;
  readonly savingRoutineButton: string;
  readonly titleRequiredError: string;
  readonly promptRequiredError: string;
  readonly intervalInvalidError: string;
  readonly timeInvalidError: string;
  readonly genericCreateError: string;
  readonly genericToggleError: string;
  readonly genericRunNowError: string;
  readonly genericDeleteError: string;
  readonly statusCreated: (title: string) => string;
  readonly statusRunStarted: (title: string) => string;
  readonly statusDeleted: (title: string) => string;
  readonly cardCreatedBadge: string;
  readonly cardScheduleLabel: string;
  readonly cardOpenInSettingsButton: string;
  readonly globalTitle: string;
  readonly globalSubtitle: string;
  readonly openRoutinesButton: string;
  readonly globalManagerHintTitle: string;
  readonly globalManagerHintBody: string;
  readonly globalDefaultsTitle: string;
  readonly globalDefaultsSubtitle: string;
  readonly globalDefaultTriggerLabel: string;
  readonly globalDefaultIntervalLabel: string;
  readonly globalDefaultTimeLabel: string;
  readonly globalDefaultNotificationLabel: string;
  readonly globalSaveButton: string;
  readonly globalResetButton: string;
  readonly globalSavedNotice: string;
  readonly globalResetNotice: string;
  readonly globalHostStatusTitle: string;
  readonly globalHostStatusChecking: string;
  readonly globalHostStatusAvailable: string;
  readonly globalHostStatusUnavailable: string;
  readonly globalHostStatusDisconnected: string;
  readonly starters: {
    readonly heading: string;
    readonly useTemplate: string;
    readonly prTriageTitle: string;
    readonly prTriageDescription: string;
    readonly prTriageSchedule: string;
    readonly prTriagePrompt: string;
    readonly morningDigestTitle: string;
    readonly morningDigestDescription: string;
    readonly morningDigestSchedule: string;
    readonly morningDigestPrompt: string;
    readonly releaseHygieneTitle: string;
    readonly releaseHygieneDescription: string;
    readonly releaseHygieneSchedule: string;
    readonly releaseHygienePrompt: string;
  };
}

export function getRoutinesCopy(locale: WebLocale): RoutinesCopy {
  return {
    pageTitle: t("settings.routines.pageTitle", undefined, locale),
    pageSubtitle: t("settings.routines.pageSubtitle", undefined, locale),
    createRoutineButton: t("settings.routines.createRoutineButton", undefined, locale),
    closeFormButton: t("settings.routines.closeFormButton", undefined, locale),
    loadingLabel: t("settings.routines.loadingLabel", undefined, locale),
    retryButton: t("settings.routines.retryButton", undefined, locale),
    disconnectedTitle: t("settings.routines.disconnectedTitle", undefined, locale),
    disconnectedBody: t("settings.routines.disconnectedBody", undefined, locale),
    unavailableTitle: t("settings.routines.unavailableTitle", undefined, locale),
    unavailableBody: t("settings.routines.unavailableBody", undefined, locale),
    errorTitle: t("settings.routines.errorTitle", undefined, locale),
    errorBody: t("settings.routines.errorBody", undefined, locale),
    emptyTitle: t("settings.routines.emptyTitle", undefined, locale),
    emptyBody: t("settings.routines.emptyBody", undefined, locale),
    filteredEmptyTitle: t("settings.routines.filteredEmptyTitle", undefined, locale),
    filteredEmptyBody: t("settings.routines.filteredEmptyBody", undefined, locale),
    clearFiltersButton: t("settings.routines.clearFiltersButton", undefined, locale),
    summaryTotalLabel: t("settings.routines.summaryTotalLabel", undefined, locale),
    summaryActiveLabel: t("settings.routines.summaryActiveLabel", undefined, locale),
    summaryPausedLabel: t("settings.routines.summaryPausedLabel", undefined, locale),
    summaryFailedLabel: t("settings.routines.summaryFailedLabel", undefined, locale),
    statusFilterLabel: t("settings.routines.statusFilterLabel", undefined, locale),
    statusFilters: {
      all: t("settings.routines.statusFilters.all", undefined, locale),
      active: t("settings.routines.statusFilters.active", undefined, locale),
      paused: t("settings.routines.statusFilters.paused", undefined, locale),
      failed: t("settings.routines.statusFilters.failed", undefined, locale),
    },
    searchLabel: t("settings.routines.searchLabel", undefined, locale),
    searchPlaceholder: t("settings.routines.searchPlaceholder", undefined, locale),
    scheduleTypes: {
      interval: t("settings.routines.scheduleTypes.interval", undefined, locale),
      fixed_time: t("settings.routines.scheduleTypes.fixedTime", undefined, locale),
      webhook: t("settings.routines.scheduleTypes.webhook", undefined, locale),
    },
    lastRunStatuses: {
      never: t("settings.routines.lastRunStatuses.never", undefined, locale),
      running: t("settings.routines.lastRunStatuses.running", undefined, locale),
      succeeded: t("settings.routines.lastRunStatuses.succeeded", undefined, locale),
      failed: t("settings.routines.lastRunStatuses.failed", undefined, locale),
    },
    notificationPolicies: {
      all_runs: t("settings.routines.notificationPolicies.allRuns", undefined, locale),
      failed_runs_only: t("settings.routines.notificationPolicies.failedRunsOnly", undefined, locale),
      important_updates: t("settings.routines.notificationPolicies.importantUpdates", undefined, locale),
    },
    nextRunLabel: t("settings.routines.nextRunLabel", undefined, locale),
    lastRunLabel: t("settings.routines.lastRunLabel", undefined, locale),
    notificationsLabel: t("settings.routines.notificationsLabel", undefined, locale),
    pausedText: t("settings.routines.pausedText", undefined, locale),
    enabledText: t("settings.routines.enabledText", undefined, locale),
    webhookTriggerText: t("settings.routines.webhookTriggerText", undefined, locale),
    webhookSignatureSet: t("settings.routines.webhookSignatureSet", undefined, locale),
    webhookSignatureNone: t("settings.routines.webhookSignatureNone", undefined, locale),
    openLastRunThreadButton: t("settings.routines.openLastRunThreadButton", undefined, locale),
    createdByAgentPrefix: t("settings.routines.createdByAgentPrefix", undefined, locale),
    fallbackThreadLabel: t("settings.routines.fallbackThreadLabel", undefined, locale),
    toggleLabel: (title: string) => t("settings.routines.toggleLabel", { title }, locale),
    runNowButton: t("settings.routines.runNowButton", undefined, locale),
    runningNowButton: t("settings.routines.runningNowButton", undefined, locale),
    pauseButton: t("settings.routines.pauseButton", undefined, locale),
    resumeButton: t("settings.routines.resumeButton", undefined, locale),
    deleteButton: t("settings.routines.deleteButton", undefined, locale),
    deleteConfirmPrompt: (title: string) => t("settings.routines.deleteConfirmPrompt", { title }, locale),
    confirmDeleteButton: t("settings.routines.confirmDeleteButton", undefined, locale),
    deletingButton: t("settings.routines.deletingButton", undefined, locale),
    cancelButton: t("settings.routines.cancelButton", undefined, locale),
    createTitle: t("settings.routines.createTitle", undefined, locale),
    createSubtitle: t("settings.routines.createSubtitle", undefined, locale),
    titleFieldLabel: t("settings.routines.titleFieldLabel", undefined, locale),
    titleFieldPlaceholder: t("settings.routines.titleFieldPlaceholder", undefined, locale),
    promptFieldLabel: t("settings.routines.promptFieldLabel", undefined, locale),
    promptFieldPlaceholder: t("settings.routines.promptFieldPlaceholder", undefined, locale),
    scheduleTypeFieldLabel: t("settings.routines.scheduleTypeFieldLabel", undefined, locale),
    intervalMinutesLabel: t("settings.routines.intervalMinutesLabel", undefined, locale),
    intervalMinutesHint: t("settings.routines.intervalMinutesHint", undefined, locale),
    timeOfDayLabel: t("settings.routines.timeOfDayLabel", undefined, locale),
    timeOfDayHint: t("settings.routines.timeOfDayHint", undefined, locale),
    weekdaysLabel: t("settings.routines.weekdaysLabel", undefined, locale),
    weekdaysHint: t("settings.routines.weekdaysHint", undefined, locale),
    webhookHeaderLabel: t("settings.routines.webhookHeaderLabel", undefined, locale),
    webhookHeaderPlaceholder: t("settings.routines.webhookHeaderPlaceholder", undefined, locale),
    webhookHint: t("settings.routines.webhookHint", undefined, locale),
    notificationPolicyFieldLabel: t("settings.routines.notificationPolicyFieldLabel", undefined, locale),
    botFieldLabel: t("settings.routines.botFieldLabel", undefined, locale),
    botFieldHint: t("settings.routines.botFieldHint", undefined, locale),
    botNone: t("settings.routines.botNone", undefined, locale),
    botOtherThread: t("settings.routines.botOtherThread", undefined, locale),
    botSelectLabel: (title: string) => t("settings.routines.botSelectLabel", { title }, locale),
    genericBotUpdateError: t("settings.routines.genericBotUpdateError", undefined, locale),
    saveRoutineButton: t("settings.routines.saveRoutineButton", undefined, locale),
    savingRoutineButton: t("settings.routines.savingRoutineButton", undefined, locale),
    titleRequiredError: t("settings.routines.titleRequiredError", undefined, locale),
    promptRequiredError: t("settings.routines.promptRequiredError", undefined, locale),
    intervalInvalidError: t("settings.routines.intervalInvalidError", undefined, locale),
    timeInvalidError: t("settings.routines.timeInvalidError", undefined, locale),
    genericCreateError: t("settings.routines.genericCreateError", undefined, locale),
    genericToggleError: t("settings.routines.genericToggleError", undefined, locale),
    genericRunNowError: t("settings.routines.genericRunNowError", undefined, locale),
    genericDeleteError: t("settings.routines.genericDeleteError", undefined, locale),
    statusCreated: (title: string) => t("settings.routines.statusCreated", { title }, locale),
    statusRunStarted: (title: string) => t("settings.routines.statusRunStarted", { title }, locale),
    statusDeleted: (title: string) => t("settings.routines.statusDeleted", { title }, locale),
    cardCreatedBadge: t("settings.routines.cardCreatedBadge", undefined, locale),
    cardScheduleLabel: t("settings.routines.cardScheduleLabel", undefined, locale),
    cardOpenInSettingsButton: t("settings.routines.cardOpenInSettingsButton", undefined, locale),
    globalTitle: t("settings.routines.globalTitle", undefined, locale),
    globalSubtitle: t("settings.routines.globalSubtitle", undefined, locale),
    openRoutinesButton: t("settings.routines.openRoutinesButton", undefined, locale),
    globalManagerHintTitle: t("settings.routines.globalManagerHintTitle", undefined, locale),
    globalManagerHintBody: t("settings.routines.globalManagerHintBody", undefined, locale),
    globalDefaultsTitle: t("settings.routines.globalDefaultsTitle", undefined, locale),
    globalDefaultsSubtitle: t("settings.routines.globalDefaultsSubtitle", undefined, locale),
    globalDefaultTriggerLabel: t("settings.routines.globalDefaultTriggerLabel", undefined, locale),
    globalDefaultIntervalLabel: t("settings.routines.globalDefaultIntervalLabel", undefined, locale),
    globalDefaultTimeLabel: t("settings.routines.globalDefaultTimeLabel", undefined, locale),
    globalDefaultNotificationLabel: t("settings.routines.globalDefaultNotificationLabel", undefined, locale),
    globalSaveButton: t("settings.routines.globalSaveButton", undefined, locale),
    globalResetButton: t("settings.routines.globalResetButton", undefined, locale),
    globalSavedNotice: t("settings.routines.globalSavedNotice", undefined, locale),
    globalResetNotice: t("settings.routines.globalResetNotice", undefined, locale),
    globalHostStatusTitle: t("settings.routines.globalHostStatusTitle", undefined, locale),
    globalHostStatusChecking: t("settings.routines.globalHostStatusChecking", undefined, locale),
    globalHostStatusAvailable: t("settings.routines.globalHostStatusAvailable", undefined, locale),
    globalHostStatusUnavailable: t("settings.routines.globalHostStatusUnavailable", undefined, locale),
    globalHostStatusDisconnected: t("settings.routines.globalHostStatusDisconnected", undefined, locale),
    starters: {
      heading: t("settings.routines.starters.heading", undefined, locale),
      useTemplate: t("settings.routines.starters.useTemplate", undefined, locale),
      prTriageTitle: t("settings.routines.starters.prTriage.title", undefined, locale),
      prTriageDescription: t("settings.routines.starters.prTriage.description", undefined, locale),
      prTriageSchedule: t("settings.routines.starters.prTriage.schedule", undefined, locale),
      prTriagePrompt: t("settings.routines.starters.prTriage.prompt", undefined, locale),
      morningDigestTitle: t("settings.routines.starters.morningDigest.title", undefined, locale),
      morningDigestDescription: t("settings.routines.starters.morningDigest.description", undefined, locale),
      morningDigestSchedule: t("settings.routines.starters.morningDigest.schedule", undefined, locale),
      morningDigestPrompt: t("settings.routines.starters.morningDigest.prompt", undefined, locale),
      releaseHygieneTitle: t("settings.routines.starters.releaseHygiene.title", undefined, locale),
      releaseHygieneDescription: t("settings.routines.starters.releaseHygiene.description", undefined, locale),
      releaseHygieneSchedule: t("settings.routines.starters.releaseHygiene.schedule", undefined, locale),
      releaseHygienePrompt: t("settings.routines.starters.releaseHygiene.prompt", undefined, locale),
    },
  };
}
