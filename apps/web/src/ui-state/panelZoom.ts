// Cmd/Ctrl with +, - or 0 zooms what the person works in: the right panel's Browser tab or an artifact while focus is
// there, else the whole window as always. Two ways lead here. A keydown in GOAT's own page is taken before the desktop's
// View menu accelerator, which runs only for a keydown the page left unhandled (as in browserReloadShortcut.ts). A press
// the page never sees (inside an artifact's sandboxed frame) or a click on View > Zoom In reaches the desktop, which
// asks here first (apps/desktop/src/window/panelZoomPreload.ts). Chords inside a web page: preview/Input.ts.
import { artifactZooms, type ZoomDirection } from "../artifacts/artifactZoom.ts";
import { browserTabOf, dispatchPreviewAction } from "../uiHelpersEntry.ts";
import { isMacPlatform } from "@goat2/client/runtime/shared/keybindings";

type ZoomKeyEvent = Pick<KeyboardEvent, "key" | "code" | "metaKey" | "ctrlKey" | "altKey" | "shiftKey" | "isComposing">;

/** The zoom a chord asks for. Matched by the typed character, and by the 0 key on layouts that type a letter there. */
export function zoomChord(event: ZoomKeyEvent, platform: string): ZoomDirection | null {
  if (event.altKey || event.isComposing) return null;
  if (!(isMacPlatform(platform) ? event.metaKey && !event.ctrlKey : event.ctrlKey && !event.metaKey)) return null;
  if (event.key === "=" || event.key === "+") return "in";
  if (event.key === "-") return "out";
  return event.key === "0" || (event.code === "Digit0" && !event.shiftKey) ? "reset" : null;
}

const PANEL = "[data-preview-panel-mode], [data-workspace-area='panel']";
const REGION = `[data-artifact-viewer], [data-browser-surface-overlay], webview, ${PANEL}`;
const AWAY = "[inert], [data-workspace-unavailable='true']";
/** A menu is drawn outside the panel it belongs to: while it holds the focus, where the person was before decides. */
const MENU = "[role='menu']";

type PanelZoomTarget = { readonly kind: "browser"; readonly tab: string | undefined } | { readonly kind: "artifact"; readonly viewer: Element };

/** The zoomable tab an element belongs to. A panel's own chrome (its tab strip) stands for the tab it shows. */
function zoomTargetOf(element: Element | null): PanelZoomTarget | null {
  const region = element?.closest(REGION);
  if (!region?.isConnected || region.closest(AWAY)) return null;
  if (region.matches("webview, [data-browser-surface-overlay]")) return { kind: "browser", tab: browserTabOf(region) };
  const viewer = region.matches("[data-artifact-viewer]") ? region : region.querySelector("[data-artifact-viewer]");
  if (viewer) return { kind: "artifact", viewer };
  const browser = region.querySelector("[data-preview-view]");
  return browser ? { kind: "browser", tab: browserTabOf(browser) } : null;
}

export interface PanelZoomOptions {
  /** This window can zoom a Browser tab's page (the desktop's preview bridge). */
  readonly browserZoom: boolean;
  /** The person bound this chord to a command of their own. */
  readonly claimedByKeybinding: (event: KeyboardEvent) => boolean;
  /** The desktop's View menu asks before it zooms the window (goat2Desktop.onZoomRequest). */
  readonly onZoomRequest?: ((handler: (direction: ZoomDirection) => boolean) => () => void) | undefined;
}

/** Routes the zoom chords for this window's life. Returns the cleanup. */
export function installPanelZoom(options: PanelZoomOptions): () => void {
  // Where the person last pressed or focused: it decides while focus is on nothing (a press on plain content).
  let last: Element | null = null;
  const remember = (event: Event) => {
    const element = event.target instanceof Element ? event.target : null;
    if (!element?.closest(MENU)) last = element?.closest(REGION) ?? null;
  };
  const zoom = (direction: ZoomDirection): boolean => {
    const active = document.activeElement;
    const target = zoomTargetOf(active === null || active === document.body || active.closest(MENU) ? last : active);
    if (target === null || (target.kind === "browser" && !options.browserZoom)) return false;
    if (target.kind === "browser") {
      // A new tab has no page yet: the chord is still the tab's, with nothing to zoom.
      if (target.tab !== undefined) dispatchPreviewAction(direction === "in" ? "zoom-in" : direction === "out" ? "zoom-out" : "reset-zoom", target.tab);
      return true;
    }
    const key = target.viewer.getAttribute("data-artifact-zoom-key");
    // A deleted artifact's tab shows nothing to zoom.
    if (key === null) return false;
    artifactZooms.step(key, direction, target.viewer.hasAttribute("data-artifact-zoom-canvas"));
    return true;
  };
  const onKeyDown = (event: KeyboardEvent) => {
    if (event.defaultPrevented) return;
    const direction = zoomChord(event, navigator.platform);
    if (direction === null || options.claimedByKeybinding(event)) return;
    if (zoom(direction)) event.preventDefault();
  };
  window.addEventListener("keydown", onKeyDown);
  document.addEventListener("pointerdown", remember, true);
  document.addEventListener("focusin", remember, true);
  const stopRequests = options.onZoomRequest?.(zoom);
  return () => {
    window.removeEventListener("keydown", onKeyDown);
    document.removeEventListener("pointerdown", remember, true);
    document.removeEventListener("focusin", remember, true);
    stopRequests?.();
  };
}
