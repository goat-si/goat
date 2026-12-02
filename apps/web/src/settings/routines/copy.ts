import type { WebLocale } from "../../i18n/index.ts";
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
}

const EN_COPY: RoutinesCopy = {
  pageTitle: "Scheduled tasks",
  pageSubtitle: "Automate recurring checks, daily summaries, and webhook-driven routines in GOAT.",
  createRoutineButton: "Create routine",
  closeFormButton: "Close",
  loadingLabel: "Loading scheduled tasks",
  retryButton: "Try again",
  disconnectedTitle: "Host not connected",
  disconnectedBody: "Connect to your GOAT host to view or manage scheduled routines.",
  unavailableTitle: "Scheduled tasks unavailable on this host",
  unavailableBody:
    "The connected host does not expose the scheduled tasks command yet. Update or restart the host, then try again.",
  errorTitle: "Could not load scheduled tasks",
  errorBody: "The host returned an unexpected error while loading scheduled tasks. Try again.",
  emptyTitle: "No routines scheduled yet",
  emptyBody:
    "Create an interval, fixed-time, or webhook routine to run repeatable agent work automatically.",
  filteredEmptyTitle: "No matching routines",
  filteredEmptyBody: "No routines match the selected filter and search query.",
  clearFiltersButton: "Clear filters",
  summaryTotalLabel: "Total",
  summaryActiveLabel: "Active",
  summaryPausedLabel: "Paused",
  summaryFailedLabel: "Failed",
  statusFilterLabel: "Filter routines by status",
  statusFilters: {
    all: "All",
    active: "Active",
    paused: "Paused",
    failed: "Failed",
  },
  searchLabel: "Search routines",
  searchPlaceholder: "Filter by title, prompt, or project",
  scheduleTypes: {
    interval: "Interval",
    fixed_time: "Fixed time",
    webhook: "Webhook",
  },
  lastRunStatuses: {
    never: "Never",
    running: "Running",
    succeeded: "Succeeded",
    failed: "Failed",
  },
  notificationPolicies: {
    all_runs: "All runs",
    failed_runs_only: "Failed runs only",
    important_updates: "Important updates",
  },
  nextRunLabel: "Next run",
  lastRunLabel: "Last run",
  notificationsLabel: "Notifications",
  pausedText: "Paused",
  enabledText: "Active",
  webhookTriggerText: "On incoming webhook",
  webhookSignatureSet: "Signature check enabled",
  webhookSignatureNone: "URL token only",
  openLastRunThreadButton: "Open run thread",
  createdByAgentPrefix: "Created by agent",
  fallbackThreadLabel: "View thread",
  toggleLabel: (title) => `Enable routine ${title}`,
  runNowButton: "Run now",
  runningNowButton: "Starting...",
  pauseButton: "Pause",
  resumeButton: "Resume",
  deleteButton: "Delete",
  deleteConfirmPrompt: (title) => `Delete "${title}"? Scheduled runs for this routine will stop permanently.`,
  confirmDeleteButton: "Confirm delete",
  deletingButton: "Deleting...",
  cancelButton: "Cancel",
  createTitle: "New routine",
  createSubtitle: "Runs asynchronously in a host thread without blocking active work.",
  titleFieldLabel: "Routine title",
  titleFieldPlaceholder: "Morning release readiness check",
  promptFieldLabel: "Prompt",
  promptFieldPlaceholder: "Review open build checks and summarize blockers.",
  scheduleTypeFieldLabel: "Trigger type",
  intervalMinutesLabel: "Run every (minutes)",
  intervalMinutesHint: "Minimum 1 minute.",
  timeOfDayLabel: "Local time (HH:MM)",
  timeOfDayHint: "24-hour format, such as 09:30.",
  weekdaysLabel: "Weekdays (optional)",
  weekdaysHint: "Leave all unselected to run every day.",
  webhookHeaderLabel: "Signature header (optional)",
  webhookHeaderPlaceholder: "x-signature-256",
  webhookHint: "Runs whenever a matching webhook request reaches your host.",
  notificationPolicyFieldLabel: "Notifications",
  saveRoutineButton: "Create routine",
  savingRoutineButton: "Creating...",
  titleRequiredError: "Enter a routine title.",
  promptRequiredError: "Enter instructions for this routine.",
  intervalInvalidError: "Enter an interval of at least 1 minute.",
  timeInvalidError: "Enter a valid 24-hour time such as 09:30.",
  genericCreateError: "Could not create routine. Your input is preserved so you can try again.",
  genericToggleError: "Could not update routine status. Try again.",
  genericRunNowError: "Could not start this routine. Try again.",
  genericDeleteError: "Could not delete this routine. Try again.",
  statusCreated: (title) => `Created routine "${title}".`,
  statusRunStarted: (title) => `Started run for "${title}".`,
  statusDeleted: (title) => `Deleted routine "${title}".`,
  cardCreatedBadge: "Routine created",
  cardScheduleLabel: "Schedule",
  cardOpenInSettingsButton: "Open in Settings",
  globalTitle: "Routines",
  globalSubtitle: "Global defaults for new routines and host scheduler status. Manage individual routines from the Routines rail view.",
  openRoutinesButton: "Open Routines",
  globalManagerHintTitle: "Manage individual routines in the Routines view",
  globalManagerHintBody:
    "Create, pause, trigger, or delete scheduled routines from the Routines destination in the left rail. This settings page configures shared defaults only.",
  globalDefaultsTitle: "Default routine settings",
  globalDefaultsSubtitle: "Pre-filled whenever you create a new routine on this device.",
  globalDefaultTriggerLabel: "Default trigger type",
  globalDefaultIntervalLabel: "Default interval (minutes)",
  globalDefaultTimeLabel: "Default local time (HH:MM)",
  globalDefaultNotificationLabel: "Default notification policy",
  globalSaveButton: "Save defaults",
  globalResetButton: "Reset to defaults",
  globalSavedNotice: "Saved routine defaults.",
  globalResetNotice: "Restored default routine settings.",
  globalHostStatusTitle: "Host scheduler status",
  globalHostStatusChecking: "Checking connected host capabilities...",
  globalHostStatusAvailable: "Connected host advertises WebSocket routine management.",
  globalHostStatusUnavailable:
    "Connected host does not advertise WebSocket routine commands yet. Scheduled tasks created via agent tools remain managed by the host scheduler.",
  globalHostStatusDisconnected: "Host not connected. Connect to a GOAT host to inspect scheduler availability.",
};

