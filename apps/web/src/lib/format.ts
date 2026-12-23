import { getWebLocale, t, type WebLocale } from "../i18n/index.ts";

// Times as the boards show them: "3:41 PM" today, "Yesterday", else "Nov 26", in the UI language ("오후 3:41", "어제",
// "11월 26일" in Korean). A component passes the language it renders in, so a change of language is a change of input.
export function shortTime(iso: string | null, now: Date, locale: WebLocale = getWebLocale()): string {
  if (!iso) return "";
  const d = new Date(iso);
  const day = (x: Date) => new Date(x.getFullYear(), x.getMonth(), x.getDate()).getTime();
  const diff = Math.round((day(now) - day(d)) / 86400000);
  if (diff === 0) return clock(iso, locale);
  if (diff === 1) return t("time.yesterday", undefined, locale);
  return d.toLocaleDateString(tag(locale), { month: "short", day: "numeric" });
}
export function clock(iso: string, locale: WebLocale = getWebLocale()): string {
  return new Date(iso).toLocaleTimeString(tag(locale), { hour: "numeric", minute: "2-digit" });
}
const tag = (locale: WebLocale): string => (locale === "en" ? "en-US" : locale);
export function duration(fromIso: string, toIso: string): string {
  const s = Math.max(0, Math.round((new Date(toIso).getTime() - new Date(fromIso).getTime()) / 1000));
  if (s < 60) return `${s}s`;
  const m = Math.floor(s / 60), r = s % 60;
  if (m < 60) return r ? `${m}m ${r}s` : `${m}m`;
  const h = Math.floor(m / 60);
  return `${h}h ${m % 60}m`;
}
