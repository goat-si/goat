import { hasDesktopOpener, openInDesktopBrowser } from "../auth/browserTab.ts";

/** Opens a page in the person's browser. */
export function openLink(url: string): void {
  if (hasDesktopOpener()) void openInDesktopBrowser(url);
  else window.open(url, "_blank", "noopener,noreferrer");
}
