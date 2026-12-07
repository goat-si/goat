import { getWebLocale, t } from "../i18n/index.ts";

// Times as the boards show them: "3:41 PM" today, "Yesterday", else "Nov 26", in the UI language ("오후 3:41", "어제",
// "11월 26일" in Korean).
export function shortTime(iso: string | null, now: Date): string {
  if (!iso) return "";
  const d = new Date(iso);
  const day = (x: Date) => new Date(x.getFullYear(), x.getMonth(), x.getDate()).getTime();
  const diff = Math.round((day(now) - day(d)) / 86400000);
  if (diff === 0) return clock(iso);
  if (diff === 1) return t("time.yesterday");
  return d.toLocaleDateString(uiLocale(), { month: "short", day: "numeric" });
}
export function clock(iso: string): string {
  return new Date(iso).toLocaleTimeString(uiLocale(), { hour: "numeric", minute: "2-digit" });
}
function uiLocale(): string {
  const locale = getWebLocale();
  return locale === "en" ? "en-US" : locale;
}
export function duration(fromIso: string, toIso: string): string {
  const s = Math.max(0, Math.round((new Date(toIso).getTime() - new Date(fromIso).getTime()) / 1000));
  if (s < 60) return `${s}s`;
  const m = Math.floor(s / 60), r = s % 60;
  if (m < 60) return r ? `${m}m ${r}s` : `${m}m`;
  const h = Math.floor(m / 60);
  return `${h}h ${m % 60}m`;
}
