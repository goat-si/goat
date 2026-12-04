// Computes ScrollToEndButton's `bottom` clearance above the composer main surface and attached/in-flow
// banners, matching GOAT 1 ChatView.tsx:2356-2405, 3615 via resolveScrollToEndClearance.
import { useLayoutEffect, useState, type RefObject } from "react";
import { resolveScrollToEndClearance } from "../../../components/composerFooterLayout.ts";
import { observeResize } from "../../../lib/observeResize.ts";

export const SCROLL_TO_END_GAP_PX = 4;
const ATTACHED_BANNER_SELECTOR = '[data-composer-banner-surface="attached"]';
const MAIN_SURFACE_SELECTOR = '[data-chat-composer-main-surface="true"]';
const COMPOSER_FORM_SELECTOR = '[data-chat-composer-form="true"]';

interface HorizontalBand {
  readonly top: number;
  readonly left: number;
  readonly right: number;
}

function isFlowElement(element: HTMLElement): boolean {
  if (typeof getComputedStyle !== "function") return true;
  const position = getComputedStyle(element).position;
  return position !== "absolute" && position !== "fixed";
}

function pushVisibleBand(out: HorizontalBand[], element: HTMLElement, mainSurfaceTop: number): void {
  const rect = element.getBoundingClientRect();
  if (rect.width <= 0 || rect.height <= 0) return;
  if (rect.top >= mainSurfaceTop) return;
  out.push({ top: rect.top, left: rect.left, right: rect.right });
}

export function collectComposerClearanceObstacles(
  composerArea: HTMLElement,
  mainSurface: HTMLElement,
  mainSurfaceTop: number,
): ReadonlyArray<HorizontalBand> {
  const obstacles: HorizontalBand[] = [];
  for (const banner of composerArea.querySelectorAll<HTMLElement>(ATTACHED_BANNER_SELECTOR)) {
    pushVisibleBand(obstacles, banner, mainSurfaceTop);
  }
  const collectSiblings = (container: HTMLElement) => {
    for (const child of Array.from(container.children)) {
      if (!(child instanceof HTMLElement)) continue;
      if (child === mainSurface || child.contains(mainSurface)) continue;
      if (child.matches(ATTACHED_BANNER_SELECTOR) || child.querySelector(ATTACHED_BANNER_SELECTOR)) {
        continue;
      }
      if (!isFlowElement(child)) continue;
      pushVisibleBand(obstacles, child, mainSurfaceTop);
    }
  };
  collectSiblings(composerArea);
  const form = composerArea.querySelector<HTMLElement>(COMPOSER_FORM_SELECTOR);
  if (form) collectSiblings(form);
  return obstacles;
}

export function measureScrollToEndBottom(input: {
  readonly composerArea: HTMLElement;
  readonly overlayHost: HTMLElement;
  readonly button: HTMLElement | null;
}): number | null {
  const { composerArea, overlayHost, button } = input;
  const hostRect = overlayHost.getBoundingClientRect();
  const areaRect = composerArea.getBoundingClientRect();
  const overlayHeight = Math.ceil(hostRect.bottom - areaRect.top);
  if (overlayHeight <= 0) return null;

  const mainSurface = composerArea.querySelector<HTMLElement>(MAIN_SURFACE_SELECTOR);
  if (!mainSurface || !button) {
    return overlayHeight + SCROLL_TO_END_GAP_PX;
  }
  const mainRect = mainSurface.getBoundingClientRect();
  const buttonRect = button.getBoundingClientRect();
  if (mainRect.height <= 0 || buttonRect.width <= 0) {
    return overlayHeight + SCROLL_TO_END_GAP_PX;
  }

  const attachments = collectComposerClearanceObstacles(composerArea, mainSurface, mainRect.top);
  const clearance = resolveScrollToEndClearance({
    overlayHeight,
    mainSurfaceTop: mainRect.top,
    button: { left: buttonRect.left, right: buttonRect.right },
    attachments,
  });
  return clearance + SCROLL_TO_END_GAP_PX;
}

function resolvePositionedHost(composerArea: HTMLElement | null): HTMLElement | null {
  const parent = composerArea?.parentElement ?? null;
  if (!parent || typeof getComputedStyle !== "function") return null;
  return getComputedStyle(parent).position !== "static" ? parent : null;
}

export function useScrollToEndClearance(input: {
  readonly composerArea: HTMLElement | null;
  readonly visible: boolean;
  readonly buttonRef: RefObject<HTMLButtonElement | null>;
  readonly fallbackBottom: number;
}): {
  readonly overlayHost: HTMLElement | null;
  readonly needsV1Boundary: boolean;
  readonly bottom: number;
} {
  const { composerArea, visible, buttonRef, fallbackBottom } = input;
  const [measured, setMeasured] = useState<{
    readonly host: HTMLElement | null;
    readonly needsV1Boundary: boolean;
    readonly bottom: number | null;
  }>({ host: null, needsV1Boundary: false, bottom: null });

  // ratchet-allow react-effect-hooks -- synchronizes ScrollToEndButton clearance with external DOM layout/resize mutations on composerArea
  useLayoutEffect(() => {
    const host = resolvePositionedHost(composerArea);
    if (!composerArea || !host || !visible) {
      setMeasured((current) =>
        current.host === null && current.bottom === null
          ? current
          : { host: null, needsV1Boundary: false, bottom: null },
      );
      return;
    }
    const needsV1Boundary = host.closest("[data-v1]") === null;
    const update = () => {
      const nextBottom = measureScrollToEndBottom({
        composerArea,
        overlayHost: host,
        button: buttonRef.current,
      });
      const nextHost = nextBottom !== null ? host : null;
      setMeasured((current) =>
        current.host === nextHost &&
        current.needsV1Boundary === needsV1Boundary &&
        current.bottom === nextBottom
          ? current
          : { host: nextHost, needsV1Boundary, bottom: nextBottom },
      );
    };
    update();

    const observed: Element[] = [composerArea, host];
    const mainSurface = composerArea.querySelector<HTMLElement>(MAIN_SURFACE_SELECTOR);
    if (mainSurface) observed.push(mainSurface);
    if (buttonRef.current) observed.push(buttonRef.current);
    const stopResize = observeResize(observed, update);

    let observer: MutationObserver | null = null;
    if (typeof MutationObserver !== "undefined") {
      observer = new MutationObserver((records) => {
        const currentMain = composerArea.querySelector<HTMLElement>(MAIN_SURFACE_SELECTOR);
        const affectsClearance = records.some((record) => {
          const node = record.target;
          return !currentMain || !(node instanceof Node) || !currentMain.contains(node);
        });
        if (affectsClearance) update();
      });
      observer.observe(composerArea, {
        childList: true,
        subtree: true,
        attributes: true,
        attributeFilter: ["hidden", "data-composer-banner-surface"],
      });
    }

    return () => {
      stopResize();
      observer?.disconnect();
    };
  }, [composerArea, visible, buttonRef, measured.host]);

  const liveHost =
    visible &&
    measured.host !== null &&
    measured.host.isConnected &&
    measured.host === composerArea?.parentElement
      ? measured.host
      : null;

  return {
    overlayHost: liveHost,
    needsV1Boundary: liveHost !== null && measured.needsV1Boundary,
    bottom: liveHost !== null && measured.bottom !== null ? measured.bottom : fallbackBottom,
  };
}
