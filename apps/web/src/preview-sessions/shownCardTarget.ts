import type { useWebT } from "../i18n/index.ts";
import type { PreviewCard } from "./PreviewSessionStack.tsx";

/** The target of a browser card whose tab has no page. Cards are matched by it, so it is the same in every language. */
export const UNNAMED_BROWSER_TARGET = "Browser";

/** A card's target as the interface shows it: a browser tab without a page is named in the interface language. */
export function shownCardTarget(card: { readonly kind: string; readonly target: string }, t: ReturnType<typeof useWebT>): string {
  return card.kind === "browser" && card.target === UNNAMED_BROWSER_TARGET ? t("desktop.hudBrowser") : card.target;
}

/** The card's name for a screen reader. */
export const cardName = (target: string, page: string | undefined): string => (page ? `${target}, ${page}` : target);

type PageCard = Pick<PreviewCard, "id" | "kind" | "target" | "pageTitle" | "pageUrl">;

/** The path only: a query or fragment can hold a token. */
function pagePath(url: string | null | undefined): string {
  if (!url) return "";
  try { return decodeURI(new URL(url).pathname); } catch { return ""; }
}

/** What tells browser cards of one site apart, by card id: the page's title, else its path, else its place. A site's only card has none. */
export function sameSitePages(cards: readonly PageCard[], t: ReturnType<typeof useWebT>): ReadonlyMap<string, string> {
  const sites = new Map<string, PageCard[]>();
  for (const card of cards) if (card.kind === "browser") sites.set(card.target, [...(sites.get(card.target) ?? []), card]);
  const pages = new Map<string, string>();
  for (const site of sites.values()) {
    if (site.length < 2) continue;
    const titles = site.map((card) => card.pageTitle?.trim() ?? "");
    const paths = site.map((card) => pagePath(card.pageUrl));
    const only = (names: readonly string[], index: number) => names.filter((name) => name === names[index]).length === 1 ? names[index] : "";
    site.forEach((card, index) => pages.set(card.id, only(titles, index) || only(paths, index) || t("previewSessions.tabNumber", { number: index + 1 })));
  }
  return pages;
}
