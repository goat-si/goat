// Adapted from GOAT 1 apps/web/src/components/preview/sessions/NativeBrowserPicture.tsx:16-27,74-140 @916b5ccc1b2: a
// browser card shows the tab's own hosted webview over its picture, the way the right panel shows it. GOAT 2 differences:
// the hosted tab comes from Goat2BrowserHost (useGoat2HostedBrowserTab) instead of the server tab list, and the agent's
// cursor over the webview is GOAT 2's BrowserAgentCursorOverlay (v1 AgentBrowserCursor).
import { type ReactNode, useEffect, useState } from "react";
import { createPortal } from "react-dom";
import { BrowserSurfaceSlot } from "../../../browser/BrowserSurfaceSlot";
import { useBrowserSurfaceStore } from "../../../browser/browserSurfaceStore";
import { v1SheetPortalRoot } from "../../base-ui/portalRoot";
import { BrowserAgentCursorOverlay } from "../browser/BrowserAgentCursorOverlay";
import type { Goat2HostedBrowserTab } from "../browser/Goat2BrowserHost";
import { FittedScreen } from "./PreviewSessionPicture";

/**
 * The stack is fixed at z-index 40, so anything inside a card stays below 40. The tab's webview sits just above the
 * stack, and the picture's controls and cursor sit above the webview in a layer of their own. Dialogs (50), toasts,
 * menus and tooltips stay above both.
 */
const WEBVIEW_Z_INDEX = 41;
const OVERLAY_Z_INDEX = 42;
/** The screen's rounded-lg corners, so the webview is clipped like the screen it stands for. */
const SCREEN_RADIUS_PX = 8;
/** Agent tabs open at 1280x800 (Goat2BrowserHost handleAgentTab), so a tab's screen is 16:10. */
const BROWSER_SCREEN_ASPECT = 16 / 10;

/** Marks the stack's scrolling list; a webview is shown only while its picture is fully inside it. */
export const AGENT_CARDS_SCROLL_ATTRIBUTE = "data-agent-cards-scroll";

/** Whether the element is entirely inside the stack's scrolling list (or the window). */
function useFullyInView(element: HTMLElement | null) {
  const [inView, setInView] = useState(false);
  // ratchet-allow react-effect-hooks -- observes whether the card's picture is fully inside the stack's scrolling list (v1 NativeBrowserPicture.tsx:75-91)
  useEffect(() => {
    if (element === null) return;
    const root = element.closest(`[${AGENT_CARDS_SCROLL_ATTRIBUTE}]`);
    const observer = new IntersectionObserver(
      (entries) => {
        const entry = entries.at(-1);
        if (entry) setInView(entry.isIntersecting && entry.intersectionRatio >= 0.99);
      },
      { root, threshold: [0, 0.99, 1] },
    );
    observer.observe(element);
    return () => observer.disconnect();
  }, [element]);
  return inView;
}

/**
 * A browser tab this desktop draws, shown in the card the way the right panel shows it: the tab's own webview placed
 * over the picture. It never takes the tab from the right panel; while the panel shows it, or the picture is scrolled
 * partly out of the stack, the card shows `fallback`. The picture's controls and the agent's cursor follow the
 * webview's rect.
 */
