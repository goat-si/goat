// @effect-diagnostics nodeBuiltinImport:off - reads the committed Korean catalog.
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { hashSource } from "generaltranslation/id";

import { fallbackTranslate, type SafeGTFn } from "../../i18n/safeGT";

const catalog: Readonly<Record<string, string>> = JSON.parse(
  NodeFS.readFileSync(NodePath.resolve(__dirname, "../../i18n/translations/ko.json"), "utf8"),
);

/**
 * The committed Korean catalog as a translator, keyed by GT's hash as the app does. A source with
 * no Korean entry throws, so a test cannot pass on an English fallback.
 */
export const koreanGt: SafeGTFn = (source, options) => {
  const context = typeof options?.$context === "string" ? options.$context : undefined;
  const key = hashSource({
    source,
    ...(context === undefined ? {} : { context }),
    dataFormat: "ICU",
  });
  const template = catalog[key];
  if (template === undefined) throw new Error(`ko.json has no entry for "${source}"`);
  return fallbackTranslate(template, options);
};

/** Latin letters left in a line that should be Korean; names and identifiers are stripped first. */
export function latinWords(line: string, allowed: ReadonlyArray<string> = []): ReadonlyArray<string> {
  const stripped = allowed.reduce((text, word) => text.split(word).join(""), line);
  return stripped.match(/[A-Za-z]{2,}/g) ?? [];
}
