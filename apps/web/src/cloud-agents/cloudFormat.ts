// Amounts and times of a session in the person's language.
import { getWebLocale } from "../i18n/index.ts";

export const dollars = (cents: number): string =>
  new Intl.NumberFormat(getWebLocale(), { style: "currency", currency: "USD" }).format(cents / 100);

export const shortTime = (iso: string): string => {
  const at = new Date(iso);
  if (Number.isNaN(at.getTime())) return "";
  const day = at.toDateString() === new Date().toDateString() ? {} : { month: "short", day: "numeric" } as const;
  return at.toLocaleString(getWebLocale(), { ...day, hour: "numeric", minute: "2-digit" });
};
