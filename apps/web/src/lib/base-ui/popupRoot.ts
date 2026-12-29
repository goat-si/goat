// All popups share one stacking context. The root needs data-v1 for scoped styles on legacy popups.
let root: HTMLElement | null = null;

export function popupRoot(): HTMLElement {
  if (root && root.isConnected) return root;
  root = document.querySelector<HTMLElement>("body > [data-v1-portal]");
  if (!root) {
    root = document.createElement("div");
    root.setAttribute("data-v1", "");
    root.setAttribute("data-v1-portal", "");
    // Size the fixed root to the viewport for popup positioning and stack it above app dialogs.
    // Only descendants receive pointer events via seam/lift-entry.css.
    root.style.cssText = "position:fixed;inset:0;overflow:visible;pointer-events:none;z-index:1000";
    document.body.appendChild(root);
  }
  return root;
}

/** Restore body text defaults for popups that would otherwise inherit the portal's data-v1 styles. */
export const GOAT2_POPUP_TEXT = {
  color: "var(--goat2-ink)",
  fontFamily: 'var(--font-sans, -apple-system, BlinkMacSystemFont, "Inter Variable", "Segoe UI", system-ui, sans-serif)',
  fontSize: 16,
  letterSpacing: "normal",
  lineHeight: "normal",
} as const;
