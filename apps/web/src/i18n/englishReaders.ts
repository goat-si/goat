// What another language needs and English does not. The shared builders and the modules that load with the entry write
// finished English sentences; a reader takes one apart and words it from the catalog. English shows the sentence as it
// is, so the readers and their phrase tables stay out of the first frame: otherLanguages.ts brings them, and index.ts loads
// that module together with the first catalog that is not English. Until then a caller shows the English it has.
import type { ComputerUseRun } from "@goat2/client/work-log";
import type { WebLocale, WebTranslationKey } from "./index.ts";

export interface EnglishReaders {
  readonly workLabel: (label: string, locale: WebLocale) => string;
  readonly goatStep: (labels: readonly [string, string, string, string], active: boolean, locale: WebLocale) => string;
  readonly computerUseSummary: (run: Pick<ComputerUseRun, "tool" | "summary">, locale: WebLocale) => string;
  readonly computerUseTarget: (target: string, locale: WebLocale) => string;
  readonly computerUseNote: (note: string, locale: WebLocale) => string;
  readonly fixedMessage: (message: string, locale: WebLocale) => string;
  readonly deviceErrorKey: (message: string) => WebTranslationKey | undefined;
}

let registered: EnglishReaders | null = null;

export function registerEnglishReaders(readers: EnglishReaders): void {
  registered = readers;
}

export function englishReaders(): EnglishReaders | null {
  return registered;
}
