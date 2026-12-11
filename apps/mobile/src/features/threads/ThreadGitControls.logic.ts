import type { SafeGTFn } from "../../i18n/safeGT";

function splitsSurrogatePair(text: string, offset: number): boolean {
  const before = text.charCodeAt(offset - 1);
  const after = text.charCodeAt(offset);
  return before >= 0xd800 && before <= 0xdbff && after >= 0xdc00 && after <= 0xdfff;
}

function truncateMiddle(value: string, maxLength: number): string {
  if (value.length <= maxLength) {
    return value;
  }

  const headLength = Math.ceil((maxLength - 1) / 2);
  const tailStart = value.length - Math.floor((maxLength - 1) / 2);
  const headEnd = splitsSurrogatePair(value, headLength) ? headLength - 1 : headLength;
  const tailFrom = splitsSurrogatePair(value, tailStart) ? tailStart + 1 : tailStart;
  return `${value.slice(0, headEnd)}…${value.slice(tailFrom)}`;
}

export function compactMenuBranchLabel(branch: string): string {
  return truncateMiddle(branch, 24);
}

/**
 * Phones (iPhone, Android phones and foldables) give the thread header's [>_] one tap to the thread's terminal screen;
 * an iPad keeps its Terminal menu beside the chat.
 */
export function usesOneTapTerminalButton(platform: { readonly OS: string; readonly isPad?: boolean }): boolean {
  return platform.OS === "android" || (platform.OS === "ios" && platform.isPad !== true);
}

export interface TerminalButton {
  /** The thread's terminals still running or starting. */
  readonly liveCount: number;
  readonly onPress: () => void;
}

/** Filled glyph (selected on Android) while a terminal runs: one monochrome state, no extra chrome. */
export function terminalButtonActive(button: TerminalButton): boolean {
  return button.liveCount > 0;
}

export function terminalButtonLabel(button: TerminalButton, gt: SafeGTFn): string {
  return button.liveCount > 0
    ? gt("Open terminal ({count} running)", { count: button.liveCount })
    : gt("Open terminal");
}
