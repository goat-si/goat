// Copy for the bot home's Work Peek, task list states and rail status (owner D3/D4 2026-12-04). Kept beside the bot home
// so this lane's strings stay in its own files; en and ko as the web catalogs.
import { useWebLocale, type WebLocale } from "../i18n/index.ts";

const en = {
  tasksLoading: "Loading tasks",
  tasksOffline: "Can't reach your host. Tasks show here when it reconnects.",
  tasksOfflineSaved: "Offline · showing saved tasks",
  tasksEmptyHint: "Ask in the chat; work the bot starts shows up here.",
  peekLoading: "Loading task…",
  peekMissing: "This task is no longer available.",
  peekBack: "Back to Overview",
  peekLoadingActivity: "Loading activity…",
  peekOfflineMissing: "Can't reach your host. This task shows here when it reconnects.",
  peekOfflineActivity: "Offline · showing saved activity",
  peekLoadError: "Couldn't load this task's activity.",
  peekRetry: "Retry",
  peekGoal: "Goal",
  peekLatestStep: "Latest step",
  peekStarting: "Starting…",
  peekStop: "Stop",
  peekStopping: "Stopping…",
  peekStopNote: "Finished steps and changed files stay.",
  peekStopFailed: "Couldn't stop: {reason}",
  peekResult: "Result",
  peekActivity: "Activity",
  peekOutcomeDone: "Done",
  peekOutcomeFailed: "Failed",
  peekOutcomeStopped: "Stopped",
  peekOutcomeNeedsYou: "Needs you",
  peekFailedNext: "Open the thread to see what went wrong.",
} as const;

export type BotHomeCopy = { readonly [K in keyof typeof en]: string };

const ko: BotHomeCopy = {
  tasksLoading: "작업을 불러오는 중",
  tasksOffline: "호스트에 연결할 수 없어요. 다시 연결되면 작업이 여기에 표시돼요.",
  tasksOfflineSaved: "오프라인 · 저장된 작업을 보여주고 있어요",
  tasksEmptyHint: "채팅에서 부탁하면 봇이 시작한 작업이 여기에 표시돼요.",
  peekLoading: "작업을 불러오는 중…",
  peekMissing: "이 작업을 더 이상 찾을 수 없어요.",
  peekBack: "개요로 돌아가기",
  peekLoadingActivity: "활동 기록을 불러오는 중…",
  peekOfflineMissing: "호스트에 연결할 수 없어요. 다시 연결되면 이 작업이 여기에 표시돼요.",
  peekOfflineActivity: "오프라인 · 저장된 활동 기록을 보여주고 있어요",
  peekLoadError: "이 작업의 활동 기록을 불러오지 못했어요.",
  peekRetry: "다시 시도",
  peekGoal: "목표",
  peekLatestStep: "최근 단계",
  peekStarting: "시작하는 중…",
  peekStop: "중지",
  peekStopping: "중지하는 중…",
  peekStopNote: "끝난 단계와 바뀐 파일은 그대로 남아요.",
  peekStopFailed: "중지하지 못했어요: {reason}",
  peekResult: "결과",
  peekActivity: "활동 기록",
  peekOutcomeDone: "완료",
  peekOutcomeFailed: "실패",
  peekOutcomeStopped: "중지됨",
  peekOutcomeNeedsYou: "확인 필요",
  peekFailedNext: "무엇이 잘못됐는지 스레드를 열어 확인하세요.",
};

const COPY: Readonly<Record<WebLocale, BotHomeCopy>> = { en, ko };

export function botHomeCopy(locale: WebLocale): BotHomeCopy {
  return COPY[locale];
}

export function useBotHomeCopy(): BotHomeCopy {
  return botHomeCopy(useWebLocale());
}
