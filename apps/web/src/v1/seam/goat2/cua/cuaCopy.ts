// Bilingual EN/KO copy catalog for GOAT 2 Computer Use surfaces.
// Plain, verb-first product microcopy with zero em-dashes and max one middot per metadata line.
import { normalizeWebLocale, type WebLocale } from "../../../../i18n/index.ts";

export type CuaLocale = WebLocale;

export type ComputerUseSessionStatus =
  | "agent_controlling"
  | "user_controlling"
  | "waiting_for_you"
  | "private_paused"
  | "screen_locked"
  | "permission_needed"
  | "stopped";

export type ComputerUseApprovalCategory =
  | "app"
  | "site"
  | "sensitive_action"
  | "bring_to_front";

export type ComputerUseReceiptDecision =
  | "allowed_once"
  | "always_allowed"
  | "denied"
  | "cancelled";

export interface CuaCopyCatalog {
  readonly locale: CuaLocale;
  readonly statusPills: {
    readonly labels: Readonly<Record<ComputerUseSessionStatus, string>>;
    readonly escToStop: string;
    readonly returnToBot: (botName: string) => string;
    readonly humanPausedPrefix: string;
    readonly resume: string;
    readonly openSettings: string;
    readonly stopControlAria: string;
  };
  readonly escStop: {
    readonly headline: string;
    readonly detail: string;
    readonly resume: string;
    readonly resuming: string;
    readonly dismiss: string;
    readonly historyLine: (target?: string | null) => string;
  };
  readonly approvalDock: {
    readonly headline: (input: {
      readonly category: ComputerUseApprovalCategory;
      readonly botName: string;
      readonly target: string;
      readonly actionLabel?: string | null;
    }) => string;
    readonly screenSubcopy: string;
    readonly bringToFrontSubcopy: string;
    readonly sensitiveSubcopy: string;
    readonly allowOnce: string;
    readonly alwaysAllow: string;
    readonly deny: string;
    readonly requestedBy: (botName: string) => string;
    readonly morePending: (extraCount: number) => string;
    readonly receiptLine: (input: {
      readonly decision: ComputerUseReceiptDecision;
      readonly botName: string;
      readonly target: string;
    }) => string;
  };
  readonly permissionDock: {
    readonly headline: string;
    readonly summary: (missingPermissions?: string | null) => string;
    readonly openSettings: string;
    readonly notNow: string;
    readonly helperUnreachableHeadline: string;
    readonly helperUnreachableSummary: string;
    readonly checkAgain: string;
  };
  readonly resumeDock: {
    readonly headline: string;
    readonly summary: string;
    readonly resume: string;
    readonly keepPaused: string;
  };
  readonly cursorSettings: {
    readonly sectionTitle: string;
    readonly sectionSubtitle: string;
    readonly showAgentCursorLabel: string;
    readonly showAgentCursorDescription: string;
    readonly nameLabelTitle: string;
    readonly nameLabelDescription: string;
    readonly nameLabelMinimal: string;
    readonly nameLabelAlways: string;
    readonly windowBorderTitle: string;
    readonly windowBorderDescription: string;
    readonly reduceMotionTitle: string;
    readonly reduceMotionDescription: string;
    readonly reduceMotionOsOn: string;
    readonly reduceMotionOsOff: string;
    readonly saving: string;
    readonly loading: string;
    readonly hostOffline: string;
    readonly offlineHint: string;
    readonly loadingHint: string;
    readonly saveErrorFallback: string;
  };
}

