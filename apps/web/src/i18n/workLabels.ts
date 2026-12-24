// The work log's labels, which the shared builders write in finished English, in the interface language. English is the
// answer already; reading a label back into its parts and phrases (workLabelReader.ts) loads with another language.
import { englishReaders } from "./englishReaders.ts";
import { getWebLocale, type WebLocale } from "./index.ts";

export function localizeWorkLabel(label: string, locale: WebLocale = getWebLocale()): string {
  return locale === "en" || label === "" ? label : (englishReaders()?.workLabel(label, locale) ?? label);
}
