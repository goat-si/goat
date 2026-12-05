import { desktopText, DESKTOP_TEXT_EN } from "./i18n/desktopText.ts";
// Pure state and policy helpers for desktop menu-bar residency and active-run quit confirmation.

export type ResidencyLocale = "en" | "de" | "es" | "fr" | "ja" | "ko" | "pt-BR" | "ru" | "zh";

export const FIRST_CLOSE_NOTICE_TEXT = DESKTOP_TEXT_EN.residencyNotice;
export const QUIT_KEEP_BACKGROUND_ACTION = DESKTOP_TEXT_EN.residencyKeep;
export const QUIT_CONFIRM_ACTION = DESKTOP_TEXT_EN.residencyQuit;

export function normalizeResidencyLocale(raw?: string | null): ResidencyLocale {
  const value = raw?.trim().toLowerCase().replaceAll("_", "-") ?? "";
  if (/^zh-(hant|tw|hk|mo)(?:-|$)/.test(value)) return "en";
  if (value === "pt-br" || value.startsWith("pt-")) return "pt-BR";
  const base = value.split("-")[0];
  return (["en", "de", "es", "fr", "ja", "ko", "ru", "zh"] as const).find((item) => item === base) ?? "en";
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
  /** Legacy locale hint; the active renderer catalog now controls native copy. */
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
  _locale?: ResidencyLocale | string | null,
): WindowCloseResidencyDecision {
  if (input.residencyEnabled) {

    return {
      action: "hide_to_menu_bar",
      keepHostAlive: true,
      showFirstCloseNotice: !input.firstCloseNoticeShown,
      noticeText: desktopText("residencyNotice"),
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
  /** Legacy locale hint; the active renderer catalog now controls native copy. */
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
  _locale?: ResidencyLocale | string | null,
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
      title: desktopText("residencyQuitUnknown"),
      primaryAction: desktopText("residencyKeep"),
      destructiveAction: desktopText("residencyQuit"),
    };
  }

  const normalizedCount = Math.floor(input.activeRunCount);
  if (normalizedCount === 0) {
    return { shouldPrompt: false, action: "quit" };
  }

  return {
    shouldPrompt: true,
    activeRunCount: normalizedCount,
    title: normalizedCount === 1 ? desktopText("residencyQuitOne") : desktopText("residencyQuitOther", { count: normalizedCount }),
    primaryAction: desktopText("residencyKeep"),
    destructiveAction: desktopText("residencyQuit"),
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
