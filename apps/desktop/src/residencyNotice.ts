import { desktopText } from "./i18n/desktopText.ts";
// Pure state and policy helpers for desktop menu-bar residency (the active-run quit prompt lives in quitPrompt.ts).

export type ResidencyLocale = "en" | "de" | "es" | "fr" | "ja" | "ko" | "pt-BR" | "ru" | "zh";

export interface ResidencyNoticeState {
  readonly residencyEnabled: boolean;
  readonly firstCloseNoticeShown: boolean;
}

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