const EN_COPY: CuaCopyCatalog = {
  locale: "en",
  statusPills: {
    labels: {
      agent_controlling: "Agent controlling",
      user_controlling: "You're controlling",
      waiting_for_you: "Waiting for you",
      private_paused: "Private (paused)",
      screen_locked: "Screen locked",
      permission_needed: "Permission needed",
      stopped: "Stopped",
    },
    escToStop: "Esc to stop",
    returnToBot: (botName) => `Return to ${botName}`,
    humanPausedPrefix: "Paused, you used the screen",
    resume: "Resume",
    openSettings: "Open settings",
    stopControlAria: "Stop computer use",
  },
  escStop: {
    headline: "Stopped computer use (Esc)",
    detail: "All agent screen automation on this computer has stopped.",
    resume: "Resume",
    resuming: "Resuming…",
    dismiss: "Dismiss",
    historyLine: (target) =>
      target && target.trim().length > 0
        ? `Stopped computer use (Esc) · ${target.trim()}`
        : "Stopped computer use (Esc)",
  },
  approvalDock: {
    headline: ({ category, botName, target, actionLabel }) => {
      switch (category) {
        case "app":
          return `Allow ${botName} to use ${target} on your computer?`;
        case "site":
          return `Allow ${botName} to use ${target} in your browser?`;
        case "sensitive_action":
          return actionLabel && actionLabel.trim().length > 0
            ? `Allow ${botName} to ${actionLabel.trim()} in ${target}?`
            : `Allow ${botName} to perform a sensitive action in ${target}?`;
        case "bring_to_front":
          return `Allow ${botName} to bring ${target} to the front?`;
      }
    },
    screenSubcopy: "Runs in the background · won't take your cursor",
    bringToFrontSubcopy: "Brings the window forward so the agent can continue",
    sensitiveSubcopy: "Confirm before sending, purchasing, or deleting",
    allowOnce: "Allow once",
    alwaysAllow: "Always allow",
    deny: "Deny",
    requestedBy: (botName) => `Requested by ${botName}`,
    morePending: (extraCount) => `+${extraCount} more`,
    receiptLine: ({ decision, botName, target }) => {
      switch (decision) {
        case "allowed_once":
          return `Allowed ${target} once · ${botName}`;
        case "always_allowed":
          return `Always allowed ${target} · ${botName}`;
        case "denied":
          return `Denied ${target} · ${botName}`;
        case "cancelled":
          return `Dismissed ${target} request · ${botName}`;
      }
    },
  },
  permissionDock: {
    headline: "Permission needed",
    summary: (missingPermissions) =>
      missingPermissions && missingPermissions.trim().length > 0
        ? `Grant ${missingPermissions.trim()} to continue computer use.`
        : "Grant macOS Accessibility and Screen Recording to continue.",
    openSettings: "Open settings",
    notNow: "Not now",
    helperUnreachableHeadline: "Helper did not answer",
    helperUnreachableSummary:
      "The computer use helper did not respond. Existing macOS permissions do not need to be re-granted.",
    checkAgain: "Check again",
  },
  resumeDock: {
    headline: "Paused, you used the screen",
    summary: "Computer use paused when you used the mouse or keyboard.",
    resume: "Resume",
    keepPaused: "Keep paused",
  },
  cursorSettings: {
    sectionTitle: "Cursor",
    sectionSubtitle:
      "Control how the agent cursor and active window frame appear during computer use.",
    showAgentCursorLabel: "Show agent cursor",
    showAgentCursorDescription:
      "Display the agent pointer overlay while it observes or interacts with surfaces.",
    nameLabelTitle: "Name label",
    nameLabelDescription:
      "Minimal shows the bot name only when two or more bots are active or waiting for you.",
    nameLabelMinimal: "Minimal",
    nameLabelAlways: "Always",
    windowBorderTitle: "Window border",
    windowBorderDescription:
      "Outline the window the agent is working in with a subtle neutral frame.",
    reduceMotionTitle: "Reduce motion",
    reduceMotionDescription:
      "Follows your operating system Reduce Motion preference to disable ripples and breathing.",
    reduceMotionOsOn: "Following OS (On)",
    reduceMotionOsOff: "Following OS (Off)",
    saving: "Saving…",
    loading: "Loading…",
    hostOffline: "Host offline",
    offlineHint: "Connect to the GOAT host to change cursor settings.",
    loadingHint: "Waiting for host settings before changing cursor options.",
    saveErrorFallback: "Could not save cursor setting.",
  },
};

