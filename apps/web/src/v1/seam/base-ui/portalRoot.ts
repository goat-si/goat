// Bridge (docs/PROVENANCE.md): lifted v1 ui primitives portal their popups to <body>; GOAT 2 scopes v1 CSS to
// [data-v1], so a portal without an explicit container mounts into one [data-v1][data-v1-portal] root instead.
import { createContext, useContext } from "react";

let root: HTMLElement | null = null;

/** The single [data-v1][data-v1-portal] element under document.body, created on first use. */
export function v1PortalRoot(): HTMLElement {
  if (root && root.isConnected) return root;
  root = document.querySelector<HTMLElement>("body > [data-v1-portal]");
  if (!root) {
    root = document.createElement("div");
    root.setAttribute("data-v1", "");
    root.setAttribute("data-v1-portal", "");
    // Viewport-sized like v1's <body> portal target (popups size and position against it) but transparent to the
    // pointer; seam/v1-entry.css gives its descendants pointer-events back. A fixed element is its own stacking context,
    // so the popups' z-index (positioner z-50 .. z-130) only counts inside it: the root itself sits above the app
    // (lane F: v1's composer stack is z-10, GOAT 2 dialogs z-50), as v1's portals on <body> do.
    root.style.cssText = "position:fixed;inset:0;overflow:visible;pointer-events:none;z-index:1000";
    document.body.appendChild(root);
  }
  return root;
}

/** Portal props with a missing or undefined container (v1 tooltip passes container={undefined}) pointed at the v1 root. */
export function withV1Container<P extends { container?: unknown }>(props: P): P {
  return props.container === undefined ? { ...props, container: v1PortalRoot() } : props;
}

let sheetRoot: HTMLElement | null = null;

/**
 * A [data-v1] root under document.body for v1's docked right panel sheet that makes no stacking context
 * (display: contents). v1 portals the sheet to <body> at z-sheet 46 and BrowserSurfaceSlot.tsx:51-57 lifts a Browser
 * tab's webview, which lives in a fixed layer at the app root, to the sheet's z-index + 1 (v1 index.css:133-136: sheets,
 * then the preview layer 47-49, then dialogs and popovers 50+). Inside v1PortalRoot (z-index 1000) the sheet covered
 * the webview (gap G32); here its z-index competes at body level as it does in v1.
 */
export function v1SheetPortalRoot(): HTMLElement {
  if (sheetRoot && sheetRoot.isConnected) return sheetRoot;
  sheetRoot = document.querySelector<HTMLElement>("body > [data-v1-sheet-portal]");
  if (!sheetRoot) {
    sheetRoot = document.createElement("div");
    sheetRoot.setAttribute("data-v1", "");
    sheetRoot.setAttribute("data-v1-sheet-portal", "");
    sheetRoot.style.display = "contents";
    document.body.appendChild(sheetRoot);
  }
  return sheetRoot;
}

/**
 * The container a dialog Portal without its own container uses instead of v1PortalRoot. V1ThreadRightPanel sets it to
 * v1SheetPortalRoot() around the lifted RightPanelSheet (whose SheetPopup takes no container) and back to null inside
 * the sheet, so dialogs opened from the panel still go to v1PortalRoot.
 */
export const V1DialogPortalContainer = createContext<HTMLElement | null>(null);

/** withV1Container for the dialog bridge: the V1DialogPortalContainer scope first, else the v1 root. */
export function useV1DialogContainer<P extends { container?: unknown }>(props: P): P {
  const scoped = useContext(V1DialogPortalContainer);
  return props.container === undefined && scoped !== null ? { ...props, container: scoped } : withV1Container(props);
}
