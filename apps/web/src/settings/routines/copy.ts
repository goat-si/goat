import type { AppEventAttemptOutcome, AppEventProvider } from "@goat2/contracts-rs";
import { t, type WebLocale } from "../../i18n/index.ts";
import type {
  RoutineLastRunStatus,
  RoutineNotificationPolicy,
  RoutineScheduleType,
  RoutineStatusFilter,
} from "./types.ts";

export interface AppEventRoutinesCopy {
  readonly legend: string;
  readonly providerLabel: string;
  readonly providers: Readonly<Record<AppEventProvider, string>>;
  readonly noAvailableProvider: string;
  readonly connectionLabel: string;
  readonly connectionPlaceholder: string;
  readonly unavailableConnection: string;
  readonly eventTypeLabel: string;
  readonly everyEvent: string;
  readonly allowedSendersLabel: string;
  readonly channelsLabel: string;
  readonly keywordsLabel: string;
  readonly emojiLabel: string;
  readonly repositoriesLabel: string;
  readonly branchesLabel: string;
  readonly recipientLabel: string;
  readonly subjectContainsLabel: string;
  readonly selfAddressLabel: string;
  readonly requireVerifiedSenderLabel: string;
  readonly coalesceLabel: string;
  readonly coalesceHint: string;
  readonly sameConversationLabel: string;
  readonly sameConversationHint: string;
  readonly triggerText: string;
  readonly catalogLoading: string;
  readonly catalogDisconnected: string;
  readonly catalogUnavailable: string;
  readonly catalogError: string;
  readonly errors: Readonly<Record<"connectionRequired" | "sendersRequired" | "eventTypeRequired" | "coalesceInvalid" | "chooseFilters", string>>;
  readonly attemptsButton: string;
  readonly attemptsTitle: (title: string) => string;
  readonly attemptsSubtitle: string;
  readonly attemptsLoading: string;
  readonly attemptsEmpty: string;
  readonly attemptsDisconnected: string;
  readonly attemptsUnavailable: string;
  readonly attemptsError: string;
  readonly attemptsRefresh: string;
  readonly recentAttemptsLabel: string;
  readonly attemptReasonLabel: string;
  readonly outcomes: Readonly<Record<AppEventAttemptOutcome, string>>;
  readonly testEventLabel: string;
  readonly testEventPlaceholder: string;
  readonly testEventButton: string;
  readonly testEventRunning: string;
  readonly testEventCompleted: string;
  readonly testEventError: string;
}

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
  readonly startLabel: string;
  readonly endLabel: string;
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
  readonly appEvent: AppEventRoutinesCopy;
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
  readonly webhook: {
    readonly presetFieldLabel: string;
    readonly presetFieldHint: string;
    readonly presets: {
      readonly simple_url: { readonly label: string; readonly description: string };
      readonly bearer_token: { readonly label: string; readonly description: string };
      readonly github: { readonly label: string; readonly description: string };
      readonly slack: { readonly label: string; readonly description: string };
      readonly standard_webhooks: { readonly label: string; readonly description: string };
      readonly custom_hmac: { readonly label: string; readonly description: string };
    };
    readonly customHeaderLabel: string;
    readonly customPrefixLabel: string;
    readonly customPrefixPlaceholder: string;
    readonly customEncodingLabel: string;
    readonly encodingHex: string;
    readonly encodingBase64: string;
    readonly customHeaderRequiredError: string;
    readonly signingSecretInputLabel: string;
    readonly signingSecretPlaceholder: string;
    readonly signingSecretSvixPlaceholder: string;
    readonly signingSecretHint: string;
    readonly signingSecretSvixHint: string;
    readonly signingSecretRequiredError: string;
    readonly signingSecretBase64Error: string;
    readonly generateSecretButton: string;
    readonly generateSecretUnavailable: string;
    readonly filtersTitle: string;
    readonly filtersHint: string;
    readonly eventTypeShortcutLabel: string;
    readonly eventTypePlaceholder: string;
    readonly eventTypeAddButton: string;
    readonly addFilterButton: string;
    readonly removeFilterLabel: (index: number) => string;
    readonly filterPathLabel: string;
    readonly filterPathPlaceholder: string;
    readonly filterOpLabel: string;
    readonly filterValueLabel: string;
    readonly filterValuePlaceholder: string;
    readonly filterInPlaceholder: string;
    readonly filterOps: {
      readonly equals: string;
      readonly notEquals: string;
      readonly startsWith: string;
      readonly in: string;
      readonly exists: string;
    };
    readonly filterErrorLimit: (max: number) => string;
    readonly filterErrorPath: (index: number) => string;
    readonly filterErrorValue: (index: number) => string;
    readonly filterErrorInValues: (index: number) => string;
    readonly activeFilterSingle: string;
    readonly activeFiltersCount: (count: number) => string;
    readonly urlLabel: string;
    readonly secretLabel: string;
    readonly bearerHeaderLabel: string;
    readonly copyUrlButton: string;
    readonly copySecretButton: string;
    readonly copyBearerButton: string;
    readonly copiedButton: string;
    readonly copyFailedError: string;
    readonly secretStoredMasked: string;
    readonly secretWriteOnlyStored: string;
    readonly rotateSecretButton: string;
    readonly rotatingSecretButton: string;
    readonly rotateSecretConfirm: string;
    readonly confirmRotateButton: string;
    readonly rotateSuccessNotice: string;
    readonly rotateError: string;
    readonly rotateTokenButton: string;
    readonly rotatingTokenButton: string;
    readonly rotateTokenConfirm: string;
    readonly confirmRotateTokenButton: string;
    readonly rotateTokenSuccessNotice: string;
    readonly rotateTokenError: string;
    readonly replaceSecretButton: string;
    readonly replacingSecretButton: string;
    readonly replaceSecretConfirm: string;
    readonly saveSecretButton: string;
    readonly replaceSecretSuccessNotice: string;
    readonly replaceSecretError: string;
    readonly captureModeLabel: string;
    readonly captureModeHint: string;
    readonly captureModeToggleLabel: (title: string) => string;
    readonly captureModeError: string;
    readonly captureSampleTitle: string;
    readonly captureSampleOwnerTitle: string;
    readonly captureSampleWaiting: string;
    readonly captureSampleVerified: string;
    readonly captureSampleUnverified: string;
    readonly testEventButton: string;
    readonly testingEventButton: string;
    readonly testEventSuccess: string;
    readonly testEventOwnerSuccess: string;
    readonly testEventError: string;
    readonly deliveriesButton: string;
    readonly deliveriesTitle: string;
    readonly deliveriesRefresh: string;
    readonly deliveriesLoading: string;
    readonly deliveriesEmptyTitle: string;
    readonly deliveriesEmptyBody: string;
    readonly deliveriesError: string;
    readonly deliveryStatusVerified: string;
    readonly deliveryStatusOwnerTest: string;
    readonly deliveryStatusOwnerReplay: string;
    readonly deliveryStatusFailed: string;
    readonly deliveryStatusCaptured: string;
    readonly deliveryStatusFiltered: string;
    readonly deliveryPayloadLabel: string;
    readonly deliveryShowPayload: string;
    readonly deliveryHidePayload: string;
    readonly deliveryNoPayload: string;
    readonly deliveryLoadingPayload: string;
    readonly deliveryLoadPayloadError: string;
    readonly deliveryReplayButton: string;
    readonly deliveryReplayingButton: string;
    readonly deliveryReplaySuccess: string;
    readonly deliveryReplayError: string;
    readonly deliveryReplayedBadge: string;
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
      app_event: t("settings.routines.scheduleTypes.appEvent", undefined, locale),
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
    startLabel: t("settings.routines.startLabel", undefined, locale),
    endLabel: t("settings.routines.endLabel", undefined, locale),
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
    appEvent: {
      legend: t("settings.routines.appEvent.legend", undefined, locale),
      providerLabel: t("settings.routines.appEvent.providerLabel", undefined, locale),
      providers: {
        email: t("settings.routines.appEvent.providers.email", undefined, locale),
        slack: t("settings.routines.appEvent.providers.slack", undefined, locale),
        discord: t("settings.routines.appEvent.providers.discord", undefined, locale),
        telegram: t("settings.routines.appEvent.providers.telegram", undefined, locale),
        github: t("settings.routines.appEvent.providers.github", undefined, locale),
        sidecar: t("settings.routines.appEvent.providers.sidecar", undefined, locale),
        connector: t("settings.routines.appEvent.providers.connector", undefined, locale),
      },
      noAvailableProvider: t("settings.routines.appEvent.noAvailableProvider", undefined, locale),
      connectionLabel: t("settings.routines.appEvent.connectionLabel", undefined, locale),
      connectionPlaceholder: t("settings.routines.appEvent.connectionPlaceholder", undefined, locale),
      unavailableConnection: t("settings.routines.appEvent.unavailableConnection", undefined, locale),
      eventTypeLabel: t("settings.routines.appEvent.eventTypeLabel", undefined, locale),
      everyEvent: t("settings.routines.appEvent.everyEvent", undefined, locale),
      allowedSendersLabel: t("settings.routines.appEvent.allowedSendersLabel", undefined, locale),
      channelsLabel: t("settings.routines.appEvent.channelsLabel", undefined, locale),
      keywordsLabel: t("settings.routines.appEvent.keywordsLabel", undefined, locale),
      emojiLabel: t("settings.routines.appEvent.emojiLabel", undefined, locale),
      repositoriesLabel: t("settings.routines.appEvent.repositoriesLabel", undefined, locale),
      branchesLabel: t("settings.routines.appEvent.branchesLabel", undefined, locale),
      recipientLabel: t("settings.routines.appEvent.recipientLabel", undefined, locale),
      subjectContainsLabel: t("settings.routines.appEvent.subjectContainsLabel", undefined, locale),
      selfAddressLabel: t("settings.routines.appEvent.selfAddressLabel", undefined, locale),
      requireVerifiedSenderLabel: t("settings.routines.appEvent.requireVerifiedSenderLabel", undefined, locale),
      coalesceLabel: t("settings.routines.appEvent.coalesceLabel", undefined, locale),
      coalesceHint: t("settings.routines.appEvent.coalesceHint", undefined, locale),
      sameConversationLabel: t("settings.routines.appEvent.sameConversationLabel", undefined, locale),
      sameConversationHint: t("settings.routines.appEvent.sameConversationHint", undefined, locale),
      triggerText: t("settings.routines.appEvent.triggerText", undefined, locale),
      catalogLoading: t("settings.routines.appEvent.catalogLoading", undefined, locale),
      catalogDisconnected: t("settings.routines.appEvent.catalogDisconnected", undefined, locale),
      catalogUnavailable: t("settings.routines.appEvent.catalogUnavailable", undefined, locale),
      catalogError: t("settings.routines.appEvent.catalogError", undefined, locale),
      errors: {
        connectionRequired: t("settings.routines.appEvent.errors.connectionRequired", undefined, locale),
        chooseFilters: t("settings.routines.appEvent.errors.chooseFilters", undefined, locale),
        sendersRequired: t("settings.routines.appEvent.errors.sendersRequired", undefined, locale),
        eventTypeRequired: t("settings.routines.appEvent.errors.eventTypeRequired", undefined, locale),
        coalesceInvalid: t("settings.routines.appEvent.errors.coalesceInvalid", undefined, locale),
      },
      attemptsButton: t("settings.routines.appEvent.attemptsButton", undefined, locale),
      attemptsTitle: (title: string) => t("settings.routines.appEvent.attemptsTitle", { title }, locale),
      attemptsSubtitle: t("settings.routines.appEvent.attemptsSubtitle", undefined, locale),
      attemptsLoading: t("settings.routines.appEvent.attemptsLoading", undefined, locale),
      attemptsEmpty: t("settings.routines.appEvent.attemptsEmpty", undefined, locale),
      attemptsDisconnected: t("settings.routines.appEvent.attemptsDisconnected", undefined, locale),
      attemptsUnavailable: t("settings.routines.appEvent.attemptsUnavailable", undefined, locale),
      attemptsError: t("settings.routines.appEvent.attemptsError", undefined, locale),
      attemptsRefresh: t("settings.routines.appEvent.attemptsRefresh", undefined, locale),
      recentAttemptsLabel: t("settings.routines.appEvent.recentAttemptsLabel", undefined, locale),
      attemptReasonLabel: t("settings.routines.appEvent.attemptReasonLabel", undefined, locale),
      outcomes: {
        started: t("settings.routines.appEvent.outcomes.started", undefined, locale),
        joined: t("settings.routines.appEvent.outcomes.joined", undefined, locale),
        filtered: t("settings.routines.appEvent.outcomes.filtered", undefined, locale),
        duplicate: t("settings.routines.appEvent.outcomes.duplicate", undefined, locale),
        skipped: t("settings.routines.appEvent.outcomes.skipped", undefined, locale),
        rejected: t("settings.routines.appEvent.outcomes.rejected", undefined, locale),
        failed: t("settings.routines.appEvent.outcomes.failed", undefined, locale),
      },
      testEventLabel: t("settings.routines.appEvent.testEventLabel", undefined, locale),
      testEventPlaceholder: t("settings.routines.appEvent.testEventPlaceholder", undefined, locale),
      testEventButton: t("settings.routines.appEvent.testEventButton", undefined, locale),
      testEventRunning: t("settings.routines.appEvent.testEventRunning", undefined, locale),
      testEventCompleted: t("settings.routines.appEvent.testEventCompleted", undefined, locale),
      testEventError: t("settings.routines.appEvent.testEventError", undefined, locale),
    },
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
    webhook: {
      presetFieldLabel: t("settings.routines.webhook.presetFieldLabel", undefined, locale),
      presetFieldHint: t("settings.routines.webhook.presetFieldHint", undefined, locale),
      presets: {
        simple_url: {
          label: t("settings.routines.webhook.presets.simpleUrl.label", undefined, locale),
          description: t("settings.routines.webhook.presets.simpleUrl.description", undefined, locale),
        },
        bearer_token: {
          label: t("settings.routines.webhook.presets.bearerToken.label", undefined, locale),
          description: t("settings.routines.webhook.presets.bearerToken.description", undefined, locale),
        },
        github: {
          label: t("settings.routines.webhook.presets.github.label", undefined, locale),
          description: t("settings.routines.webhook.presets.github.description", undefined, locale),
        },
        slack: {
          label: t("settings.routines.webhook.presets.slack.label", undefined, locale),
          description: t("settings.routines.webhook.presets.slack.description", undefined, locale),
        },
        standard_webhooks: {
          label: t("settings.routines.webhook.presets.standardWebhooks.label", undefined, locale),
          description: t("settings.routines.webhook.presets.standardWebhooks.description", undefined, locale),
        },
        custom_hmac: {
          label: t("settings.routines.webhook.presets.customHmac.label", undefined, locale),
          description: t("settings.routines.webhook.presets.customHmac.description", undefined, locale),
        },
      },
      customHeaderLabel: t("settings.routines.webhook.customHeaderLabel", undefined, locale),
      customPrefixLabel: t("settings.routines.webhook.customPrefixLabel", undefined, locale),
      customPrefixPlaceholder: t("settings.routines.webhook.customPrefixPlaceholder", undefined, locale),
      customEncodingLabel: t("settings.routines.webhook.customEncodingLabel", undefined, locale),
      encodingHex: t("settings.routines.webhook.encodingHex", undefined, locale),
      encodingBase64: t("settings.routines.webhook.encodingBase64", undefined, locale),
      customHeaderRequiredError: t("settings.routines.webhook.customHeaderRequiredError", undefined, locale),
      signingSecretInputLabel: t("settings.routines.webhook.signingSecretInputLabel", undefined, locale),
      signingSecretPlaceholder: t("settings.routines.webhook.signingSecretPlaceholder", undefined, locale),
      signingSecretSvixPlaceholder: t("settings.routines.webhook.signingSecretSvixPlaceholder", undefined, locale),
      signingSecretHint: t("settings.routines.webhook.signingSecretHint", undefined, locale),
      signingSecretSvixHint: t("settings.routines.webhook.signingSecretSvixHint", undefined, locale),
      signingSecretRequiredError: t("settings.routines.webhook.signingSecretRequiredError", undefined, locale),
      signingSecretBase64Error: t("settings.routines.webhook.signingSecretBase64Error", undefined, locale),
      generateSecretButton: t("settings.routines.webhook.generateSecretButton", undefined, locale),
      generateSecretUnavailable: t("settings.routines.webhook.generateSecretUnavailable", undefined, locale),
      filtersTitle: t("settings.routines.webhook.filtersTitle", undefined, locale),
      filtersHint: t("settings.routines.webhook.filtersHint", undefined, locale),
      eventTypeShortcutLabel: t("settings.routines.webhook.eventTypeShortcutLabel", undefined, locale),
      eventTypePlaceholder: t("settings.routines.webhook.eventTypePlaceholder", undefined, locale),
      eventTypeAddButton: t("settings.routines.webhook.eventTypeAddButton", undefined, locale),
      addFilterButton: t("settings.routines.webhook.addFilterButton", undefined, locale),
      removeFilterLabel: (index: number) => t("settings.routines.webhook.removeFilterLabel", { index }, locale),
      filterPathLabel: t("settings.routines.webhook.filterPathLabel", undefined, locale),
      filterPathPlaceholder: t("settings.routines.webhook.filterPathPlaceholder", undefined, locale),
      filterOpLabel: t("settings.routines.webhook.filterOpLabel", undefined, locale),
      filterValueLabel: t("settings.routines.webhook.filterValueLabel", undefined, locale),
      filterValuePlaceholder: t("settings.routines.webhook.filterValuePlaceholder", undefined, locale),
      filterInPlaceholder: t("settings.routines.webhook.filterInPlaceholder", undefined, locale),
      filterOps: {
        equals: t("settings.routines.webhook.filterOps.equals", undefined, locale),
        notEquals: t("settings.routines.webhook.filterOps.notEquals", undefined, locale),
        startsWith: t("settings.routines.webhook.filterOps.startsWith", undefined, locale),
        in: t("settings.routines.webhook.filterOps.in", undefined, locale),
        exists: t("settings.routines.webhook.filterOps.exists", undefined, locale),
      },
      filterErrorLimit: (max: number) => t("settings.routines.webhook.filterErrorLimit", { max }, locale),
      filterErrorPath: (index: number) => t("settings.routines.webhook.filterErrorPath", { index }, locale),
      filterErrorValue: (index: number) => t("settings.routines.webhook.filterErrorValue", { index }, locale),
      filterErrorInValues: (index: number) => t("settings.routines.webhook.filterErrorInValues", { index }, locale),
      activeFilterSingle: t("settings.routines.webhook.activeFilterSingle", undefined, locale),
      activeFiltersCount: (count: number) => t("settings.routines.webhook.activeFiltersCount", { count }, locale),
      urlLabel: t("settings.routines.webhook.urlLabel", undefined, locale),
      secretLabel: t("settings.routines.webhook.secretLabel", undefined, locale),
      bearerHeaderLabel: t("settings.routines.webhook.bearerHeaderLabel", undefined, locale),
      copyUrlButton: t("settings.routines.webhook.copyUrlButton", undefined, locale),
      copySecretButton: t("settings.routines.webhook.copySecretButton", undefined, locale),
      copyBearerButton: t("settings.routines.webhook.copyBearerButton", undefined, locale),
      copiedButton: t("settings.routines.webhook.copiedButton", undefined, locale),
      copyFailedError: t("settings.routines.webhook.copyFailedError", undefined, locale),
      secretStoredMasked: t("settings.routines.webhook.secretStoredMasked", undefined, locale),
      secretWriteOnlyStored: t("settings.routines.webhook.secretWriteOnlyStored", undefined, locale),
      rotateSecretButton: t("settings.routines.webhook.rotateSecretButton", undefined, locale),
      rotatingSecretButton: t("settings.routines.webhook.rotatingSecretButton", undefined, locale),
      rotateSecretConfirm: t("settings.routines.webhook.rotateSecretConfirm", undefined, locale),
      confirmRotateButton: t("settings.routines.webhook.confirmRotateButton", undefined, locale),
      rotateSuccessNotice: t("settings.routines.webhook.rotateSuccessNotice", undefined, locale),
      rotateError: t("settings.routines.webhook.rotateError", undefined, locale),
      rotateTokenButton: t("settings.routines.webhook.rotateTokenButton", undefined, locale),
      rotatingTokenButton: t("settings.routines.webhook.rotatingTokenButton", undefined, locale),
      rotateTokenConfirm: t("settings.routines.webhook.rotateTokenConfirm", undefined, locale),
      confirmRotateTokenButton: t("settings.routines.webhook.confirmRotateTokenButton", undefined, locale),
      rotateTokenSuccessNotice: t("settings.routines.webhook.rotateTokenSuccessNotice", undefined, locale),
      rotateTokenError: t("settings.routines.webhook.rotateTokenError", undefined, locale),
      replaceSecretButton: t("settings.routines.webhook.replaceSecretButton", undefined, locale),
      replacingSecretButton: t("settings.routines.webhook.replacingSecretButton", undefined, locale),
      replaceSecretConfirm: t("settings.routines.webhook.replaceSecretConfirm", undefined, locale),
      saveSecretButton: t("settings.routines.webhook.saveSecretButton", undefined, locale),
      replaceSecretSuccessNotice: t("settings.routines.webhook.replaceSecretSuccessNotice", undefined, locale),
      replaceSecretError: t("settings.routines.webhook.replaceSecretError", undefined, locale),
      captureModeLabel: t("settings.routines.webhook.captureModeLabel", undefined, locale),
      captureModeHint: t("settings.routines.webhook.captureModeHint", undefined, locale),
      captureModeToggleLabel: (title: string) =>
        t("settings.routines.webhook.captureModeToggleLabel", { title }, locale),
      captureModeError: t("settings.routines.webhook.captureModeError", undefined, locale),
      captureSampleTitle: t("settings.routines.webhook.captureSampleTitle", undefined, locale),
      captureSampleOwnerTitle: t("settings.routines.webhook.captureSampleOwnerTitle", undefined, locale),
      captureSampleWaiting: t("settings.routines.webhook.captureSampleWaiting", undefined, locale),
      captureSampleVerified: t("settings.routines.webhook.captureSampleVerified", undefined, locale),
      captureSampleUnverified: t("settings.routines.webhook.captureSampleUnverified", undefined, locale),
      testEventButton: t("settings.routines.webhook.testEventButton", undefined, locale),
      testingEventButton: t("settings.routines.webhook.testingEventButton", undefined, locale),
      testEventSuccess: t("settings.routines.webhook.testEventSuccess", undefined, locale),
      testEventOwnerSuccess: t("settings.routines.webhook.testEventOwnerSuccess", undefined, locale),
      testEventError: t("settings.routines.webhook.testEventError", undefined, locale),
      deliveriesButton: t("settings.routines.webhook.deliveriesButton", undefined, locale),
      deliveriesTitle: t("settings.routines.webhook.deliveriesTitle", undefined, locale),
      deliveriesRefresh: t("settings.routines.webhook.deliveriesRefresh", undefined, locale),
      deliveriesLoading: t("settings.routines.webhook.deliveriesLoading", undefined, locale),
      deliveriesEmptyTitle: t("settings.routines.webhook.deliveriesEmptyTitle", undefined, locale),
      deliveriesEmptyBody: t("settings.routines.webhook.deliveriesEmptyBody", undefined, locale),
      deliveriesError: t("settings.routines.webhook.deliveriesError", undefined, locale),
      deliveryStatusVerified: t("settings.routines.webhook.deliveryStatusVerified", undefined, locale),
      deliveryStatusOwnerTest: t("settings.routines.webhook.deliveryStatusOwnerTest", undefined, locale),
      deliveryStatusOwnerReplay: t("settings.routines.webhook.deliveryStatusOwnerReplay", undefined, locale),
      deliveryStatusFailed: t("settings.routines.webhook.deliveryStatusFailed", undefined, locale),
      deliveryStatusCaptured: t("settings.routines.webhook.deliveryStatusCaptured", undefined, locale),
      deliveryStatusFiltered: t("settings.routines.webhook.deliveryStatusFiltered", undefined, locale),
      deliveryPayloadLabel: t("settings.routines.webhook.deliveryPayloadLabel", undefined, locale),
      deliveryShowPayload: t("settings.routines.webhook.deliveryShowPayload", undefined, locale),
      deliveryHidePayload: t("settings.routines.webhook.deliveryHidePayload", undefined, locale),
      deliveryNoPayload: t("settings.routines.webhook.deliveryNoPayload", undefined, locale),
      deliveryLoadingPayload: t("settings.routines.webhook.deliveryLoadingPayload", undefined, locale),
      deliveryLoadPayloadError: t("settings.routines.webhook.deliveryLoadPayloadError", undefined, locale),
      deliveryReplayButton: t("settings.routines.webhook.deliveryReplayButton", undefined, locale),
      deliveryReplayingButton: t("settings.routines.webhook.deliveryReplayingButton", undefined, locale),
      deliveryReplaySuccess: t("settings.routines.webhook.deliveryReplaySuccess", undefined, locale),
      deliveryReplayError: t("settings.routines.webhook.deliveryReplayError", undefined, locale),
      deliveryReplayedBadge: t("settings.routines.webhook.deliveryReplayedBadge", undefined, locale),
    },
  };
}
