import { createContext, use } from "react";
import { DEFAULT_LOCALE } from "./locales";

export type SafeGTFn = (
  source: string,
  options?: Readonly<Record<string, unknown>>,
) => string;

export function fallbackTranslate(
  source: string,
  options?: Readonly<Record<string, unknown>>,
): string {
  if (!options) return source;
  return source.replace(/\{([a-zA-Z0-9_]+)\}/g, (match, key: string) => {
    const value = options[key];
    return value === undefined || value === null ? match : String(value);
  });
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