const KO_COPY: RoutinesCopy = {
  pageTitle: "예약 작업",
  pageSubtitle: "반복 점검, 일일 요약, 웹훅 기반 루틴을 GOAT에서 자동으로 실행해요.",
  createRoutineButton: "루틴 만들기",
  closeFormButton: "닫기",
  loadingLabel: "예약 작업 불러오는 중",
  retryButton: "다시 시도",
  disconnectedTitle: "호스트에 연결되지 않았어요",
  disconnectedBody: "예약 작업을 보거나 관리하려면 GOAT 호스트에 연결해 주세요.",
  unavailableTitle: "이 호스트에서는 예약 작업을 사용할 수 없어요",
  unavailableBody:
    "연결된 호스트가 아직 예약 작업 명령을 지원하지 않아요. 호스트를 업데이트하거나 다시 시작한 뒤 시도해 주세요.",
  errorTitle: "예약 작업을 불러오지 못했어요",
  errorBody: "예약 작업을 불러오는 중 호스트 오류가 발생했어요. 다시 시도해 주세요.",
  emptyTitle: "아직 예약한 루틴이 없어요",
  emptyBody: "간격, 고정 시각, 웹훅 트리거로 반복 작업을 자동 실행해 보세요.",
  filteredEmptyTitle: "조건에 맞는 루틴이 없어요",
  filteredEmptyBody: "선택한 상태와 검색어에 일치하는 루틴이 없어요.",
  clearFiltersButton: "필터 초기화",
  summaryTotalLabel: "전체",
  summaryActiveLabel: "실행 중",
  summaryPausedLabel: "일시정지",
  summaryFailedLabel: "실패",
  statusFilterLabel: "상태별 루틴 필터",
  statusFilters: {
    all: "전체",
    active: "활성",
    paused: "일시정지",
    failed: "실패",
  },
  searchLabel: "루틴 검색",
  searchPlaceholder: "제목, 프롬프트 또는 프로젝트로 검색",
  scheduleTypes: {
    interval: "반복 간격",
    fixed_time: "고정 시각",
    webhook: "웹훅",
  },
  lastRunStatuses: {
    never: "실행 전",
    running: "실행 중",
    succeeded: "성공",
    failed: "실패",
  },
  notificationPolicies: {
    all_runs: "모든 실행",
    failed_runs_only: "실패 시에만",
    important_updates: "중요 업데이트",
  },
  nextRunLabel: "다음 실행",
  lastRunLabel: "최근 실행",
  notificationsLabel: "알림",
  pausedText: "일시정지",
  enabledText: "활성",
  webhookTriggerText: "웹훅 요청 시 실행",
  webhookSignatureSet: "서명 검증 켜짐",
  webhookSignatureNone: "URL 토큰만 사용",
  openLastRunThreadButton: "실행 스레드 열기",
  createdByAgentPrefix: "에이전트가 만듦",
  fallbackThreadLabel: "스레드 보기",
  toggleLabel: (title) => `${title} 루틴 활성화`,
  runNowButton: "지금 실행",
  runningNowButton: "시작 중...",
  pauseButton: "일시정지",
  resumeButton: "다시 켜기",
  deleteButton: "삭제",
  deleteConfirmPrompt: (title) => `"${title}" 루틴을 삭제할까요? 예약된 실행이 영구적으로 중단돼요.`,
  confirmDeleteButton: "삭제 확인",
  deletingButton: "삭제 중...",
  cancelButton: "취소",
  createTitle: "새 루틴 만들기",
  createSubtitle: "진행 중인 작업을 방해하지 않고 호스트 스레드에서 비동기로 실행돼요.",
  titleFieldLabel: "루틴 이름",
  titleFieldPlaceholder: "아침 배포 준비 점검",
  promptFieldLabel: "프롬프트",
  promptFieldPlaceholder: "열려 있는 빌드 체크 상태를 확인하고 막힌 항목을 요약해 주세요.",
  scheduleTypeFieldLabel: "트리거 방식",
  intervalMinutesLabel: "실행 간격 (분)",
  intervalMinutesHint: "최소 1분 이상 입력해 주세요.",
  timeOfDayLabel: "실행 시각 (HH:MM)",
  timeOfDayHint: "24시간 형식으로 입력해요 (예: 09:30).",
  weekdaysLabel: "요일 선택 (선택)",
  weekdaysHint: "선택하지 않으면 매일 실행돼요.",
  webhookHeaderLabel: "서명 헤더 (선택)",
  webhookHeaderPlaceholder: "x-signature-256",
  webhookHint: "일치하는 웹훅 요청이 호스트에 도착할 때마다 실행돼요.",
  notificationPolicyFieldLabel: "알림 설정",
  saveRoutineButton: "루틴 만들기",
  savingRoutineButton: "생성 중...",
  titleRequiredError: "루틴 이름을 입력해 주세요.",
  promptRequiredError: "실행할 프롬프트를 입력해 주세요.",
  intervalInvalidError: "1분 이상의 실행 간격을 입력해 주세요.",
  timeInvalidError: "09:30 형식의 24시간 시각을 입력해 주세요.",
  genericCreateError: "루틴을 만들지 못했어요. 입력한 내용은 그대로 남아 있으니 다시 시도해 주세요.",
  genericToggleError: "루틴 상태를 바꾸지 못했어요. 다시 시도해 주세요.",
  genericRunNowError: "루틴을 시작하지 못했어요. 다시 시도해 주세요.",
  genericDeleteError: "루틴을 삭제하지 못했어요. 다시 시도해 주세요.",
  statusCreated: (title) => `"${title}" 루틴을 만들었어요.`,
  statusRunStarted: (title) => `"${title}" 실행을 시작했어요.`,
  statusDeleted: (title) => `"${title}" 루틴을 삭제했어요.`,
  cardCreatedBadge: "루틴 생성됨",
  cardScheduleLabel: "일정",
  cardOpenInSettingsButton: "설정에서 열기",
  globalTitle: "루틴",
  globalSubtitle: "새 루틴의 전역 기본값과 호스트 스케줄러 상태를 설정해요. 개별 루틴은 왼쪽 레일의 루틴 화면에서 관리해요.",
  openRoutinesButton: "루틴 열기",
  globalManagerHintTitle: "개별 루틴은 루틴 화면에서 관리해요",
  globalManagerHintBody:
    "루틴 생성, 일시정지, 즉시 실행, 삭제는 왼쪽 레일의 루틴 화면에서 처리해요. 이 설정 페이지에서는 공통 기본값만 구성해요.",
  globalDefaultsTitle: "루틴 기본 설정",
  globalDefaultsSubtitle: "이 기기에서 새 루틴을 만들 때 미리 채워지는 기본값이에요.",
  globalDefaultTriggerLabel: "기본 트리거 방식",
  globalDefaultIntervalLabel: "기본 실행 간격 (분)",
  globalDefaultTimeLabel: "기본 실행 시각 (HH:MM)",
  globalDefaultNotificationLabel: "기본 알림 정책",
  globalSaveButton: "기본값 저장",
  globalResetButton: "기본값으로 되돌리기",
  globalSavedNotice: "루틴 기본 설정을 저장했어요.",
  globalResetNotice: "루틴 기본 설정을 초기화했어요.",
  globalHostStatusTitle: "호스트 스케줄러 상태",
  globalHostStatusChecking: "연결된 호스트 기능을 확인하는 중이에요...",
  globalHostStatusAvailable: "연결된 호스트가 웹소켓 기반 루틴 관리를 지원해요.",
  globalHostStatusUnavailable:
    "연결된 호스트가 아직 웹소켓 루틴 명령을 지원하지 않아요. 에이전트 도구로 만든 예약 작업은 호스트 스케줄러가 계속 관리해요.",
  globalHostStatusDisconnected: "호스트에 연결되지 않았어요. 스케줄러 상태를 확인하려면 GOAT 호스트에 연결해 주세요.",
};

export function getRoutinesCopy(locale: WebLocale): RoutinesCopy {
  return locale === "ko" ? KO_COPY : EN_COPY;
}
