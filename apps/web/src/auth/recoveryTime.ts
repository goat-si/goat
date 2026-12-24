// Times on the account recovery screens: how long a denial lasts, and when something happened.
import { useSyncExternalStore } from "react";
import type { WebTranslationKey, WebTranslationVars } from "../i18n/index.ts";
import { secondTick } from "../lib/clock.ts";

type Translate = (key: WebTranslationKey, vars?: WebTranslationVars) => string;

/** "14m 58s" for a running countdown; without seconds, the minutes are rounded up. */
export function formatRemaining(tr: Translate, remainingMs: number, withSeconds: boolean): string {
  const seconds = Math.max(0, Math.ceil(remainingMs / 1000));
  if (withSeconds && seconds < 3600) {
    return tr("authGate.recovery.durMS", { minutes: Math.floor(seconds / 60), seconds: seconds % 60 });
  }
  const minutes = Math.ceil(seconds / 60);
  const hours = Math.floor(minutes / 60);
  if (hours === 0) return tr("authGate.recovery.durM", { minutes });
  return minutes % 60 === 0
    ? tr("authGate.recovery.durH", { hours })
    : tr("authGate.recovery.durHM", { hours, minutes: minutes % 60 });
}

/** The current second. The account store's own clock stands still while no sign-in is pending. */
export function useSecond(): number {
  return useSyncExternalStore(secondTick.subscribe, secondTick.getSnapshot, secondTick.getSnapshot);
}

export function formatMoment(ms: number, locale: string): string {
  return new Intl.DateTimeFormat(locale, { dateStyle: "medium", timeStyle: "short" }).format(ms);
}
