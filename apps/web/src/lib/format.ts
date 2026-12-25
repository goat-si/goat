import { localizeDurationText } from "../durationText.ts";
import type { WebLocale } from "../i18n/index.ts";
import { uiText } from "./uiText.ts";
import { uiDateTimeFormat } from "../uiDateTime.ts";

// Times as the boards show them: "3:41 PM" today, "Yesterday", else "Nov 26", in the UI language ("오후 3:41", "어제",
// "11월 26일" in Korean).
export function shortTime(iso: string | null, now: Date): string {
  if (!iso) return "";
  const d = new Date(iso);
  const day = (x: Date) => new Date(x.getFullYear(), x.getMonth(), x.getDate()).getTime();
  const diff = Math.round((day(now) - day(d)) / 86400000);
  if (diff === 0) return clock(iso);
  if (diff === 1) return uiText("time.yesterday");
  return uiDateTimeFormat({ month: "short", day: "numeric" }).format(d);
}
export function clock(iso: string): string {
  return uiDateTimeFormat({ hour: "numeric", minute: "2-digit" }).format(new Date(iso));
}
export function duration(fromIso: string, toIso: string): string {
  const s = Math.max(0, Math.round((new Date(toIso).getTime() - new Date(fromIso).getTime()) / 1000));
  if (s < 60) return `${s}s`;
  const m = Math.floor(s / 60), r = s % 60;
  if (m < 60) return r ? `${m}m ${r}s` : `${m}m`;
  const h = Math.floor(m / 60);
  return `${h}h ${m % 60}m`;
}
/** duration() with its units in the interface language ("4분 12초" in Korean). */
export function localDuration(fromIso: string, toIso: string, locale: WebLocale): string {
  return localizeDurationText(duration(fromIso, toIso), locale);
}
