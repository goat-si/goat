// Desktop main-frame external anchor bridge (P2-8): Electron's setWindowOpenHandler denies all window.open
// calls cleanly (so untrusted subframes can never trigger OS browser opens). Trusted user clicks on
// <a target="_blank"> (or modified / middle clicks on external http(s) links) in the privileged top-level
// app window route over the authenticated window.goat2Desktop.openExternal IPC bridge instead.
import { safeHttpUrl } from "../safeHttpUrl.ts";

interface DesktopExternalAnchorWindow {
  readonly location?: { readonly origin?: string };
  readonly goat2Desktop?: {
    readonly openExternal?: (url: string) => Promise<boolean>;
  };
}

function closestAnchor(target: EventTarget | null): HTMLAnchorElement | null {
  if (target === null || typeof target !== "object") return null;
  const node = target as { closest?: (selector: string) => Element | null; parentElement?: Element | null };
  const element = typeof node.closest === "function" ? node.closest("a[href]") : node.parentElement?.closest("a[href]") ?? null;
  return element !== null && element.tagName === "A" ? (element as HTMLAnchorElement) : null;
}

function isSameOriginUrl(url: string, win: DesktopExternalAnchorWindow): boolean {
  const origin = win.location?.origin;
  if (!origin || origin === "null") return false;
  try {
    return new URL(url).origin === origin;
  } catch {
    return false;
  }
}

export function installDesktopExternalAnchorLinks(
  doc: Pick<Document, "addEventListener" | "removeEventListener"> = document,
  win: DesktopExternalAnchorWindow = window,
): () => void {
  const openExternal = win.goat2Desktop?.openExternal;
  if (typeof openExternal !== "function") return () => undefined;

  const handleAnchor = (event: MouseEvent, isAuxClick: boolean): void => {
    if (event.defaultPrevented || !event.isTrusted) return;
    if (isAuxClick) {
      if (event.button !== 1) return;
    } else if (event.button !== 0) {
      return;
    }
    const anchor = closestAnchor(event.target);
    if (anchor === null || anchor.hasAttribute("download")) return;
    const rawHref = anchor.getAttribute("href");
    if (!rawHref) return;
    const safeUrl = safeHttpUrl(anchor.href);
    if (!safeUrl) return;
    const targetBlank = anchor.target.trim().toLowerCase() === "_blank";
    const sameOrigin = isSameOriginUrl(safeUrl, win);
    if (isAuxClick) {
      if (!targetBlank && sameOrigin) return;
    } else {
      const modified = event.metaKey || event.ctrlKey || event.shiftKey;
      if (!targetBlank && !(modified && !sameOrigin)) return;
    }
    event.preventDefault();
    void openExternal(safeUrl).catch(() => undefined);
  };

  const onClick = (event: Event) => handleAnchor(event as MouseEvent, false);
  const onAuxClick = (event: Event) => handleAnchor(event as MouseEvent, true);
  doc.addEventListener("click", onClick);
  doc.addEventListener("auxclick", onAuxClick);
  return () => {
    doc.removeEventListener("click", onClick);
    doc.removeEventListener("auxclick", onAuxClick);
  };
}
