// Pure state and policy helpers for desktop menu-bar residency and active-run quit confirmation.

export const FIRST_CLOSE_NOTICE_TEXT =
  "GOAT is still running in the menu bar · Change in Settings" as const;

export const QUIT_KEEP_BACKGROUND_ACTION = "Keep running in background" as const;
export const QUIT_CONFIRM_ACTION = "Quit" as const;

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
}

export type WindowCloseResidencyDecision =
  | {
      readonly action: "hide_to_menu_bar";
      readonly keepHostAlive: true;
      readonly showFirstCloseNotice: boolean;
      readonly noticeText: typeof FIRST_CLOSE_NOTICE_TEXT;
    }
  | {
      readonly action: "close_window";
      readonly keepHostAlive: false;
      readonly showFirstCloseNotice: false;
      readonly noticeText: null;
    };

export function decideWindowCloseResidency(
  input: WindowCloseResidencyInput,
): WindowCloseResidencyDecision {
  if (input.residencyEnabled) {
    return {
      action: "hide_to_menu_bar",
      keepHostAlive: true,
      showFirstCloseNotice: !input.firstCloseNoticeShown,
      noticeText: FIRST_CLOSE_NOTICE_TEXT,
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
      readonly primaryAction: typeof QUIT_KEEP_BACKGROUND_ACTION;
      readonly destructiveAction: typeof QUIT_CONFIRM_ACTION;
    };

export function decideActiveRunQuitPrompt(
  input: ActiveRunQuitInput,
): ActiveRunQuitDecision {
  if (!input.isExplicitQuit || !input.hostOwnedLive) {
    return { shouldPrompt: false, action: "quit" };
  }

  if (input.activeRunCount === 0) {
    return { shouldPrompt: false, action: "quit" };
  }

  if (
    input.activeRunCount === null ||
    !Number.isFinite(input.activeRunCount) ||
    input.activeRunCount < 0
  ) {
    return {
      shouldPrompt: true,
      activeRunCount: null,
      title: "Active runs may stop",
      primaryAction: QUIT_KEEP_BACKGROUND_ACTION,
      destructiveAction: QUIT_CONFIRM_ACTION,
    };
  }

  const normalizedCount = Math.floor(input.activeRunCount);
  if (normalizedCount === 0) {
    return { shouldPrompt: false, action: "quit" };
  }

  return {
    shouldPrompt: true,
    activeRunCount: normalizedCount,
    title: `${normalizedCount} ${normalizedCount === 1 ? "run" : "runs"} will stop`,
    primaryAction: QUIT_KEEP_BACKGROUND_ACTION,
    destructiveAction: QUIT_CONFIRM_ACTION,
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
