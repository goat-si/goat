import { createContext, use } from "react";
import { DEFAULT_LOCALE } from "./locales";

export type SafeGTFn = (
  source: string,
  options?: Readonly<Record<string, unknown>>,
) => string;

/**
 * English cardinal plural category (CLDR: "one" for integer 1, else "other"). Hermes on iOS has no
 * Intl.PluralRules, and constructing it at import time stopped the whole bundle before React mounted.
 */
function englishPluralCategory(value: number): "one" | "other" {
  // Intl.PluralRules first rounds the shortest decimal to 3 fraction digits (half away from zero),
  // so exactly the values in [0.9995, 1.0005) become 1.
  const magnitude = Math.abs(value);
  return magnitude >= 0.9995 && magnitude < 1.0005 ? "one" : "other";
}

function isIcuSyntaxChar(ch: string): boolean {
  return ch === "{" || ch === "}" || ch === "#";
}

function findMatchingBrace(source: string, openIndex: number): number {
  let depth = 0;
  for (let index = openIndex; index < source.length; index += 1) {
    const ch = source.charAt(index);
    if (ch === "'") {
      const next = source.charAt(index + 1);
      if (next === "'") {
        index += 1;
        continue;
      }
      if (isIcuSyntaxChar(next)) {
        const closeQuote = source.indexOf("'", index + 1);
        if (closeQuote === -1) break;
        index = closeQuote;
        continue;
      }
      continue;
    }
    if (ch === "{") depth += 1;
    else if (ch === "}") {
      depth -= 1;
      if (depth === 0) return index;
    }
  }
  return -1;
}

function parsePluralBranches(body: string): Map<string, string> {
  const branches = new Map<string, string>();
  let index = 0;
  while (index < body.length) {
    while (index < body.length && /\s/.test(body.charAt(index))) index += 1;
    if (index >= body.length) break;
    const keyStart = index;
    while (index < body.length && !/[\s{]/.test(body.charAt(index))) index += 1;
    const selector = body.slice(keyStart, index);
    while (index < body.length && /\s/.test(body.charAt(index))) index += 1;
    if (body.charAt(index) !== "{") break;
    const closeIndex = findMatchingBrace(body, index);
    if (closeIndex === -1) break;
    branches.set(selector, body.slice(index + 1, closeIndex));
    index = closeIndex + 1;
  }
  return branches;
}

function replaceIcuPound(template: string, countText: string): string {
  const out: string[] = [];
  let depth = 0;
  for (let index = 0; index < template.length; index += 1) {
    const ch = template.charAt(index);
    if (ch === "'") {
      const next = template.charAt(index + 1);
      if (next === "'") {
        out.push("''");
        index += 1;
        continue;
      }
      if (isIcuSyntaxChar(next)) {
        const closeQuote = template.indexOf("'", index + 1);
        if (closeQuote === -1) {
          out.push(template.slice(index));
          break;
        }
        out.push(template.slice(index, closeQuote + 1));
        index = closeQuote;
        continue;
      }
      out.push(ch);
      continue;
    }
    if (ch === "{") depth += 1;
    else if (ch === "}") depth = Math.max(0, depth - 1);
    else if (ch === "#" && depth === 0) {
      out.push(countText);
      continue;
    }
    out.push(ch);
  }
  return out.join("");
}

function parsePluralCount(rawValue: unknown): number | null {
  if (typeof rawValue === "number") {
    return Number.isFinite(rawValue) ? rawValue : null;
  }
  if (typeof rawValue === "string" && rawValue.trim() !== "") {
    const numeric = Number(rawValue);
    return Number.isFinite(numeric) ? numeric : null;
  }
  return null;
}

export function fallbackTranslate(
  source: string,
  options?: Readonly<Record<string, unknown>>,
): string {
  if (!options) return source;
  const out: string[] = [];
  let index = 0;
  while (index < source.length) {
    const ch = source.charAt(index);
    if (ch === "'") {
      const next = source.charAt(index + 1);
      if (next === "'") {
        out.push("'");
        index += 2;
        continue;
      }
      if (isIcuSyntaxChar(next)) {
        const closeQuote = source.indexOf("'", index + 1);
        if (closeQuote !== -1) {
          out.push(source.slice(index + 1, closeQuote));
          index = closeQuote + 1;
          continue;
        }
      }
      out.push(ch);
      index += 1;
      continue;
    }
    if (ch !== "{") {
      out.push(ch);
      index += 1;
      continue;
    }
    const closeIndex = findMatchingBrace(source, index);
    if (closeIndex === -1) {
      out.push(source.slice(index));
      break;
    }
    const inner = source.slice(index + 1, closeIndex);
    const simpleMatch = /^([a-zA-Z0-9_]+)$/.exec(inner);
    if (simpleMatch?.[1] !== undefined) {
      const value = options[simpleMatch[1]];
      out.push(
        value === undefined || value === null ? source.slice(index, closeIndex + 1) : String(value),
      );
      index = closeIndex + 1;
      continue;
    }
    const pluralMatch = /^([a-zA-Z0-9_]+)\s*,\s*plural\s*,([\s\S]+)$/.exec(inner);
    if (pluralMatch?.[1] !== undefined && pluralMatch[2] !== undefined) {
      const numeric = parsePluralCount(options[pluralMatch[1]]);
      if (numeric !== null) {
        const branches = parsePluralBranches(pluralMatch[2]);
        const category = englishPluralCategory(numeric);
        const branch =
          branches.get(`=${numeric}`) ?? branches.get(category) ?? branches.get("other");
        if (branch !== undefined) {
          out.push(fallbackTranslate(replaceIcuPound(branch, String(numeric)), options));
          index = closeIndex + 1;
          continue;
        }
      }
    }
    out.push(source.slice(index, closeIndex + 1));
    index = closeIndex + 1;
  }
  return out.join("");
}

export const SafeGTContext = createContext<SafeGTFn>(fallbackTranslate);

/** A plural, selectordinal or select argument still in ICU form after GT formatted a message. */
const UNFORMATTED_ICU_ARGUMENT = /\{\s*[a-zA-Z0-9_]+\s*,\s*(?:plural|selectordinal|select)\s*,/;

/**
 * GT formats plurals with Intl.PluralRules, which Hermes on iOS lacks: gt-i18n then catches the error and returns the
 * (translated) template unformatted, so "{count, plural, ...}" reached the screen in Release builds. Whatever GT left
 * in ICU form is formatted here with the English plural rules of fallbackTranslate.
 */
export function finishTranslation(
  translated: string,
  options?: Readonly<Record<string, unknown>>,
): string {
  return options !== undefined && UNFORMATTED_ICU_ARGUMENT.test(translated)
    ? fallbackTranslate(translated, options)
    : translated;
}
export const FormattingLocaleContext = createContext(DEFAULT_LOCALE);

/**
 * Reads the live GT translator provided by I18nProvider when mounted, and falls
 * back to English interpolation in isolated tests rendered without I18nProvider
 * (without importing gt-react-native's TurboModuleRegistry at module load).
 */
export function useSafeGT(): SafeGTFn {
  return use(SafeGTContext);
}

/**
 * Reads the active formatting locale provided by I18nProvider without pulling
 * gt-react-native or preference storage into isolated tests.
 */
export function useFormattingLocale(): string {
  return use(FormattingLocaleContext);
}
