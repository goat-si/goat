import { HTML_RENDER_MAX_FIT_HEIGHT } from "@goat2/contracts/agentSurface/html";
import {
  GOAT_VIZ_CSP,
  LIVE_VISUAL_HEIGHT_STEP_PX,
  LIVE_VISUAL_READY_MIN_HEIGHT_PX,
  htmlRenderThemeFragment,
  type HtmlRenderTheme,
  type WidgetDisplayMode,
} from "@goat2/client/html-render";
import { parseLiveVisualFenceMeta } from "@goat2/client";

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

/**
 * Monotonic height stepping for streaming live visuals (prevents vertical jitter during streaming,
 * expands cleanly up to `HTML_RENDER_MAX_FIT_HEIGHT`, and snaps to exact content height on `isFinal`).
 */
export function stepLiveVisualHeight(
  currentHeight: number,
  reportedHeight: number,
  isFinal: boolean,
  stepPx: number = LIVE_VISUAL_HEIGHT_STEP_PX,
): number {
  if (!Number.isFinite(reportedHeight) || reportedHeight <= 0) {
    return currentHeight;
  }
  const bounded = Math.min(
    HTML_RENDER_MAX_FIT_HEIGHT,
    Math.max(LIVE_VISUAL_READY_MIN_HEIGHT_PX, Math.ceil(reportedHeight)),
  );
  if (isFinal) {
    return bounded;
  }
  const quantum = Math.max(64, Math.min(80, Math.round(stepPx)));
  const stepped = Math.ceil(bounded / quantum) * quantum;
  return Math.max(currentHeight, stepped);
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
 * Extracts the longest balanced top-level CSS prefix from an unclosed streaming `<style>` body
 * in O(n), tracking `{`/`}` depth, single/double-quoted strings (with `\` escapes), and comments.
 */
export function extractCompleteCssPrefix(cssText: string): string {
  if (!cssText) return "";
  let depth = 0;
  let quote = "";
  let inComment = false;
  let safeEnd = 0;
  for (let i = 0; i < cssText.length; i++) {
    const ch = cssText.charAt(i);
    if (inComment) {
      if (ch === "*" && cssText.charAt(i + 1) === "/") {
        inComment = false;
        i++;
      }
      continue;
    }
    if (quote) {
      if (ch === "\\") {
        i++;
        continue;
      }
      if (ch === quote) quote = "";
      continue;
    }
    if (ch === "/" && cssText.charAt(i + 1) === "*") {
      inComment = true;
      i++;
      continue;
    }
    if (ch === "'" || ch === '"') {
      quote = ch;
      continue;
    }
    if (ch === "{") {
      depth++;
    } else if (ch === "}") {
      if (depth > 0) {
        depth--;
        if (depth === 0) safeEnd = i + 1;
      }
    } else if (ch === ";" && depth === 0) {
      safeEnd = i + 1;
    }
  }
  return safeEnd > 0 ? cssText.slice(0, safeEnd) : "";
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

/**
 * Trims incomplete trailing HTML tag fragments and unclosed `<script>` blocks during streaming,
 * while progressively committing already-balanced top-level CSS rules from an unclosed `<style>` block.
 */
export function trimIncompleteHtmlTail(html: string, isFinal: boolean): string {
  if (isFinal || html.length === 0) return html;
  let out = html;
  let lower = out.toLowerCase();
  const scriptIdx = lower.lastIndexOf("<script");
  if (scriptIdx !== -1 && lower.indexOf("</script", scriptIdx) === -1) {
    out = out.slice(0, scriptIdx);
    lower = out.toLowerCase();
  }
  const styleIdx = lower.lastIndexOf("<style");
  if (styleIdx !== -1 && lower.indexOf("</style", styleIdx) === -1) {
    const gtStyle = out.indexOf(">", styleIdx);
    if (gtStyle === -1) {
      out = out.slice(0, styleIdx);
    } else {
      const completeCss = extractCompleteCssPrefix(out.slice(gtStyle + 1));
      out = completeCss
        ? `${out.slice(0, styleIdx)}<style>${completeCss}</style>`
        : out.slice(0, styleIdx);
    }
    lower = out.toLowerCase();
  }
  const commentIdx = out.lastIndexOf("<!--");
  if (commentIdx !== -1 && out.indexOf("-->", commentIdx + 4) === -1) {
    out = out.slice(0, commentIdx);
  }
  const lastLt = out.lastIndexOf("<");
  const lastGt = out.lastIndexOf(">");
  if (lastLt > lastGt) {
    out = out.slice(0, lastLt);
  }
  return out;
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
