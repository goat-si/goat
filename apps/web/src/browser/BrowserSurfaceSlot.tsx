import { type ReactNode, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { useStableCallback } from "../hooks/useStableCallback";

import {
  acquireBrowserSurface,
  type BrowserSurfaceLease,
  type BrowserSurfaceRect,
  useBrowserSurfaceStore,
} from "./browserSurfaceStore";
import { observeResize } from "../lib/observeResize";

/** The webview is a fixed layer outside the slot, so the container's own overflow cannot hide any of it. */
function clipToContainer(rect: BrowserSurfaceRect, container: DOMRect): string | undefined {
  const edges = [container.top - rect.y, rect.x + rect.width - container.right, rect.y + rect.height - container.bottom, container.left - rect.x]
    .map((hidden) => Math.max(0, Math.ceil(hidden)));
  return edges.some((hidden) => hidden > 0) ? `inset(${edges.map((hidden) => `${hidden}px`).join(" ")})` : undefined;
}

export function BrowserSurfaceSlot(props: {
  readonly tabId: string;
  readonly visible: boolean;
  readonly cornerRadius?: number | string;
  readonly zIndex?: number;
  readonly layoutVersion?: string | number;
  readonly className?: string;
  readonly fitSourceContent?: boolean;
  /** Passive cards yield to the right panel or floating player whenever either claims the tab. */
  readonly passive?: boolean;
  /** Passive slots: the scrolling container, as a selector, whose edges cut the webview off. */
  readonly clipTo?: string;
  readonly onPresentedChange?: (presented: boolean) => void;
  /** Page overlays (find bar, agent cursor) that must paint above the webview. */
  readonly children?: ReactNode;
}) {
  const {
    tabId,
    visible,
    cornerRadius = 0,
    zIndex = 30,
    layoutVersion,
    className,
    fitSourceContent = false,
    passive = false,
    clipTo,
    children,
  } = props;
  const presentationRef = useRef({ visible, cornerRadius, zIndex });
  const updateRef = useRef<(() => void) | null>(null);
  const presentedChange = useStableCallback((presented: boolean) =>
    props.onPresentedChange?.(presented),
  );
  const [lifted, setLifted] = useState<{ zIndex: number; container: Element } | null>(null);
  const liftedRect = useBrowserSurfaceStore((state) =>
    lifted === null ? null : (state.byTabId[tabId]?.rect ?? null),
  );

  const attachSurface = (element: HTMLDivElement) => {
    // The webview lives in a fixed layer outside the slot, so a sheet's stacking context would cover
    // it. Lift it above the sheet, and its overlays with it, since they cannot leave the sheet's context.
    const sheet = element.closest('[data-slot="sheet-viewport"]');
    const minZIndex = sheet ? Number(getComputedStyle(sheet).zIndex) + 1 || 0 : 0;
    if (sheet?.parentElement && minZIndex > 0) {
      setLifted({ zIndex: minZIndex, container: sheet.parentElement });
    }
    const measure = () => {
      const rect = element.getBoundingClientRect();
      return {
        rect: {
          x: Math.round(rect.x),
          y: Math.round(rect.y),
          width: Math.max(1, Math.round(rect.width)),
          height: Math.max(1, Math.round(rect.height)),
        },
        sized: rect.width > 0 && rect.height > 0,
      };
    };
    let presented = false;
    const setPresented = (next: boolean) => {
      if (presented === next) return;
      presented = next;
      presentedChange(next);
    };
    if (passive) {
      let lease: BrowserSurfaceLease | null = null;
      const update = () => {
        const { rect, sized } = measure();
        const shown = presentationRef.current.visible && sized;
        if (lease === null) {
          // Only a free tab is taken; a held one stays where it is shown.
          if (!shown || useBrowserSurfaceStore.getState().byTabId[tabId]?.owner) {
            setPresented(false);
            return;
          }
          lease = acquireBrowserSurface(tabId, fitSourceContent);
        }
        const { cornerRadius: radius, zIndex: layer } = presentationRef.current;
        const container = clipTo ? element.closest(clipTo) : null;
        const clipPath = container ? clipToContainer(rect, container.getBoundingClientRect()) : undefined;
        if (!shown || !lease.present({ ...rect, clipPath }, true, radius, Math.max(layer, minZIndex))) {
          lease.release();
          lease = null;
          setPresented(false);
          return;
        }
        setPresented(true);
      };
      updateRef.current = update;
      update();
      // Another slot releasing the tab is when a passive slot may show it again.
      const unsubscribe = useBrowserSurfaceStore.subscribe((state, previous) => {
        if (state.byTabId[tabId]?.owner !== previous.byTabId[tabId]?.owner) update();
      });
      const stopObserving = observeResize(element, update);
      window.addEventListener("resize", update);
      window.addEventListener("scroll", update, true);
      return () => {
        unsubscribe();
        stopObserving();
        window.removeEventListener("resize", update);
        window.removeEventListener("scroll", update, true);
        if (updateRef.current === update) updateRef.current = null;
        lease?.release();
        setPresented(false);
      };
    }
    let lease = acquireBrowserSurface(tabId, fitSourceContent);
    const update = () => {
      const { rect, sized } = measure();
      const presentation = presentationRef.current;
      const effectiveZIndex = Math.max(presentation.zIndex, minZIndex);
      const shown = lease.present(
        rect,
        presentation.visible && sized,
        presentation.cornerRadius,
        effectiveZIndex,
      );
      if (presentation.visible && !shown) {
        lease.release();
        lease = acquireBrowserSurface(tabId, fitSourceContent);
        lease.present(rect, sized, presentation.cornerRadius, effectiveZIndex);
      }
    };
    updateRef.current = update;
    update();
    const observed: Element[] = [element];
    // Inline shells animate without resizing the slot, so observe the shell too.
    const panel = element.closest('[data-preview-panel-mode="inline"]');
    if (panel) observed.push(panel);
    // Sidebar width changes move the slot without changing its size or column offset.
    observed.push(...document.querySelectorAll('[data-slot="sidebar-gap"]'));
    const stopObserving = observeResize(observed, update);
    window.addEventListener("resize", update);
    window.addEventListener("scroll", update, true);
    return () => {
      stopObserving();
      window.removeEventListener("resize", update);
      window.removeEventListener("scroll", update, true);
      if (updateRef.current === update) updateRef.current = null;
      lease.release();
    };
  };

  useLayoutEffect(() => {
    presentationRef.current = { visible, cornerRadius, zIndex };
    updateRef.current?.();
  }, [
    cornerRadius,
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- A layoutVersion bump means the slot moved without resizing, so it re-presents at the new position.
    layoutVersion,
    visible,
    zIndex,
  ]);

  return (
    <>
      <div ref={attachSurface} className={className} data-browser-surface-slot={tabId} />
      {lifted === null
        ? children
        : liftedRect && visible
          ? createPortal(
              // In the sheet's portal and marked as a nested portal, so the dialog keeps treating
              // it as its own content for focus, outside presses and aria-hidden.
              <div
                className="pointer-events-none fixed overflow-hidden"
                style={{
                  left: liftedRect.x,
                  top: liftedRect.y,
                  width: liftedRect.width,
                  height: liftedRect.height,
                  zIndex: Math.max(zIndex, lifted.zIndex) + 1,
                }}
                data-browser-surface-overlay={tabId}
                data-base-ui-portal=""
              >
                {children}
              </div>,
              lifted.container,
            )
          : null}
    </>
  );
}
