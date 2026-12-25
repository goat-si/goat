import type { useWebT } from "../i18n/index.ts";

/** The target of a browser card whose tab has no page. Cards are matched by it, so it is the same in every language. */
export const UNNAMED_BROWSER_TARGET = "Browser";

/** A card's target as the interface shows it: a browser tab without a page is named in the interface language. */
export function shownCardTarget(card: { readonly kind: string; readonly target: string }, t: ReturnType<typeof useWebT>): string {
  return card.kind === "browser" && card.target === UNNAMED_BROWSER_TARGET ? t("desktop.hudBrowser") : card.target;
}
