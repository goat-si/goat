import type { DesktopPreviewTabState } from "../previewContracts.ts";

/** The tab's icon with its site, only when the icon belongs to the page that is open now. */
export function pageFavicon(state: DesktopPreviewTabState): { readonly origin: string; readonly dataUrl: string } | null {
  const fav = state.favicon;
  if (!fav || !fav.dataUrl.startsWith("data:image/png;base64,") || fav.dataUrl.length > 12_288) return null;
  const currentUrl = state.navStatus.kind === "Success" || state.navStatus.kind === "Loading" ? state.navStatus.url : "";
  let currentOrigin: string | null = null;
  try {
    const parsed = new URL(currentUrl);
    currentOrigin = parsed.protocol === "http:" || parsed.protocol === "https:" ? parsed.origin : null;
  } catch {
    currentOrigin = null;
  }
  return currentOrigin !== null && fav.pageUrl === currentOrigin ? { origin: currentOrigin, dataUrl: fav.dataUrl } : null;
}