const KO_COPY: CuaCopyCatalog = {
  locale: "ko",
  statusPills: {
    labels: {
      agent_controlling: "에이전트 제어 중",
      user_controlling: "직접 제어 중",
      waiting_for_you: "사용자 대기 중",
      private_paused: "비공개 (일시 정지)",
      screen_locked: "화면 잠김",
      permission_needed: "권한 필요",
      stopped: "중지됨",
    },
    escToStop: "Esc로 중지",
    returnToBot: (botName) => `${botName}에게 돌려주기`,
    humanPausedPrefix: "화면을 사용해 일시 정지됨",
    resume: "재개",
    openSettings: "설정 열기",
    stopControlAria: "컴퓨터 사용 중지",
  },
  escStop: {
    headline: "컴퓨터 사용을 중지했습니다 (Esc)",
    detail: "이 컴퓨터의 모든 에이전트 화면 자동화가 중지되었습니다.",
    resume: "재개",
    resuming: "재개 중…",
    dismiss: "닫기",
    historyLine: (target) =>
      target && target.trim().length > 0
        ? `컴퓨터 사용 중지 (Esc) · ${target.trim()}`
        : "컴퓨터 사용 중지 (Esc)",
  },
  approvalDock: {
    headline: ({ category, botName, target, actionLabel }) => {
      switch (category) {
        case "app":
          return `${botName}에게 이 컴퓨터의 ${target} 사용을 허용할까요?`;
        case "site":
          return `${botName}에게 브라우저의 ${target} 사용을 허용할까요?`;
        case "sensitive_action":
          return actionLabel && actionLabel.trim().length > 0
            ? `${botName}에게 ${target}에서 ${actionLabel.trim()} 작업을 허용할까요?`
            : `${botName}에게 ${target}의 민감한 작업을 허용할까요?`;
        case "bring_to_front":
          return `${botName}에게 ${target} 창을 앞으로 가져오도록 허용할까요?`;
      }
    },
    screenSubcopy: "백그라운드에서 실행 · 내 커서를 빼앗지 않음",
    bringToFrontSubcopy: "작업을 이어가기 위해 창을 앞으로 가져옴",
    sensitiveSubcopy: "전송, 결제, 삭제 전 확인 필요",
    allowOnce: "한 번 허용",
    alwaysAllow: "항상 허용",
    deny: "거부",
    requestedBy: (botName) => `요청: ${botName}`,
    morePending: (extraCount) => `외 ${extraCount}건`,
    receiptLine: ({ decision, botName, target }) => {
      switch (decision) {
        case "allowed_once":
          return `${target} 한 번 허용 · ${botName}`;
        case "always_allowed":
          return `${target} 항상 허용 · ${botName}`;
        case "denied":
          return `${target} 거부됨 · ${botName}`;
        case "cancelled":
          return `${target} 요청 닫음 · ${botName}`;
      }
    },
  },
  permissionDock: {
    headline: "권한 필요",
    summary: (missingPermissions) =>
      missingPermissions && missingPermissions.trim().length > 0
        ? `컴퓨터 사용을 계속하려면 ${missingPermissions.trim()} 권한이 필요합니다.`
        : "계속하려면 macOS 손쉬운 사용 및 화면 기록 권한이 필요합니다.",
    openSettings: "설정 열기",
    notNow: "나중에",
    helperUnreachableHeadline: "도우미 응답 없음",
    helperUnreachableSummary:
      "컴퓨터 사용 도우미가 응답하지 않았습니다. 기존 macOS 권한을 다시 허용할 필요는 없습니다.",
    checkAgain: "다시 확인",
  },
  resumeDock: {
    headline: "화면을 사용해 일시 정지됨",
    summary: "마우스나 키보드를 사용해 컴퓨터 사용이 일시 정지되었습니다.",
    resume: "재개",
    keepPaused: "일시 정지 유지",
  },
  cursorSettings: {
    sectionTitle: "커서",
    sectionSubtitle:
      "컴퓨터 사용 중 에이전트 커서와 활성 창 테두리 표시 방식을 설정합니다.",
    showAgentCursorLabel: "에이전트 커서 표시",
    showAgentCursorDescription:
      "에이전트가 화면을 확인하거나 조작할 때 포인터 오버레이를 표시합니다.",
    nameLabelTitle: "이름 라벨",
    nameLabelDescription:
      "최소 모드는 2개 이상의 봇이 실행 중이거나 대기 중일 때만 이름을 표시합니다.",
    nameLabelMinimal: "최소",
    nameLabelAlways: "항상",
    windowBorderTitle: "창 테두리",
    windowBorderDescription:
      "에이전트가 작업 중인 창에 은은한 중립 테두리를 표시합니다.",
    reduceMotionTitle: "동작 줄이기",
    reduceMotionDescription:
      "운영체제의 동작 줄이기 설정을 따라 클릭 파문과 호흡 효과를 끕니다.",
    reduceMotionOsOn: "OS 설정 따름 (켜짐)",
    reduceMotionOsOff: "OS 설정 따름 (꺼짐)",
    saving: "저장 중…",
    loading: "불러오는 중…",
    hostOffline: "호스트 오프라인",
    offlineHint: "커서 설정을 변경하려면 GOAT 호스트에 연결하세요.",
    loadingHint: "호스트 설정을 불러오는 중입니다.",
    saveErrorFallback: "커서 설정을 저장하지 못했습니다.",
  },
};

// The other 7 languages still show English here; goat2_p6_i18n_web cycle 2 moves this copy into the web catalogs.
export const CUA_COPY: Readonly<Partial<Record<CuaLocale, CuaCopyCatalog>>> = {
  en: EN_COPY,
  ko: KO_COPY,
};

function normalizeLocaleTag(raw: string | null | undefined): CuaLocale | null {
  if (typeof raw !== "string") return null;
  const locale = normalizeWebLocale(raw);
  // normalizeWebLocale falls back to English; only a tag that names English counts as English here.
  if (locale === "en" && !/^en(?:$|[-_])/i.test(raw.trim())) return null;
  return locale;
}

export function resolveCuaLocale(explicit?: CuaLocale | string | null): CuaLocale {
  const direct = normalizeLocaleTag(explicit);
  if (direct) return direct;
  if (typeof document !== "undefined") {
    const docLang = normalizeLocaleTag(document.documentElement?.lang);
    if (docLang) return docLang;
  }
  if (typeof navigator !== "undefined") {
    const navLang = normalizeLocaleTag(navigator.language);
    if (navLang) return navLang;
  }
  return "en";
}

export function getCuaCopy(locale?: CuaLocale | string | null): CuaCopyCatalog {
  return CUA_COPY[resolveCuaLocale(locale)] ?? EN_COPY;
}
