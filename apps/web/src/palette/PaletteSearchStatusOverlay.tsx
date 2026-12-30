import { useLatestRef } from "../lib/useLatest";
// Portals SearchStatusFooter into the open lifted CommandPalette dialog frame strictly OUTSIDE role="listbox",
// and synchronizes aria-setsize="-1" on listbox options while results are capped (Verdicts 95 & 97).
import { useEffect, useState } from "react";
import { createPortal } from "react-dom";
import { usePaletteSearchStatus } from "./paletteSearchStatus.ts";
import { SearchStatusFooter } from "./SearchStatusFooter.tsx";

const PALETTE_SELECTOR = '[data-command-palette="true"][data-palette-mode="command"]';
const HOST_ATTR = "data-goat2-palette-search-status";
const SETSIZE_MARKER = "data-goat2-capped-setsize";
const SETSIZE_PREV_ATTR = "data-goat2-prev-setsize";

function findOrCreateHost(popup: Element): HTMLDivElement {
  const existing = popup.querySelector<HTMLDivElement>(`[${HOST_ATTR}]`);
  if (existing) return existing;
  const host = popup.ownerDocument.createElement("div");
  host.setAttribute(HOST_ATTR, "");
  const footer = popup.querySelector('[data-slot="command-footer"]');
  if (footer && footer.parentElement) {
    footer.parentElement.insertBefore(host, footer);
  } else {
    popup.appendChild(host);
  }
  return host;
}

function restoreOptionSetsize(option: HTMLElement): void {
  const prev = option.getAttribute(SETSIZE_PREV_ATTR);
  if (prev !== null) {
    option.setAttribute("aria-setsize", prev);
    option.removeAttribute(SETSIZE_PREV_ATTR);
  } else {
    option.removeAttribute("aria-setsize");
  }
  option.removeAttribute(SETSIZE_MARKER);
}

function syncListboxOptions(popup: Element, capped: boolean): number {
  const listbox = popup.querySelector('[role="listbox"]');
  if (!listbox) return 0;
  const options = listbox.querySelectorAll<HTMLElement>('[role="option"]');
  for (const option of options) {
    if (capped) {
      if (!option.hasAttribute(SETSIZE_MARKER)) {
        const existing = option.getAttribute("aria-setsize");
        if (existing !== null && existing !== "-1") {
          option.setAttribute(SETSIZE_PREV_ATTR, existing);
        }
        option.setAttribute(SETSIZE_MARKER, "1");
      }
      if (option.getAttribute("aria-setsize") !== "-1") {
        option.setAttribute("aria-setsize", "-1");
      }
    } else if (option.hasAttribute(SETSIZE_MARKER)) {
      restoreOptionSetsize(option);
    }
  }
  return options.length;
}

function cleanupPopupMarkers(popup: Element | null): void {
  if (!popup) return;
  const options = popup.querySelectorAll<HTMLElement>(`[${SETSIZE_MARKER}]`);
  for (const option of options) {
    restoreOptionSetsize(option);
  }
  popup.querySelector(`[${HOST_ATTR}]`)?.remove();
}

export function PaletteSearchStatusOverlay() {
  const status = usePaletteSearchStatus();
  const [portalTarget, setPortalTarget] = useState<HTMLDivElement | null>(null);
  const [visibleCount, setVisibleCount] = useState(0);

  const capped =
    status.active &&
    !status.isPending &&
    !status.allHostsFailed &&
    !status.searchFailed &&
    status.hasMore;
  const cappedRef = useLatestRef(capped);

  // ratchet-allow react-effect-hooks -- DOM MutationObserver attaches portal host outside role=listbox while palette search is active (stable across pending transitions for Verdict 95)
  useEffect(() => {
    if (typeof document === "undefined") return;

    let observedPopup: Element | null = null;
    let bodyObserver: MutationObserver | null = null;
    let popupObserver: MutationObserver | null = null;

    // The popup outlives command mode, so clean the element that was decorated: a query for command mode misses it.
    const releasePopup = () => {
      popupObserver?.disconnect();
      popupObserver = null;
      cleanupPopupMarkers(observedPopup);
      observedPopup = null;
    };

    const attachPopupObserver = (popup: Element) => {
      if (observedPopup === popup) return;
      releasePopup();
      observedPopup = popup;
      if (typeof MutationObserver === "undefined") return;
      popupObserver = new MutationObserver(() => {
        attachAndSync();
      });
      popupObserver.observe(popup, { childList: true, subtree: true });
      // Once the palette popup is mounted, stop watching document.body subtree churn.
      bodyObserver?.disconnect();
      bodyObserver = null;
    };

    const ensureBodyObserver = () => {
      if (bodyObserver || typeof MutationObserver === "undefined") return;
      bodyObserver = new MutationObserver(() => {
        attachAndSync();
      });
      bodyObserver.observe(document.body, { childList: true, subtree: true });
    };

    const attachAndSync = () => {
      const popup = document.querySelector(PALETTE_SELECTOR);
      if (!popup || !status.active) {
        releasePopup();
        setPortalTarget((prev) => (prev === null ? prev : null));
        setVisibleCount((prev) => (prev === 0 ? prev : 0));
        if (status.active) ensureBodyObserver();
        return;
      }
      attachPopupObserver(popup);
      const count = syncListboxOptions(popup, cappedRef.current);
      setVisibleCount((prev) => (prev === count ? prev : count));
      // Keep the portal host mounted across pending query transitions while palette search is active
      // so SearchStatusFooter's single polite role="status" live region and announcement history stay intact (Verdict 95).
      const host = findOrCreateHost(popup);
      setPortalTarget((prev) => (prev === host ? prev : host));
    };

    attachAndSync();

    return () => {
      bodyObserver?.disconnect();
      releasePopup();
    };
  }, [status.active]);

  // ratchet-allow react-effect-hooks -- synchronizes aria-setsize=-1 on lifted CommandPalette options when capped state changes without tearing down the portal host
  useEffect(() => {
    if (typeof document === "undefined" || !status.active) return;
    const popup = document.querySelector(PALETTE_SELECTOR);
    if (!popup) return;
    const count = syncListboxOptions(popup, capped);
    setVisibleCount((prev) => (prev === count ? prev : count));
  }, [status.active, capped]);

  if (!portalTarget || !status.active) {
    return null;
  }

  // Prefer the actual visible listbox option count so "Showing the top {count} results" always matches what is on screen.
  const effectiveCount = visibleCount > 0 ? visibleCount : status.resultCount;

  return createPortal(
    <SearchStatusFooter
      visibleCount={effectiveCount}
      isPending={status.isPending}
      hasMore={status.hasMore}
      unavailableHosts={status.unavailableHosts}
      allHostsFailed={status.allHostsFailed}
      searchFailed={status.searchFailed}
      indexProgress={status.indexProgress}
      retryingHosts={status.retryingHosts}
      onRetryFailedPeers={status.onRetryFailedPeers}
      onRetryAll={status.onRetryAll}
    />,
    portalTarget,
  );
}
