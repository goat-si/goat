import { uiText, type UiTextKey } from "./uiText.ts";
import { uiDateTimeFormat } from "../uiDateTime.ts";

type TextLocale = Parameters<typeof uiDateTimeFormat>[1];

// Times as the boards show them: "3:41 PM" today, "Yesterday", else "Nov 26", in the UI language ("오후 3:41", "어제",
// "11월 26일" in Korean). A component passes the language it renders in, so a change of language is a change of input.
export function shortTime(iso: string | null, now: Date, locale?: TextLocale): string {
  if (!iso) return "";
  const d = new Date(iso);
  const day = (x: Date) => new Date(x.getFullYear(), x.getMonth(), x.getDate()).getTime();
  const diff = Math.round((day(now) - day(d)) / 86400000);
  if (diff === 0) return clock(iso, locale);
  if (diff === 1) return uiText("time.yesterday", undefined, locale);
  return uiDateTimeFormat({ month: "short", day: "numeric" }, locale).format(d);
}
export function clock(iso: string, locale?: TextLocale): string {
  return uiDateTimeFormat({ hour: "numeric", minute: "2-digit" }, locale).format(new Date(iso));
}
type DurationPart = readonly [count: number, unit: "h" | "m" | "s"];

function durationParts(fromIso: string, toIso: string): readonly DurationPart[] {
  const s = Math.max(0, Math.round((new Date(toIso).getTime() - new Date(fromIso).getTime()) / 1000));
  if (s < 60) return [[s, "s"]];
  const m = Math.floor(s / 60), r = s % 60;
  if (m < 60) return r ? [[m, "m"], [r, "s"]] : [[m, "m"]];
  return [[Math.floor(m / 60), "h"], [m % 60, "m"]];
}
export function duration(fromIso: string, toIso: string): string {
  return durationParts(fromIso, toIso).map(([count, unit]) => `${count}${unit}`).join(" ");
}

const UNIT_KEYS: Readonly<Record<DurationPart[1], UiTextKey>> = { h: "time.unit.h", m: "time.unit.m", s: "time.unit.s" };

/**
 * duration() with its units in the interface language ("4분 12초" in Korean). The caller passes its own translate function
 * (useWebT), so a component that shows the time also draws it again when the language changes.
 */
export function localDuration(fromIso: string, toIso: string, text: (key: UiTextKey, vars: { readonly count: number }) => string): string {
  return durationParts(fromIso, toIso).map(([count, unit]) => text(UNIT_KEYS[unit], { count })).join(" ");
}
