import { desktopText, desktopPluralId, type DesktopTranslator } from "./i18n/desktopText.ts";
// An unreadable count can hide running work. Only a confirmed zero allows a silent stop.

export type QuitPrompt =
  | { readonly kind: "none" }
  | { readonly kind: "count"; readonly busyThreads: number }
  | { readonly kind: "unknown" };

export function quitPrompt(input: {
  /** False for a quit from a signal (terminal closed): nobody can answer. */
  readonly ask: boolean;
  readonly ownedLive: boolean;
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
