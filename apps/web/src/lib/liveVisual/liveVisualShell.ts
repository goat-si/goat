import {
  GOAT_VIZ_CSP,
  extractCompleteCssPrefix,
  htmlRenderThemeFragment,
  trimIncompleteHtmlTail,
  type HtmlRenderTheme,
  type WidgetDisplayMode,
} from "@goat2/client/html-render";
import { parseLiveVisualFenceMeta } from "@goat2/client";

export { extractCompleteCssPrefix, trimIncompleteHtmlTail };

export const GOAT_VIZ_VISIBILITY_TYPE = "goat/visibility";
export const LIVE_VISUAL_SHELL_PATH = "/live-visual-shell.html";
export const LIVE_VISUAL_SHELL_CSP = `${GOAT_VIZ_CSP}; frame-ancestors 'self'; sandbox allow-scripts allow-forms`;

export interface GoatVizVisibilityMessage {
  readonly type: typeof GOAT_VIZ_VISIBILITY_TYPE;
  readonly visible: boolean;
}

export function goatVizVisibilityMessage(visible: boolean): GoatVizVisibilityMessage {
  return {
    type: GOAT_VIZ_VISIBILITY_TYPE,
    visible,
  };
}

export interface ParsedLiveHtmlFenceMeta {
  readonly mode: WidgetDisplayMode;
  readonly title: string | null;
  readonly compact: boolean;
}

/** The fence info string after live-html: the one @goat2/client reader the phone's Markdown uses too. */
export function parseLiveHtmlFenceMeta(meta: string | undefined): ParsedLiveHtmlFenceMeta {
  return parseLiveVisualFenceMeta(meta);
}

/**
 * Rewrites mistaken text foreground `color: var(--muted)` declarations (which paint background surface
 * color onto text, making secondary text invisible in both light & dark themes) to `var(--muted-foreground)`
 * while preserving legitimate surface properties (`background`, `background-color`, `border-color`).
 */
export function rewriteMutedTextColorCss(cssText: string): string {
  if (!cssText) return "";
  return cssText.replace(
    /(^|[{;\s])color\s*:\s*var\(\s*--muted\s*(?:,[^()]*(?:\([^()]*\)[^()]*)*)?\)/gi,
    "$1color:var(--muted-foreground)",
  );
}

/**
 * Strips `@charset`, `@import`, and remote/script `url(...)` references from author `<style>` text
 * (preserving local `#id` SVG fragment refs and `data:image/*`), rewrites mistaken `color: var(--muted)`
 * foregrounds to `var(--muted-foreground)`, and wraps in `@layer goat-user { ... }` so author styles
 * override `@layer goat-reset`/`@layer goat-kit` while `@layer goat-host !important` always wins.
 */
export function sanitizeInlineStyleText(cssText: string): string {
  if (!cssText) return "";
  const out = rewriteMutedTextColorCss(
    cssText
      .replace(/@charset\b[^;]*(?:;|$)/gi, "")
      .replace(/@import\b[^;]*(?:;|$)/gi, "")
      .replace(/url\s*\(\s*(['"]?)\s*(?:(?:https?:)?\/\/|javascript:|vbscript:)[^)]*\1\s*\)/gi, "none"),
  ).trim();
  return out ? `@layer goat-user{${out}}` : "";
}

export interface LiveVisualShellOptions {
  readonly compact?: boolean | undefined;
}

/**
 * True when the current document origin can serve `/live-visual-shell.html` over a dedicated
 * HTTP/custom-scheme route so the sandboxed iframe gets its own CSP (never inheriting parent
 * `script-src 'self'` which blocks inline scripts inside `about:srcdoc` in Chromium/Electron).
 */
export function canLoadLiveVisualShellRoute(): boolean {
  if (typeof window === "undefined") return false;
  const protocol = window.location?.protocol ?? "";
  return protocol !== "" && protocol !== "about:" && protocol !== "file:" && protocol !== "data:";
}

/**
 * Builds the 1-time URL for the static live visual shell (`/live-visual-shell.html`) carrying
 * initial theme tokens in the URL fragment (`#goat-theme=...`) to avoid light/dark flash.
 */
export function buildLiveVisualShellUrl(
  initialTheme?: HtmlRenderTheme,
  options?: LiveVisualShellOptions,
): string {
  const query = options?.compact === true ? "?compact=1" : "";
  const hash = initialTheme ? htmlRenderThemeFragment(initialTheme) : "";
  return `${LIVE_VISUAL_SHELL_PATH}${query}${hash}`;
}
