// The words of a computer-use run card in the person's language. @goat2/client's work log builds the summary, target and
// settle note in English from a fixed vocabulary and the clients share it. English shows them as they come; reading them
// back (computerUseTextReader.ts) loads with another language.
import type { ComputerUseRun } from "@goat2/client/work-log";
import { englishReaders } from "../i18n/englishReaders.ts";
import { getWebLocale, type WebLocale } from "../i18n/index.ts";

export function computerUseSummaryLabel(run: Pick<ComputerUseRun, "tool" | "summary">, locale: WebLocale = getWebLocale()): string {
  const summary = run.summary.trim();
  return locale === "en" ? summary : (englishReaders()?.computerUseSummary(run, locale) ?? summary);
}

export function computerUseTargetLabel(target: string, locale: WebLocale = getWebLocale()): string {
  return locale === "en" ? target : (englishReaders()?.computerUseTarget(target, locale) ?? target);
}

/** The note under a card whose window did not settle. The failed check in parentheses is the driver's own text. */
export function computerUseNoteLabel(note: string, locale: WebLocale = getWebLocale()): string {
  return locale === "en" ? note : (englishReaders()?.computerUseNote(note, locale) ?? note);
}
