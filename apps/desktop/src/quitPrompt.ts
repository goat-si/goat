import { desktopText, desktopPluralId, type DesktopTranslator } from "./i18n/desktopText.ts";
// Whether quitting asks first (PRD /lifecycle "앱을 끌 때"), as a pure decision so it is tested on
// its own. Only a confirmed zero lets a person's quit stop an owned host without asking: when the
// count cannot be read, the work may be running, so the question is asked anyway.

export type QuitPrompt =
  | { readonly kind: "none" }
  | { readonly kind: "count"; readonly busyThreads: number }
  | { readonly kind: "unknown" };

export function quitPrompt(input: {
  /** False for a quit from a signal (terminal closed): nobody can answer. */
  readonly ask: boolean;
  /** This app started the host and it is still running. */
  readonly ownedLive: boolean;
  /** GET /lifecycle answer, null when it could not be read. */
  readonly work: { readonly busyThreads: number } | null;
}): QuitPrompt {
  if (!input.ask || !input.ownedLive) return { kind: "none" };
  if (input.work === null) return { kind: "unknown" };
  if (input.work.busyThreads === 0) return { kind: "none" };
  return { kind: "count", busyThreads: input.work.busyThreads };
}

export function quitButtons(): string[] { return [desktopText("quitKeep"), desktopText("quitStop"), desktopText("cancel")]; }

export function quitDialogText(prompt: Exclude<QuitPrompt, { kind: "none" }>, t: DesktopTranslator = desktopText): { message: string; detail: string } {
  if (prompt.kind === "count") {
    const n = prompt.busyThreads;
    return {
      message: t(desktopPluralId("quitCount", n), { count: n }),
      detail: t("quitDetail"),
    };
  }
  return {
    message: t("quitUnknown"),
    detail: t("quitUnknownDetail"),
  };
}
