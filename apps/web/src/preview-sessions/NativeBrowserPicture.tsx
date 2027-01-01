// Adapted from GOAT 1 apps/web/src/components/preview/sessions/NativeBrowserPicture.tsx:16-27,74-140 @916b5ccc1b2: a
// browser card shows the tab's own hosted webview over its picture, the way the right panel shows it. GOAT 2 differences:
// the hosted tab comes from Goat2BrowserHost (useGoat2HostedBrowserTab) instead of the server tab list, and the agent's
// cursor over the webview is GOAT 2's BrowserAgentCursorOverlay (v1 AgentBrowserCursor).
import { type ReactNode, useEffect, useState } from "react";
import { createPortal } from "react-dom";
import { BrowserSurfaceSlot } from "../browser/BrowserSurfaceSlot";
import { useBrowserSurfaceStore } from "../browser/browserSurfaceStore";
import { v1SheetPortalRoot } from "../lib/base-ui/portalRoot";
import { BrowserAgentCursorOverlay } from "../browser/BrowserAgentCursorOverlay";
import type { Goat2HostedBrowserTab } from "../browser/hostedBrowserTabs";
import { FittedScreen } from "./PreviewSessionPicture";

/** The webview must clear the card stack at 40. Keep controls and the cursor above it but below dialogs at 50. */
const WEBVIEW_Z_INDEX = 41;
const OVERLAY_Z_INDEX = 42;
const SCREEN_RADIUS = "calc(var(--radius-control) - 2px)";
/** Agent tabs open at 1280x800 (Goat2BrowserHost handleAgentTab), so a tab's screen is 16:10. */
const BROWSER_SCREEN_ASPECT = 16 / 10;

/** Marks the stack's scrolling list; a webview shows the part of its picture that is inside it. */
export const AGENT_CARDS_SCROLL_ATTRIBUTE = "data-agent-cards-scroll";

function useInView(element: HTMLElement | null) {
  const [inView, setInView] = useState(false);
  // ratchet-allow react-effect-hooks -- observes whether any of the card's picture is inside the stack's scrolling list
  useEffect(() => {
    if (element === null) return;
    const root = element.closest(`[${AGENT_CARDS_SCROLL_ATTRIBUTE}]`);
    const observer = new IntersectionObserver(
      (entries) => {
        const entry = entries.at(-1);
        if (entry) setInView(entry.isIntersecting);
      },
      { root },
    );
    observer.observe(element);
    return () => observer.disconnect();
  }, [element]);
  return inView;
}

/** The right panel has priority over the live webview.
 * Fall back when it owns the tab or the card picture is scrolled out of the stack. */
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
  const inView = useInView(element);
  const [presented, setPresented] = useState(false);
  const rect = useBrowserSurfaceStore((state) => (presented ? (state.byTabId[runtimeTabId]?.rect ?? null) : null));
  const clipPath = useBrowserSurfaceStore((state) => state.byTabId[runtimeTabId]?.clipPath);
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
              clipTo={`[${AGENT_CARDS_SCROLL_ATTRIBUTE}]`}
              fitSourceContent
              cornerRadius={SCREEN_RADIUS}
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
              style={{ left: rect.x, top: rect.y, width: rect.width, height: rect.height, zIndex: OVERLAY_Z_INDEX, borderRadius: SCREEN_RADIUS, clipPath }}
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
