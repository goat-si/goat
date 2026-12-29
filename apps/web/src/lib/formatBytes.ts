import { uiTextLocale } from "./uiText.ts";

export type ByteUnit = "B" | "KB" | "MB" | "GB" | "TB";
export type ScaledByteUnit = Exclude<ByteUnit, "B">;

export interface FormatBytesOptions {
  /** Locale for the decimal separator; defaults to the active UI locale. */
  readonly locale?: string;
  /** Highest unit to scale up to; defaults to `"TB"`. */
  readonly maxUnit?: ScaledByteUnit;
  /** Fractional digit count for a scaled value and unit; defaults to 3 significant digits. */
  readonly scaledDigits?: (scaled: number, unit: ScaledByteUnit) => number;
  /** Optional unit label formatter (e.g. translated snapshot unit strings). */
  readonly formatUnit?: (unit: ByteUnit, value: string) => string;
}

const SCALED_UNITS: readonly ScaledByteUnit[] = ["KB", "MB", "GB", "TB"];

function defaultScaledDigits(value: number): number {
  if (Number(value.toFixed(2)) < 10) return 2;
  if (Number(value.toFixed(1)) < 100) return 1;
  return 0;
}

function formatScaled(
  value: number,
  unit: ScaledByteUnit,
  scaledDigits?: (scaled: number, unit: ScaledByteUnit) => number,
): string {
  const digits = scaledDigits ? scaledDigits(value, unit) : defaultScaledDigits(value);
  return value.toFixed(digits);
}

/** "18.6" with the decimal sign of `locale` ("18,6" in German). */
function localDecimal(text: string, locale: string): string {
  const digits = text.split(".")[1]?.length ?? 0;
  if (digits === 0) return text;
  return new Intl.NumberFormat(locale, {
    minimumFractionDigits: digits,
    maximumFractionDigits: digits,
    useGrouping: false,
  }).format(Number(text));
}

export function formatBytes(value: number, options?: FormatBytesOptions): string {
  if (!Number.isFinite(value) || value < 0) return "";
  const formatUnit = options?.formatUnit ?? ((unit: ByteUnit, formatted: string) => `${formatted} ${unit}`);
  if (Math.round(value) < 1_024) return formatUnit("B", String(Math.round(value)));
  const locale = options?.locale ?? uiTextLocale();
  const maxUnitIndex = options?.maxUnit ? SCALED_UNITS.indexOf(options.maxUnit) : SCALED_UNITS.length - 1;
  let next = value / 1_024;
  let unitIndex = 0;
  // Pick the unit after rounding, so 1023.6 KB reads "1.00 MB", not "1024 KB".
  while (
    unitIndex < maxUnitIndex &&
    Number(formatScaled(next, SCALED_UNITS[unitIndex]!, options?.scaledDigits)) >= 1_024
  ) {
    next /= 1_024;
    unitIndex += 1;
  }
  const unit = SCALED_UNITS[unitIndex]!;
  return formatUnit(unit, localDecimal(formatScaled(next, unit, options?.scaledDigits), locale));
}