export function NativeBrowserPicture(props: {
  readonly hosted: Goat2HostedBrowserTab;
  readonly live: boolean;
  /** Changes whenever the stack moves the card without resizing it. */
  readonly layoutVersion: string;
  /** Whether the card is expanded; defaults to reading the `|large` suffix from `layoutVersion`. */
  readonly large?: boolean | undefined;
  /** Optional callback when the user clicks the passive preview shield outside corner controls. */
  readonly onShieldClick?: (() => void) | undefined;
  /** The picture's corner controls, drawn in the card or, over the webview, in the layer above it. */
  readonly controls: (layer: { readonly overWebview: boolean }) => ReactNode;
  readonly fallback: ReactNode;
}) {
  const { runtimeTabId, overlay } = props.hosted;
  const [element, setElement] = useState<HTMLDivElement | null>(null);
  const [overlayElement, setOverlayElement] = useState<HTMLDivElement | null>(null);
  const inView = useFullyInView(element);
  const [presented, setPresented] = useState(false);
  const rect = useBrowserSurfaceStore((state) => (presented ? (state.byTabId[runtimeTabId]?.rect ?? null) : null));
  const covered = presented && rect !== null;
  const controller = overlay?.controller ?? "none";
  const isLarge = props.large ?? props.layoutVersion.endsWith("|large");
  const shieldActive = !isLarge || controller !== "human";
  // ratchet-allow react-effect-hooks -- attaches a non-passive wheel listener on the portal overlay so scrolling over a passive preview never scrolls the live webview and forwards deltas to the sidebar stack
  useEffect(() => {
    if (!overlayElement || !shieldActive) return;
    const onWheel = (event: WheelEvent) => {
      event.preventDefault();
      event.stopPropagation();
      element?.closest(`[${AGENT_CARDS_SCROLL_ATTRIBUTE}]`)?.scrollBy({ left: event.deltaX, top: event.deltaY });
    };
    overlayElement.addEventListener("wheel", onWheel, { passive: false });
    return () => overlayElement.removeEventListener("wheel", onWheel);
  }, [overlayElement, element, shieldActive]);
  const handleShieldClick = () => {
    if (props.onShieldClick) {
      props.onShieldClick();
      return;
    }
    if (!isLarge) {
      const expandButton = overlayElement?.querySelector<HTMLButtonElement>('button[aria-expanded="false"]');
      if (expandButton) {
        expandButton.click();
        return;
      }
    }
    element?.closest<HTMLElement>("article")?.focus();
  };
  return (
    <>
      <div ref={setElement} data-native-browser-picture={covered ? "shown" : "fallback"} className="relative size-full">
        <div className={`size-full ${covered ? "invisible" : ""}`} aria-hidden={covered || undefined}>
          {props.fallback}
        </div>
        <div className="absolute inset-0">
          <FittedScreen aspect={BROWSER_SCREEN_ASPECT} lifted={covered}>
            <BrowserSurfaceSlot
              tabId={runtimeTabId}
              visible={props.live && inView && overlay?.hasWebContents !== false}
              passive
              fitSourceContent
              cornerRadius={SCREEN_RADIUS_PX}
              zIndex={WEBVIEW_Z_INDEX}
              layoutVersion={props.layoutVersion}
              onPresentedChange={setPresented}
              className="absolute inset-0"
            />
          </FittedScreen>
        </div>
        {covered ? null : props.controls({ overWebview: false })}
      </div>
      {covered
        ? createPortal(
            <div
              ref={setOverlayElement}
              data-agent-card-overlay=""
              className="group/card pointer-events-none fixed overflow-hidden"
              onWheel={
                shieldActive
                  ? undefined
                  : (event) => element?.closest(`[${AGENT_CARDS_SCROLL_ATTRIBUTE}]`)?.scrollBy({ left: event.deltaX, top: event.deltaY })
              }
              style={{ left: rect.x, top: rect.y, width: rect.width, height: rect.height, zIndex: OVERLAY_Z_INDEX, borderRadius: SCREEN_RADIUS_PX }}
            >
              {shieldActive ? (
                <div
                  data-agent-card-shield=""
                  aria-hidden="true"
                  className="pointer-events-auto absolute inset-0 bg-transparent"
                  onPointerDown={(event) => {
                    event.preventDefault();
                    event.stopPropagation();
                  }}
                  onMouseDown={(event) => {
                    event.preventDefault();
                    event.stopPropagation();
                  }}
                  onClick={(event) => {
                    event.preventDefault();
                    event.stopPropagation();
                    handleShieldClick();
                  }}
                />
              ) : null}
              <BrowserAgentCursorOverlay threadId={props.hosted.threadId} tabId={props.hosted.tabId} runtimeTabId={runtimeTabId} controller={controller} />
              {props.controls({ overWebview: true })}
            </div>,
            // v1 portals to <body>; GOAT 2 scopes v1 CSS to [data-v1], and this root makes no stacking context, so the
            // layer's z-index competes at body level with the webview's as in v1.
            v1SheetPortalRoot(),
          )
        : null}
    </>
  );
}
