// Pure state and policy helpers for desktop menu-bar residency and active-run quit confirmation.

export type ResidencyLocale = "en" | "ko";

export const FIRST_CLOSE_NOTICE_TEXT =
  "GOAT is still running in the menu bar · Change in Settings" as const;

export const QUIT_KEEP_BACKGROUND_ACTION = "Keep running in background" as const;
export const QUIT_CONFIRM_ACTION = "Quit" as const;

interface ResidencyCopy {
  readonly firstCloseNotice: string;
  readonly quitTitleOne: string;
  readonly quitTitleMany: (count: number) => string;
  readonly quitTitleUnknown: string;
  readonly primaryAction: string;
  readonly destructiveAction: string;
}

const RESIDENCY_COPY: Readonly<Record<ResidencyLocale, ResidencyCopy>> = {
  en: {
    firstCloseNotice: FIRST_CLOSE_NOTICE_TEXT,
    quitTitleOne: "1 run will stop",
    quitTitleMany: (count) => `${count} runs will stop`,
    quitTitleUnknown: "Active runs may stop",
    primaryAction: QUIT_KEEP_BACKGROUND_ACTION,
    destructiveAction: QUIT_CONFIRM_ACTION,
  },
  ko: {
    firstCloseNotice: "GOAT가 메뉴 막대에서 계속 실행 중이에요 · 설정에서 변경",
    quitTitleOne: "실행 중인 작업 1개가 중단돼요",
    quitTitleMany: (count) => `실행 중인 작업 ${count}개가 중단돼요`,
    quitTitleUnknown: "실행 중인 작업이 중단될 수 있어요",
    primaryAction: "백그라운드에서 계속 실행",
    destructiveAction: "종료",
  },
};

export function normalizeResidencyLocale(raw?: string | null): ResidencyLocale {
  if (!raw) {
    return "en";
  }
  const normalized = raw.trim().toLowerCase();
  if (normalized === "ko" || normalized.startsWith("ko-") || normalized.startsWith("ko_")) {
    return "ko";
  }
  return "en";
}

export interface ResidencyNoticeState {
  readonly residencyEnabled: boolean;
  readonly firstCloseNoticeShown: boolean;
}

export const DEFAULT_RESIDENCY_NOTICE_STATE: ResidencyNoticeState = {
  residencyEnabled: true,
  firstCloseNoticeShown: false,
};

export interface WindowCloseResidencyInput {
  /** Whether menu-bar residency on window close is enabled (ON by default). */
  readonly residencyEnabled: boolean;
  /** Whether the one-time first-close notice has already been shown. */
  readonly firstCloseNoticeShown: boolean;
  /** Whether this app owns a live local host process. */
  readonly hostOwnedLive: boolean;
  /** Optional display locale ("en" | "ko" or BCP-47 tag); defaults to "en". */
  readonly locale?: ResidencyLocale | string | null | undefined;
}

export type WindowCloseResidencyDecision =
  | {
      readonly action: "hide_to_menu_bar";
      readonly keepHostAlive: true;
      readonly showFirstCloseNotice: boolean;
      readonly noticeText: string;
    }
  | {
      readonly action: "close_window";
      readonly keepHostAlive: false;
      readonly showFirstCloseNotice: false;
      readonly noticeText: null;
    };

export function decideWindowCloseResidency(
  input: WindowCloseResidencyInput,
  locale?: ResidencyLocale | string | null,
): WindowCloseResidencyDecision {
  if (input.residencyEnabled) {
    const copy = RESIDENCY_COPY[normalizeResidencyLocale(locale ?? input.locale)];
    return {
      action: "hide_to_menu_bar",
      keepHostAlive: true,
      showFirstCloseNotice: !input.firstCloseNoticeShown,
      noticeText: copy.firstCloseNotice,
    };
  }

  return {
    action: "close_window",
    keepHostAlive: false,
    showFirstCloseNotice: false,
    noticeText: null,
  };
}

export interface ActiveRunQuitInput {
  /** Number of active runs, or null when the live count could not be read. */
  readonly activeRunCount: number | null;
  /** True only for an interactive explicit quit (such as Command+Q). */
  readonly isExplicitQuit: boolean;
  /** True when this app owns a live local host process that quitting would stop. */
  readonly hostOwnedLive: boolean;
  /** Optional display locale ("en" | "ko" or BCP-47 tag); defaults to "en". */
  readonly locale?: ResidencyLocale | string | null | undefined;
}

export type ActiveRunQuitDecision =
  | {
      readonly shouldPrompt: false;
      readonly action: "quit";
    }
  | {
      readonly shouldPrompt: true;
      readonly activeRunCount: number | null;
      readonly title: string;
      readonly primaryAction: string;
      readonly destructiveAction: string;
    };

export function decideActiveRunQuitPrompt(
  input: ActiveRunQuitInput,
  locale?: ResidencyLocale | string | null,
): ActiveRunQuitDecision {
  if (!input.isExplicitQuit || !input.hostOwnedLive) {
    return { shouldPrompt: false, action: "quit" };
  }

  if (input.activeRunCount === 0) {
    return { shouldPrompt: false, action: "quit" };
  }

  const copy = RESIDENCY_COPY[normalizeResidencyLocale(locale ?? input.locale)];

  if (
    input.activeRunCount === null ||
    !Number.isFinite(input.activeRunCount) ||
    input.activeRunCount < 0
  ) {
    return {
      shouldPrompt: true,
      activeRunCount: null,
      title: copy.quitTitleUnknown,
      primaryAction: copy.primaryAction,
      destructiveAction: copy.destructiveAction,
    };
  }

  const normalizedCount = Math.floor(input.activeRunCount);
  if (normalizedCount === 0) {
    return { shouldPrompt: false, action: "quit" };
  }

  return {
    shouldPrompt: true,
    activeRunCount: normalizedCount,
    title: normalizedCount === 1 ? copy.quitTitleOne : copy.quitTitleMany(normalizedCount),
    primaryAction: copy.primaryAction,
    destructiveAction: copy.destructiveAction,
  };
}

export function markFirstCloseNoticeShown(
  state: ResidencyNoticeState,
): ResidencyNoticeState {
  if (state.firstCloseNoticeShown) {
    return state;
  }
  return {
    ...state,
    firstCloseNoticeShown: true,
  };
}

export function setResidencyEnabled(
  state: ResidencyNoticeState,
  residencyEnabled: boolean,
): ResidencyNoticeState {
  if (state.residencyEnabled === residencyEnabled) {
    return state;
  }
  return {
    ...state,
    residencyEnabled,
  };
}

export type QuitChoice = "keep_running_in_background" | "quit" | "cancel";

export type QuitChoiceResolution =
  | {
      readonly action: "hide_to_menu_bar";
      readonly stopHost: false;
      readonly quitApp: false;
    }
  | {
      readonly action: "quit_and_stop";
      readonly stopHost: true;
      readonly quitApp: true;
    }
  | {
      readonly action: "stay_open";
      readonly stopHost: false;
      readonly quitApp: false;
    };

export function resolveQuitChoice(choice: QuitChoice): QuitChoiceResolution {
  if (choice === "keep_running_in_background") {
    return {
      action: "hide_to_menu_bar",
      stopHost: false,
      quitApp: false,
    };
  }
  if (choice === "quit") {
    return {
      action: "quit_and_stop",
      stopHost: true,
      quitApp: true,
    };
  }
  return {
    action: "stay_open",
    stopHost: false,
    quitApp: false,
  };
}
