// The single popup root under document.body (gap G33). Lifted v1 popups reach it through the seam's v1PortalRoot
// (seam/base-ui/portalRoot.ts); GOAT 2's own anchored popups (AnchoredPopup.tsx) use it directly, so every popup in the
// app competes on one z-index scale. It is a [data-v1] element because the lifted popups are styled by v1 CSS scoped
// to [data-v1]; GOAT 2 popups style themselves inline.
let root: HTMLElement | null = null;

export function popupRoot(): HTMLElement {
  if (root && root.isConnected) return root;
  root = document.querySelector<HTMLElement>("body > [data-v1-portal]");
  if (!root) {
    root = document.createElement("div");
    root.setAttribute("data-v1", "");
    root.setAttribute("data-v1-portal", "");
    // Viewport-sized like v1's <body> portal target (popups size and position against it) but transparent to the
    // pointer; seam/lift-entry.css gives its descendants pointer-events back. A fixed element is its own stacking context,
    // so the popups' z-index (positioner z-50 .. z-130) only counts inside it: the root itself sits above the app
    // (lane F: v1's composer stack is z-10, GOAT 2 dialogs z-50), as v1's portals on <body> do.
    root.style.cssText = "position:fixed;inset:0;overflow:visible;pointer-events:none;z-index:1000";
    document.body.appendChild(root);
  }
  return root;
}

/** The popup root is a [data-v1] element, so it hands v1's text defaults (line-height 1.5, v1 foreground) to everything
 * inside it. GOAT 2's own popups were drawn under <body> and inherit from there instead: their outer element resets the
 * inherited text to the body's (app.css: html, body). */
export const GOAT2_POPUP_TEXT = {
  color: "var(--goat2-ink)",
  fontFamily: 'var(--font-sans, -apple-system, BlinkMacSystemFont, "Inter Variable", "Segoe UI", system-ui, sans-serif)',
  fontSize: 16,
  letterSpacing: "normal",
  lineHeight: "normal",
} as const;
