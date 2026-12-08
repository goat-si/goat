import { createContext, use } from "react";
import { DEFAULT_LOCALE } from "./locales";

export type SafeGTFn = (
  source: string,
  options?: Readonly<Record<string, unknown>>,
) => string;

function findMatchingBrace(source: string, openIndex: number): number {
  let depth = 0;
  for (let index = openIndex; index < source.length; index += 1) {
    const ch = source[index];
    if (ch === "'") {
      if (source[index + 1] === "'") {
        index += 1;
        continue;
      }
      const closeQuote = source.indexOf("'", index + 1);
      if (closeQuote === -1) break;
      index = closeQuote;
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
  let out = "";
  let depth = 0;
  for (let index = 0; index < template.length; index += 1) {
    const ch = template.charAt(index);
    if (ch === "'") {
      if (template.charAt(index + 1) === "'") {
        out += "''";
        index += 1;
        continue;
      }
      const closeQuote = template.indexOf("'", index + 1);
      if (closeQuote === -1) {
        out += template.slice(index);
        break;
      }
      out += template.slice(index, closeQuote + 1);
      index = closeQuote;
      continue;
    }
    if (ch === "{") depth += 1;
    else if (ch === "}") depth = Math.max(0, depth - 1);
    else if (ch === "#" && depth === 0) {
      out += countText;
      continue;
    }
    out += ch;
  }
  return out;
}

export function fallbackTranslate(
  source: string,
  options?: Readonly<Record<string, unknown>>,
): string {
  if (!options) return source;
  let out = "";
  let index = 0;
  while (index < source.length) {
    const ch = source.charAt(index);
    if (ch === "'") {
      if (source.charAt(index + 1) === "'") {
        out += "'";
        index += 2;
        continue;
      }
      const next = source.charAt(index + 1);
      if (next === "{" || next === "}" || next === "#") {
        const closeQuote = source.indexOf("'", index + 1);
        if (closeQuote !== -1) {
          out += source.slice(index + 1, closeQuote);
          index = closeQuote + 1;
          continue;
        }
      }
      out += ch;
      index += 1;
      continue;
    }
    if (ch !== "{") {
      out += ch;
      index += 1;
      continue;
    }
    const closeIndex = findMatchingBrace(source, index);
    if (closeIndex === -1) {
      out += source.slice(index);
      break;
    }
    const inner = source.slice(index + 1, closeIndex);
    const simpleMatch = /^([a-zA-Z0-9_]+)$/.exec(inner);
    if (simpleMatch?.[1] !== undefined) {
      const value = options[simpleMatch[1]];
      out +=
        value === undefined || value === null ? source.slice(index, closeIndex + 1) : String(value);
      index = closeIndex + 1;
      continue;
    }
    const pluralMatch = /^([a-zA-Z0-9_]+)\s*,\s*plural\s*,([\s\S]+)$/.exec(inner);
    if (pluralMatch?.[1] !== undefined && pluralMatch[2] !== undefined) {
      const rawValue = options[pluralMatch[1]];
      const numeric = typeof rawValue === "number" ? rawValue : Number(rawValue);
      if (rawValue !== undefined && rawValue !== null && Number.isFinite(numeric)) {
        const branches = parsePluralBranches(pluralMatch[2]);
        const branch =
          branches.get(`=${numeric}`) ??
          (numeric === 1 ? branches.get("one") : undefined) ??
          branches.get("other");
        if (branch !== undefined) {
          out += fallbackTranslate(replaceIcuPound(branch, String(numeric)), options);
          index = closeIndex + 1;
          continue;
        }
      }
    }
    out += source.slice(index, closeIndex + 1);
    index = closeIndex + 1;
  }
  return out;
}

export const SafeGTContext = createContext<SafeGTFn>(fallbackTranslate);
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
