// Why a host was not restarted or stopped, in the person's language. Loaded only with the code that asks (boot budget).
import { DESKTOP_TEXT_EN, desktopText } from "../i18n/desktopText.ts";

export const HOST_REASON_IDS = ["hostReasonStopping", "hostReasonNotAttached", "hostReasonChanged", "hostReasonCancelled", "hostReasonDetached", "hostReasonStopRefused", "hostReasonRecord", "hostReasonService", "hostReasonNoOwner", "hostReasonOtherOwner", "hostReasonNoToken", "hostReasonNoGroup", "hostReasonProcess", "hostReasonLog", "hostReasonHealth", "hostReasonOlder", "hostReasonWorkUnknown"] as const;

export function localizeHostReason(reason: string): string {
  const id = HOST_REASON_IDS.find((key) => DESKTOP_TEXT_EN[key] === reason);
  return id ? desktopText(id) : reason;
}
