// A registered GOAT tool's step in another language. The tool table (@goat2/client) holds the English.
import "./groups/goatSteps.ts";
import { webT, type WebLocale, type WebTranslationKey } from "./index.ts";

/**
 * The catalog key of a tool's step, from the table's English action and detail
 * (["Read", …, "a GOAT thread"] is goatSteps.read-a-goat-thread.active / .done).
 */
export function goatToolStepKey(labels: readonly [string, string, string, string], active: boolean): WebTranslationKey {
  const slug = (labels[0] + " " + labels[3]).toLowerCase().replace(/[^a-z0-9]+/gu, "-");
  return ("goatSteps." + slug + (active ? ".active" : ".done")) as WebTranslationKey;
}

export function readGoatStep(labels: readonly [string, string, string, string], active: boolean, locale: WebLocale): string {
  return webT(goatToolStepKey(labels, active), undefined, locale);
}
