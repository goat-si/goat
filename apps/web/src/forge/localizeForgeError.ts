import { localizeHostError } from "../i18n/hostErrors.ts";
import { webT, type WebLocale } from "../i18n/index.ts";
import "../i18n/groups/prDetail.ts";

/** localizeHostError plus forgePort's own fixed messages: forgePort loads with the entry, before this catalog group. */
export function localizeForgeError(message: string, locale?: WebLocale): string {
  if (message === "Could not load pull request timeline.") return webT("prDetail.timelineLoadFailed", undefined, locale);
  if (message === "Pull request changed while loading. Refresh and try again.") return webT("prDetail.changedWhileLoading", undefined, locale);
  return localizeHostError(message, locale);
}
