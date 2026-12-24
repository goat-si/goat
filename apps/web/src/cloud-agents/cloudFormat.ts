// Amounts and times of a session in the person's language.
import { getWebLocale } from "../i18n/index.ts";

export const dollars = (cents: number): string =>
  new Intl.NumberFormat(getWebLocale(), { style: "currency", currency: "USD" }).format(cents / 100);

export const shortTime = (iso: string): string => {
  const at = new Date(iso);
  return Number.isNaN(at.getTime()) ? "" : at.toLocaleString(getWebLocale(), { dateStyle: "medium", timeStyle: "short" });
};
