import { createContext, use } from "react";

export type SafeGTFn = (
  source: string,
  options?: Readonly<Record<string, unknown>>,
) => string;

function fallbackTranslate(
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

/**
 * Reads the live GT translator provided by I18nProvider when mounted, and falls
 * back to English interpolation in isolated tests rendered without I18nProvider
 * (without importing gt-react-native's TurboModuleRegistry at module load).
 */
export function useSafeGT(): SafeGTFn {
  return use(SafeGTContext);
}
