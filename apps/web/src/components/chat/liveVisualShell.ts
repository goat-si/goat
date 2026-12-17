import { HTML_RENDER_MAX_FIT_HEIGHT } from "@goat2/contracts/agentSurface/html";
import {
  GOAT_VIZ_CSP,
  GOAT_VIZ_ERROR_TYPE,
  GOAT_VIZ_HANDSHAKE_TYPE,
  GOAT_VIZ_OPEN_LINK_TYPE,
  GOAT_VIZ_PATCH_TYPE,
  GOAT_VIZ_READY_TYPE,
  GOAT_VIZ_SIZE_TYPE,
  GOAT_VIZ_THEME_TYPE,
  LIVE_VISUAL_HEIGHT_STEP_PX,
  LIVE_VISUAL_READY_MIN_HEIGHT_PX,
  WIDGET_STREAM_MAX_BYTES,
  htmlRenderTheme,
  htmlRenderThemeFragment,
  type HtmlRenderTheme,
  type WidgetDisplayMode,
} from "@goat2/client/html-render";
import { EVENT_CODE_SHORTCUT_KEYS } from "@goat2/client/keybinding-shortcut";
import { parseLiveVisualFenceMeta, SANDBOX_EGRESS_LOCKDOWN_SNIPPET } from "@goat2/client";
import { GOAT_DARK_THEME_COLORS, GOAT_LIGHT_THEME_COLORS } from "../../lib/themePaletteColors.ts";

const HOST_CONTEXT_CHANGED_METHOD = "ui/notifications/host-context-changed";
const OPEN_LINK_METHOD = "ui/open-link";
const SIZE_CHANGED_METHOD = "ui/notifications/size-changed";
const GOAT_SHORTCUTS_METHOD = "goat/notifications/shortcuts";
const GOAT_KEY_DOWN_METHOD = "goat/notifications/keydown";
const GOAT_OPEN_IMAGE_METHOD = "goat/notifications/open-image";
const THEME_FRAGMENT_KEY = "goat-theme";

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

function rootRule(theme: HtmlRenderTheme): string {
  const declarations = Object.entries(theme.variables)
    .map(([name, value]) => `${name}:${value};`)
    .join("");
  return `:root{color-scheme:${theme.appearance};${declarations}}`;
}

/**
 * Dedicated Live-Visual-ONLY layered stylesheet (`@layer goat-host,goat-reset,goat-kit,goat-user;`).
 * Never injected into static `html.render` documents.
 */
export const GOAT_LIVE_VISUAL_KIT_CSS = [
  "@layer goat-host,goat-reset,goat-kit,goat-user;",
  "@layer goat-host{",
  ":root{--hairline-width:1px}",
  "@media (resolution >= 1.5x){:root{--hairline-width:0.5px}}",
  "[hidden],[data-tab-panel][hidden],[role='tabpanel'][hidden]{display:none!important}",
  "#goat-viz-root{container-type:inline-size!important;width:100%!important;min-width:0!important;overflow-y:hidden!important;touch-action:pan-y}",
  "body.goat-fullscreen{background:var(--surface-canvas,var(--background));padding:16px;padding-bottom:calc(16px + env(safe-area-inset-bottom,0px));overflow-y:auto}",
  "body.goat-fullscreen #goat-viz-root{overflow-y:visible!important;touch-action:auto}",
  ":where(:focus-visible){outline:2px solid var(--ring)}:focus-visible{outline-width:2px!important;outline-offset:-2px!important}",
  "html[data-high-contrast='true']{--muted-foreground:#2e2e2e;--border:#bdbdbd;--input:#8f8f8f}",
  "html.dark[data-high-contrast='true']{--foreground:#ffffff;--muted-foreground:#d6d6d6;--border:rgba(255,255,255,0.26);--input:rgba(255,255,255,0.34)}",
  "[data-goat-tab-streaming='1']::after{content:''!important;display:inline-block!important;width:6px!important;height:6px!important;border-radius:999px!important;background:var(--accent)!important;animation:goat-tab-pulse 1.1s ease-in-out infinite!important}",
  "@keyframes goat-tab-pulse{0%,100%{opacity:0.35;transform:scale(0.85)}50%{opacity:1;transform:scale(1)}}",
  "[data-goat-stream-enter]{animation:goat-viz-enter 140ms ease-out}",
  "@keyframes goat-viz-enter{from{opacity:0}to{opacity:1}}",
  "#goat-viz-tooltip{position:fixed!important;z-index:9999!important;pointer-events:none!important;max-width:260px;padding:5px 8px;font-size:12px;line-height:1.35;color:var(--popover-foreground);background:var(--surface-overlay,var(--popover));border:var(--hairline-width,1px) solid var(--border);border-radius:6px;display:none}",
  "html[data-reduced-motion='true'] *,html[data-reduced-motion='true'] *::before,html[data-reduced-motion='true'] *::after{animation-duration:0.001ms!important;animation-iteration-count:1!important;transition-duration:0.001ms!important;scroll-behavior:auto!important}",
  "html[data-reduced-motion='true'] [data-goat-tab-streaming='1']::after{animation:none!important;opacity:1!important;transform:none!important}",
  "html[data-goat-paused='true'] *,html[data-goat-paused='true'] *::before,html[data-goat-paused='true'] *::after{animation-play-state:paused!important}",
  "@media (prefers-reduced-motion:reduce){*,*::before,*::after{animation-duration:0.001ms!important;animation-iteration-count:1!important;transition-duration:0.001ms!important;scroll-behavior:auto!important}[data-goat-tab-streaming='1']::after{animation:none!important;opacity:1!important;transform:none!important}}",
  "}",
  "@layer goat-reset{",
  "*,*::before,*::after{box-sizing:border-box}",
  "html{background:transparent;color:var(--foreground);font-family:var(--font-sans);font-size:max(12px,calc(14px * var(--goat-font-scale,1)));line-height:1.5;-webkit-font-smoothing:antialiased;-webkit-text-size-adjust:100%;scrollbar-width:none}",
  "html::-webkit-scrollbar{display:none}",
  "body{margin:0;padding:0;background:transparent;color:var(--foreground);overflow-x:hidden}",
  "code,kbd,pre,samp{font-family:var(--font-mono)}",
  ":where(img:not(a[href] img,button img)){cursor:zoom-in;max-width:100%;height:auto}",
  "input,select,textarea{font-family:inherit;font-size:13px;color:var(--foreground);background:var(--surface-card,var(--card));border:var(--hairline-width,1px) solid var(--input);border-radius:calc(var(--radius) - 3px);padding:5px 8px}",
  "table{width:100%;border-collapse:collapse;font-size:13px;font-variant-numeric:tabular-nums}",
  // Korean cells keep whole words (Hangul otherwise breaks between syllables and a squeezed column stacks one per line).
  "th,td{padding:7px 10px;border-bottom:var(--hairline-width,1px) solid var(--border);text-align:left;white-space:normal;word-break:keep-all;overflow-wrap:break-word}",
  "th{font-size:12px;font-weight:600;color:var(--muted-foreground);background:var(--surface-code-well,var(--muted))}",
  "svg,canvas{max-width:100%;display:block}",
  "h1,h2,h3,h4{margin:0 0 8px;font-weight:600;line-height:1.25;letter-spacing:-0.02em;text-wrap:balance;word-break:keep-all}",
  "h1{font-size:1.35rem}h2{font-size:1.12rem}h3{font-size:max(12px,0.98rem)}h4{font-size:max(12px,0.9rem)}",
  "strong,b{font-weight:600}",
  "p{margin:0 0 8px;max-width:65ch;line-height:1.65;letter-spacing:0;word-break:keep-all;overflow-wrap:break-word}",
  "small{font-size:max(12px,0.857rem);color:var(--muted-foreground)}",
  "hr{border:0;border-top:var(--hairline-width,1px) solid var(--border);margin:12px 0}",
  "a{color:var(--accent);text-decoration:underline;text-underline-offset:2px}",
  "ul,ol{margin:0 0 10px;padding-left:20px;line-height:1.65}li+li{margin-top:3px}",
  "code{font-size:max(12px,0.86em);padding:1px 5px;border-radius:6px;background:var(--surface-code-well,var(--code-background,var(--muted)));border:var(--hairline-width,1px) solid var(--border)}",
  "pre{margin:0 0 10px;padding:10px 12px;border-radius:calc(var(--radius) - 2px);background:var(--surface-code-well,var(--code-background,var(--muted)));color:var(--code-foreground,var(--foreground));border:var(--hairline-width,1px) solid var(--border);overflow-x:auto;font-size:12px;line-height:1.55}",
  "pre code{padding:0;border:0;background:transparent}",
  "blockquote{margin:0 0 10px;padding:9px 12px;border:var(--hairline-width,1px) solid var(--border);border-radius:calc(var(--radius) - 2px);background:var(--surface-code-well,var(--muted));color:var(--foreground);line-height:1.65}",
  "button{display:inline-flex;align-items:center;justify-content:center;gap:6px;padding:6px 10px;font:inherit;font-size:12px;font-weight:500;line-height:1.2;color:var(--foreground);background:var(--surface-card,var(--card));border:var(--hairline-width,1px) solid var(--border);border-radius:calc(var(--radius) - 2px);cursor:pointer}",
  "button:hover:not(:disabled){background:var(--accent-surface)}",
  "button:disabled{opacity:0.5;cursor:not-allowed}",
  "tbody tr:hover{background:var(--accent-surface)}",
  "dl{margin:0 0 10px;display:grid;gap:4px}dt{font-size:12px;color:var(--muted-foreground);word-break:keep-all}dd{margin:0 0 6px;font-variant-numeric:tabular-nums}",
  "details{border:var(--hairline-width,1px) solid var(--border);border-radius:calc(var(--radius) - 2px);background:var(--surface-card,var(--card));padding:8px 12px}summary{cursor:pointer;font-weight:600;word-break:keep-all}",
  "}",
  "@layer goat-kit{",
  ".viz-grid,.stat-grid{display:grid;gap:10px;grid-template-columns:repeat(auto-fit,minmax(min(100%,144px),1fr))}",
  ".card,.stat-card{background:var(--surface-card,var(--card));color:var(--card-foreground);border:var(--hairline-width,1px) solid var(--border);border-radius:var(--radius);padding:12px 14px;min-width:0}",
  ".viz-stat,.stat-card{display:flex;flex-direction:column;gap:4px;min-width:0;font-variant-numeric:tabular-nums}",
  ".stat-card dl{margin:0;display:flex;flex-direction:column;gap:4px}",
  ".stat-card dt,.viz-stat-label,.stat-label{margin:0;font-size:12px;color:var(--muted-foreground);word-break:keep-all}",
  ".stat-card dd,.viz-stat-value,.stat-value{margin:0;font-size:clamp(1.2rem,3.5vw,1.65rem);font-weight:600;line-height:1.2;letter-spacing:-0.02em;font-variant-numeric:tabular-nums}",
  ".viz-stat-delta,.stat-delta{display:inline-flex;align-items:center;gap:4px;font-size:12px;font-weight:500;font-variant-numeric:tabular-nums;padding:1px 7px;border-radius:999px;border:0;width:fit-content;background:var(--surface-code-well,var(--muted));color:var(--muted-foreground)}",
  ".stat-delta.up{color:var(--success-foreground);background:color-mix(in srgb,var(--success) 10%,var(--surface-card,var(--card)))}",
  ".stat-delta.down{color:var(--destructive-foreground);background:var(--destructive-surface)}",
  ".stat-delta.flat{color:var(--muted-foreground)}",
  ".bar-list{display:flex;flex-direction:column;gap:8px;min-width:0}",
  ".bar-row{display:flex;flex-direction:column;gap:4px;min-width:0}",
  ".bar-head{display:flex;align-items:baseline;justify-content:space-between;gap:8px;font-size:12px}",
  ".bar-label{color:var(--foreground);font-weight:500;word-break:keep-all;min-width:0}",
  ".bar-value{color:var(--muted-foreground);font-variant-numeric:tabular-nums;white-space:nowrap}",
  ".bar-track{width:100%;height:8px;border-radius:999px;background:var(--surface-code-well,var(--muted));border:var(--hairline-width,1px) solid var(--border);overflow:hidden}",
  ".bar-fill{height:100%;border-radius:999px;background:var(--chart-1);transition:transform 180ms ease-out}",
  ".bar-fill.ok{background:var(--success)}",
  ".bar-fill.warn{background:var(--warning)}",
  ".bar-fill.err{background:var(--destructive)}",
  ".bar-fill.accent{background:var(--accent)}",
  ".split-2,.diff-grid{display:grid;gap:10px;grid-template-columns:repeat(2,minmax(0,1fr));min-width:0}",
  ".split-3{display:grid;gap:10px;grid-template-columns:repeat(3,minmax(0,1fr));min-width:0}",
  ".split-2>*,.split-3>*,.diff-grid>*{min-inline-size:0}",
  "@container (max-width:480px){.split-2,.split-3,.diff-grid{grid-template-columns:1fr}}",
  ".stepper{list-style:none;margin:0;padding:0;display:flex;flex-direction:column;gap:8px;min-width:0}",
  ".step{display:flex;align-items:flex-start;gap:10px;padding:8px 10px;border:var(--hairline-width,1px) solid var(--border);border-radius:calc(var(--radius) - 2px);background:var(--surface-card,var(--card));min-width:0}",
  ".step-dot{width:8px;height:8px;margin-top:6px;flex:0 0 auto;border-radius:999px;background:var(--border)}",
  ".step.done .step-dot{background:var(--success)}",
  ".step.active .step-dot{background:var(--accent)}",
  ".step-body{display:flex;flex-direction:column;gap:2px;min-width:0}",
  ".step-title{font-size:13px;font-weight:600;color:var(--foreground);word-break:keep-all}",
  ".step-desc{font-size:12px;color:var(--muted-foreground)}",
  ".callout{padding:10px 12px;border:var(--hairline-width,1px) solid var(--border);border-radius:calc(var(--radius) - 2px);background:var(--surface-code-well,var(--muted));color:var(--foreground);font-size:13px;line-height:1.65;min-width:0}",
  ".callout-info{background:color-mix(in srgb,var(--info) 8%,var(--surface-code-well,var(--card)));border-color:color-mix(in srgb,var(--info) 26%,var(--border));color:var(--foreground)}",
  ".callout-warn{background:var(--warning-surface);border-color:color-mix(in srgb,var(--warning) 32%,var(--border));color:var(--warning-foreground)}",
  ".callout-ok{background:color-mix(in srgb,var(--success) 8%,var(--surface-code-well,var(--card)));border-color:color-mix(in srgb,var(--success) 26%,var(--border));color:var(--success-foreground)}",
  ".callout-err{background:var(--destructive-surface);border-color:color-mix(in srgb,var(--destructive) 32%,var(--border));color:var(--destructive-foreground)}",
  ".badge,.pill{display:inline-flex;align-items:center;gap:4px;padding:2px 8px;border-radius:999px;border:0;width:fit-content;background:var(--surface-code-well,var(--muted));color:var(--foreground);font-size:12px;font-weight:500;line-height:1.35;font-variant-numeric:tabular-nums;white-space:nowrap}",
  ".badge-ok,.pill-ok{color:var(--success-foreground);background:color-mix(in srgb,var(--success) 10%,var(--surface-card,var(--card)))}",
  ".badge-warn,.pill-warn{color:var(--warning-foreground);background:var(--warning-surface)}",
  ".badge-err,.pill-err{color:var(--destructive-foreground);background:var(--destructive-surface)}",
  ".badge-info,.pill-info{color:var(--info-foreground);background:color-mix(in srgb,var(--info) 10%,var(--surface-card,var(--card)))}",
  ".badge-accent,.pill-accent{color:var(--accent);background:color-mix(in srgb,var(--accent) 10%,var(--surface-card,var(--card)))}",
  "details.accordion{padding:0;border:var(--hairline-width,1px) solid var(--border);border-radius:calc(var(--radius) - 2px);background:var(--surface-card,var(--card));min-width:0}",
  "details.accordion+details.accordion{margin-top:6px}",
  "details.accordion>summary{list-style:none;display:flex;align-items:center;justify-content:space-between;gap:8px;padding:9px 12px;font-size:13px;font-weight:600;color:var(--foreground);cursor:pointer;word-break:keep-all}",
  "details.accordion>summary::-webkit-details-marker{display:none}",
  "details.accordion>summary::after{content:'';width:7px;height:7px;border-right:1.5px solid var(--muted-foreground);border-bottom:1.5px solid var(--muted-foreground);transform:rotate(-45deg);transition:transform 140ms ease-out;flex:0 0 auto}",
  "details.accordion[open]>summary::after{transform:rotate(45deg)}",
  "details.accordion>*:not(summary){padding:0 12px 10px}",
  ".viz-row{display:flex;flex-wrap:wrap;align-items:center;gap:8px;min-width:0}",
  ".viz-controls{display:flex;flex-wrap:wrap;align-items:center;gap:6px;margin-bottom:10px}",
  ".btn{display:inline-flex;align-items:center;justify-content:center;gap:6px;padding:6px 10px;font-size:12px;font-weight:500;line-height:1.2;color:var(--foreground);background:var(--surface-card,var(--card));border:var(--hairline-width,1px) solid var(--border);border-radius:calc(var(--radius) - 2px);cursor:pointer;text-decoration:none}",
  ".btn:hover:not(:disabled){background:var(--accent-surface)}",
  ".btn:disabled{opacity:0.5;cursor:not-allowed}",
  ".btn-primary{background:var(--primary);color:var(--primary-foreground);border-color:var(--primary)}",
  ".btn-primary:hover:not(:disabled){opacity:0.9}",
  ".nav.nav-pills,[role='tablist'],.segmented{display:inline-flex;flex-wrap:wrap;gap:4px;padding:3px;background:var(--surface-code-well,var(--muted));border:var(--hairline-width,1px) solid var(--border);border-radius:var(--radius);width:fit-content;max-width:100%}",
  ".nav.nav-pills button,.nav.nav-pills [role='tab'],[role='tablist'] [role='tab'],.segmented button,.segmented label{padding:5px 10px;font-size:12px;font-weight:500;color:var(--muted-foreground);background:transparent;border:var(--hairline-width,1px) solid transparent;border-radius:calc(var(--radius) - 3px);cursor:pointer;display:inline-flex;align-items:center;gap:6px}",
  ".nav.nav-pills [aria-selected='true'],.nav.nav-pills .active,[role='tablist'] [role='tab'][aria-selected='true'],[role='tablist'] [role='tab'].active,.segmented [aria-selected='true'],.segmented .active,.segmented input[type='radio']:checked+label{background:var(--surface-card-raised,var(--card));color:var(--foreground);border-color:var(--border);font-weight:600}",
  ".segmented input[type='radio']{position:absolute;opacity:0;pointer-events:none}",
  ".viz-table-wrap,.viz-scroll-x{width:100%;max-width:100%;overflow-x:auto;-webkit-overflow-scrolling:touch;touch-action:pan-x pan-y}",
  ".table{width:100%;border-collapse:collapse;font-size:13px;font-variant-numeric:tabular-nums}",
  ".table th,.table td{padding:7px 10px;border-bottom:var(--hairline-width,1px) solid var(--border);text-align:left}",
  ".table th{font-size:12px;font-weight:600;color:var(--muted-foreground);background:var(--surface-code-well,var(--muted))}",
  ".viz-table-wrap thead th{position:sticky;top:0;z-index:1;background:var(--surface-code-well,var(--muted))}",
  ".table tbody tr:hover{background:var(--accent-surface)}",
  ".table .num,table .num{text-align:right;font-variant-numeric:tabular-nums}",
  ".density-compact,#goat-viz-root[data-density='compact']{font-size:max(12px,0.92em)}",
  ".density-compact .card,.density-compact .stat-card,#goat-viz-root[data-density='compact'] .card,#goat-viz-root[data-density='compact'] .stat-card{padding:8px 10px}",
  ".density-compact .viz-grid,.density-compact .stat-grid,.density-compact .split-2,.density-compact .split-3,.density-compact .diff-grid,#goat-viz-root[data-density='compact'] .viz-grid,#goat-viz-root[data-density='compact'] .stat-grid,#goat-viz-root[data-density='compact'] .split-2,#goat-viz-root[data-density='compact'] .split-3,#goat-viz-root[data-density='compact'] .diff-grid{gap:6px}",
  ".density-compact .table th,.density-compact .table td,#goat-viz-root[data-density='compact'] .table th,#goat-viz-root[data-density='compact'] .table td{padding:4px 8px}",
  ".viz-editorial{line-height:1.65}",
  ".viz-editorial h1,.viz-editorial h2{font-weight:600;letter-spacing:-0.025em}",
  ".viz-console{font-variant-numeric:tabular-nums}",
  ".viz-console .stat-value,.viz-console .bar-value,.viz-console td{font-family:var(--font-mono)}",
  "@media (pointer:coarse){.btn,.nav.nav-pills button,.nav.nav-pills [role='tab'],[role='tablist'] [role='tab'],.segmented button,.segmented label,details.accordion>summary,input,select{min-height:44px;min-width:44px}input,select,textarea{font-size:max(16px,1rem)}}",
  "}",
].join("");

const DEFAULT_DARK_THEME = htmlRenderTheme(GOAT_DARK_THEME_COLORS, "dark");
const DEFAULT_LIGHT_THEME = htmlRenderTheme(GOAT_LIGHT_THEME_COLORS, "light");
const DEFAULT_THEME_VARS_CSS = `${rootRule(DEFAULT_DARK_THEME)}@media (prefers-color-scheme: light){${rootRule(DEFAULT_LIGHT_THEME)}}`;

/**
 * Dedicated Live-Visual-ONLY bootstrap script (zero impact on static `html.render` documents).
 */
const GOAT_LIVE_VISUAL_BOOTSTRAP_SCRIPT = [
  SANDBOX_EGRESS_LOCKDOWN_SNIPPET,
  '(function(){"use strict";',
  'var RApply=Reflect.apply,ObjCreate=Object.create,ObjDefProp=Object.defineProperty,ObjGetDesc=Object.getOwnPropertyDescriptor,HasOwn=Object.prototype.hasOwnProperty,JsonStr=JSON.stringify;',
  'var MP=typeof MessagePort!=="undefined"?MessagePort.prototype:null,mpPost=MP&&MP.postMessage,mpAdd=MP&&MP.addEventListener,mpStart=MP&&MP.start;',
  'var ME=typeof MessageEvent!=="undefined"?MessageEvent.prototype:null,meData=ME?ObjGetDesc(ME,"data"):null,mePorts=ME?ObjGetDesc(ME,"ports"):null,meSource=ME?ObjGetDesc(ME,"source"):null;',
  'var getData=meData&&meData.get?function(e){return RApply(meData.get,e,[]);}:function(e){return e.data;};',
  'var getPorts=mePorts&&mePorts.get?function(e){return RApply(mePorts.get,e,[]);}:function(e){return e.ports;};',
  'var getSource=meSource&&meSource.get?function(e){return RApply(meSource.get,e,[]);}:function(e){return e.source;};',
  'var rnBridge=window.ReactNativeWebView,rnPost=rnBridge&&typeof rnBridge.postMessage==="function"?rnBridge.postMessage:null;if(rnBridge){try{delete window.ReactNativeWebView;}catch(_e){}try{ObjDefProp(window,"ReactNativeWebView",{value:undefined,writable:false,configurable:false});}catch(_e){}}',
  'var NP=typeof Node!=="undefined"?Node.prototype:null,EP=typeof Element!=="undefined"?Element.prototype:null,AP=typeof Attr!=="undefined"?Attr.prototype:null;',
  'function bindGet(P,k){var d=P?ObjGetDesc(P,k):null;return d&&d.get?function(o){return RApply(d.get,o,[]);}:function(o){return o[k];};}',
  'var gNodeType=bindGet(NP,"nodeType"),gNodeVal=bindGet(NP,"nodeValue"),gChildNodes=bindGet(NP,"childNodes"),gParentNode=bindGet(NP,"parentNode"),gLastChild=bindGet(NP,"lastChild");',
  'var mAppend=NP&&NP.appendChild,mReplace=NP&&NP.replaceChild,mRemove=NP&&NP.removeChild;',
  'var gTagName=bindGet(EP,"tagName"),gNsUri=bindGet(EP,"namespaceURI"),gAttrs=bindGet(EP,"attributes");',
  'var mGetAttr=EP&&EP.getAttribute,mGetAttrNS=EP&&EP.getAttributeNS,mSetAttr=EP&&EP.setAttribute,mSetAttrNS=EP&&EP.setAttributeNS,mHasAttr=EP&&EP.hasAttribute,mHasAttrNS=EP&&EP.hasAttributeNS,mRemAttr=EP&&EP.removeAttribute,mRemAttrNS=EP&&EP.removeAttributeNS;',
  'var gAttrName=bindGet(AP,"name"),gAttrLocal=bindGet(AP,"localName"),gAttrNs=bindGet(AP,"namespaceURI"),gAttrVal=bindGet(AP,"value");',
  'function aGet(el,n){return mGetAttr?RApply(mGetAttr,el,[n]):el.getAttribute(n);}function aSet(el,n,v){return mSetAttr?RApply(mSetAttr,el,[n,v]):el.setAttribute(n,v);}function aHas(el,n){return mHasAttr?RApply(mHasAttr,el,[n]):el.hasAttribute(n);}function aRem(el,n){return mRemAttr?RApply(mRemAttr,el,[n]):el.removeAttribute(n);}',
  'function aGetNS(el,ns,l){return mGetAttrNS?RApply(mGetAttrNS,el,[ns,l]):el.getAttributeNS(ns,l);}function aSetNS(el,ns,n,v){return mSetAttrNS?RApply(mSetAttrNS,el,[ns,n,v]):el.setAttributeNS(ns,n,v);}function aHasNS(el,ns,l){return mHasAttrNS?RApply(mHasAttrNS,el,[ns,l]):el.hasAttributeNS(ns,l);}function aRemNS(el,ns,l){return mRemAttrNS?RApply(mRemAttrNS,el,[ns,l]):el.removeAttributeNS(ns,l);}',
  'function nAppend(p,c){return mAppend?RApply(mAppend,p,[c]):p.appendChild(c);}function nReplace(p,n,o){return mReplace?RApply(mReplace,p,[n,o]):p.replaceChild(n,o);}function nRemove(p,c){return mRemove?RApply(mRemove,p,[c]):p.removeChild(c);}',
  'function nullObj(src){var out=ObjCreate(null);for(var k in src){if(RApply(HasOwn,src,[k])&&src[k]!==undefined)out[k]=src[k];}return out;}',
  `var styleEl=document.getElementById("goat-theme"),vizRoot=document.getElementById("goat-viz-root"),isCompactSearch=/[?&]compact=1(?:&|$)/.test(location.search||""),codeMap=${JSON.stringify(EVENT_CODE_SHORTCUT_KEYS)};`,
  "function getVizRoot(){if(!vizRoot)vizRoot=document.getElementById('goat-viz-root');if(vizRoot&&isCompactSearch&&!aHas(vizRoot,'data-density'))aSet(vizRoot,'data-density','compact');return vizRoot||document.body;}",
  "var hostPort=null,readySent=false,lastSeq=-1,finalReported=false,lastReportedH=0,reportTimes=[],uniqueHeights=new Set(),frozenUntil=0,lastVpH=window.innerHeight||0,vhLoopCount=0,measureRaf=0,shortcuts=[],blockedShortcuts=[],linkSeq=0,userPinnedTabs=ObjCreate(null),defaultTabs=ObjCreate(null);",
  'var nativeRaf=typeof window.requestAnimationFrame==="function"?window.requestAnimationFrame.bind(window):null,nativeCaf=typeof window.cancelAnimationFrame==="function"?window.cancelAnimationFrame.bind(window):null,nativeSetInterval=typeof window.setInterval==="function"?window.setInterval.bind(window):null;',
  'var hostVis=true,docVis=document.visibilityState!=="hidden",vizPaused=false,rafSeq=1,pausedRafs=[],liveRafs=ObjCreate(null);',
  'function flushPausedRafs(){if(vizPaused||pausedRafs.length===0||!nativeRaf)return;var batch=pausedRafs.splice(0,pausedRafs.length);for(var i=0;i<batch.length;i++){(function(en){liveRafs[en.id]=nativeRaf(function(ts){delete liveRafs[en.id];if(vizPaused){pausedRafs.push(en);return;}en.cb(ts);});})(batch[i]);}}',
  'function syncVizPause(){var next=!(hostVis&&docVis);if(next===vizPaused)return;vizPaused=next;if(document.documentElement){if(vizPaused)aSet(document.documentElement,"data-goat-paused","true");else aRem(document.documentElement,"data-goat-paused");}if(!vizPaused)flushPausedRafs();}',
  'function applyVisibility(v){hostVis=v!==false;syncVizPause();}',
  'if(nativeRaf&&nativeCaf){window.requestAnimationFrame=function(cb){if(typeof cb!=="function")return 0;var id=++rafSeq,en={id:id,cb:cb};if(vizPaused){pausedRafs.push(en);return id;}liveRafs[id]=nativeRaf(function(ts){delete liveRafs[id];if(vizPaused){pausedRafs.push(en);return;}cb(ts);});return id;};window.cancelAnimationFrame=function(id){if(liveRafs[id]!==undefined){nativeCaf(liveRafs[id]);delete liveRafs[id];}for(var i=pausedRafs.length-1;i>=0;i--){if(pausedRafs[i].id===id)pausedRafs.splice(i,1);}};}',
  'if(nativeSetInterval){window.setInterval=function(fn,ms){if(typeof fn!=="function"){return RApply(nativeSetInterval,window,arguments);}var args=Array.prototype.slice.call(arguments,2);return nativeSetInterval(function(){if(vizPaused)return;fn.apply(window,args);},ms);};}',
  'if(document.addEventListener){document.addEventListener("visibilitychange",function(){docVis=document.visibilityState!=="hidden";syncVizPause();});}',
  'function sendHost(raw){var m=nullObj(raw);if(hostPort&&mpPost){try{RApply(mpPost,hostPort,[m]);return;}catch(_e){}}if(rnBridge&&rnPost){try{RApply(rnPost,rnBridge,[RApply(JsonStr,null,[m])]);return;}catch(_e){}}if(window.parent&&window.parent!==window){try{window.parent.postMessage(m,"*");}catch(_e){}}}',
  'function parseCssRgb(c){if(typeof c!=="string")return null;var s=c.trim();if(s.charAt(0)==="#"){var h=s.slice(1);if(h.length===3)h=h[0]+h[0]+h[1]+h[1]+h[2]+h[2];if(/^[0-9a-f]{6}$/i.test(h))return [parseInt(h.slice(0,2),16),parseInt(h.slice(2,4),16),parseInt(h.slice(4,6),16)];return null;}var m=/^rgba?\\(\\s*([0-9.]+)\\s*[,\\s]\\s*([0-9.]+)\\s*[,\\s]\\s*([0-9.]+)/i.exec(s);return m?[Number(m[1]),Number(m[2]),Number(m[3])]:null;}',
  'function relLum(rgb){var out=0,w=[0.2126,0.7152,0.0722];for(var i=0;i<3;i++){var n=Math.max(0,Math.min(255,rgb[i]))/255;out+=w[i]*(n<=0.03928?n/12.92:Math.pow((n+0.055)/1.055,2.4));}return out;}',
  'function contrastRatio(a,b){var la=relLum(a),lb=relLum(b);return (Math.max(la,lb)+0.05)/(Math.min(la,lb)+0.05);}',
  'function applyTheme(t){if(!t||typeof t!=="object")return;var mode=t.mode==="light"||t.appearance==="light"?"light":"dark",rawVars=t.tokens||t.variables||(t.styles&&t.styles.variables),hc=t.highContrast===true,rm=t.reducedMotion===true,fs=typeof t.fontScale==="number"&&isFinite(t.fontScale)?Math.min(1.35,Math.max(0.85,t.fontScale)):1,docEl=document.documentElement;if(docEl){docEl.classList.toggle("dark",mode==="dark");docEl.classList.toggle("light",mode==="light");aSet(docEl,"data-theme",mode);if(hc)aSet(docEl,"data-high-contrast","true");else aRem(docEl,"data-high-contrast");if(rm)aSet(docEl,"data-reduced-motion","true");else aRem(docEl,"data-reduced-motion");}if(typeof t.fullscreen==="boolean"&&document.body){document.body.classList.toggle("goat-fullscreen",t.fullscreen);}var vars=rawVars&&typeof rawVars==="object"?nullObj(rawVars):null;if(vars){var bgRgb=parseCssRgb(vars["--card"])||parseCssRgb(vars["--background"])||(mode==="light"?[255,255,255]:[24,24,24]);var mfRgb=parseCssRgb(vars["--muted-foreground"]);if(!vars["--muted-foreground"]||(mfRgb&&contrastRatio(mfRgb,bgRgb)<4.5)){vars["--muted-foreground"]=mode==="light"?"#525258":"#b4b4bc";}if(!vars["--card-foreground"]){vars["--card-foreground"]=vars["--foreground"]||(mode==="light"?"#0d0d0d":"#ececec");}}if(styleEl&&vars){var css=":root{color-scheme:"+mode+";--goat-font-scale:"+fs+";";for(var k in vars){if(RApply(HasOwn,vars,[k])&&/^--[a-z0-9-]+$/.test(k))css+=k+":"+String(vars[k]).replace(/[;{}<>]/g,"")+";";}styleEl.textContent=css+"}";}try{window.dispatchEvent(new CustomEvent("themechange",{detail:{mode:mode,highContrast:hc,reducedMotion:rm,fontScale:fs,tokens:vars||{}}}));}catch(_e){}}',
  `try{var hm=/[#&]${THEME_FRAGMENT_KEY}=([^&]*)/.exec(location.hash||"");if(hm){applyTheme(JSON.parse(decodeURIComponent(hm[1])));if(history&&history.replaceState)history.replaceState(history.state,"",location.pathname+location.search);}}catch(_e){}`,
  'function extractCompleteCssPrefix(css){if(typeof css!=="string"||!css)return "";var d=0,q="",c=false,end=0;for(var i=0;i<css.length;i++){var ch=css.charAt(i);if(c){if(ch==="*"&&css.charAt(i+1)==="/"){c=false;i++;}continue;}if(q){if(ch==="\\\\"){i++;continue;}if(ch===q)q="";continue;}if(ch==="/"&&css.charAt(i+1)==="*"){c=true;i++;continue;}if(ch==="\'"||ch==="\\""){q=ch;continue;}if(ch==="{"){d++;}else if(ch==="}"){if(d>0){d--;if(d===0)end=i+1;}}else if(ch===";"&&d===0){end=i+1;}}return end>0?css.slice(0,end):"";}',
  'function trimUnclosed(html,fin){if(fin||!html)return html||"";var out=html,low=out.toLowerCase();var scIdx=low.lastIndexOf("<script");if(scIdx!==-1&&low.indexOf("</script",scIdx)===-1){out=out.slice(0,scIdx);low=out.toLowerCase();}var stIdx=low.lastIndexOf("<style");if(stIdx!==-1&&low.indexOf("</style",stIdx)===-1){var gtSt=out.indexOf(">",stIdx);if(gtSt===-1){out=out.slice(0,stIdx);}else{var okCss=extractCompleteCssPrefix(out.slice(gtSt+1));out=okCss?out.slice(0,stIdx)+"<style>"+okCss+"</style>":out.slice(0,stIdx);}low=out.toLowerCase();}var cmIdx=out.lastIndexOf("<!--");if(cmIdx!==-1&&out.indexOf("-->",cmIdx+4)===-1)out=out.slice(0,cmIdx);var lt=out.lastIndexOf("<"),gt=out.lastIndexOf(">");if(lt>gt)out=out.slice(0,lt);return out;}',
  'function isUnsafeUrl(name,val){var clean=val.replace(/[\\u0000-\\u0020]+/g,"").toLowerCase();if(!/^(?:javascript|vbscript|data):/i.test(clean))return false;if((name==="src"||name==="xlink:href")&&/^data:image\\/(?:png|jpeg|jpg|gif|webp|avif|bmp|x-icon);/i.test(clean))return false;return true;}',
  'function isDeclarativeTab(el){return Boolean(el&&(aHas(el,"data-tab-target")||(aGet(el,"role")==="tab"&&aHas(el,"aria-controls"))));}',
  'function fixMutedTextCss(css){return css.replace(/(^|[{;\\s])color\\s*:\\s*var\\(\\s*--muted\\s*(?:,[^()]*(?:\\([^()]*\\)[^()]*)*)?\\)/gi,"$1color:var(--muted-foreground)");}',
  'function sanitizeStyleText(css){if(typeof css!=="string"||!css)return "";var out=fixMutedTextCss(css.replace(/@charset\\b[^;]*(?:;|$)/gi,"").replace(/@import\\b[^;]*(?:;|$)/gi,"").replace(/url\\s*\\(\\s*([\'"]?)\\s*(?:(?:https?:)?\\/\\/|javascript:|vbscript:)[^)]*\\1\\s*\\)/gi,"none")).trim();return out?"@layer goat-user{"+out+"}":"";}',
  'function stripPartialAttrs(el,fin){if(!el||gNodeType(el)!==1)return;var tagUp=String(gTagName(el)||"").toUpperCase();var attrs=gAttrs(el);if(attrs){for(var i=attrs.length-1;i>=0;i--){var a=attrs[i],n=gAttrName(a).toLowerCase(),ns=gAttrNs(a),loc=gAttrLocal(a),v=gAttrVal(a)||"";var stripEvent=!fin&&n.indexOf("on")===0;if(stripEvent||n==="srcdoc"||((n==="href"||n==="src"||n==="action"||n==="formaction"||n==="xlink:href")&&isUnsafeUrl(n,v))){if(ns)aRemNS(el,ns,loc);else aRem(el,gAttrName(a));}else if(n==="style"&&/var\\(\\s*--muted\\b/i.test(v)){var fixedStyle=fixMutedTextCss(v);if(fixedStyle!==v)aSet(el,gAttrName(a),fixedStyle);}else if(n==="fill"&&(tagUp==="TEXT"||tagUp==="TSPAN")&&/^\\s*var\\(\\s*--muted\\s*(?:,[^)]*)?\\)\\s*$/i.test(v)){aSet(el,gAttrName(a),"var(--muted-foreground)");}}}if(!fin){var tag=tagUp;if(tag==="BUTTON"||tag==="INPUT"||tag==="SELECT"||tag==="TEXTAREA"){if(!isDeclarativeTab(el)&&!aHas(el,"disabled")){aSet(el,"disabled","");aSet(el,"data-goat-stream-disabled","1");}}else if(tag==="A"){aSet(el,"aria-disabled","true");aSet(el,"data-goat-stream-disabled","1");}if(aHas(el,"contenteditable")){aSet(el,"data-goat-stream-ce",aGet(el,"contenteditable")||"");aSet(el,"contenteditable","false");}}var kids=gChildNodes(el);for(var j=0;j<kids.length;j++){if(gNodeType(kids[j])===1)stripPartialAttrs(kids[j],fin);}}',
  'function unlockControls(root){if(!root||!root.querySelectorAll)return;var dis=root.querySelectorAll("[data-goat-stream-disabled]");for(var i=0;i<dis.length;i++){var n=dis[i];aRem(n,"data-goat-stream-disabled");if(String(gTagName(n)||"").toUpperCase()==="A")aRem(n,"aria-disabled");else aRem(n,"disabled");}var ces=root.querySelectorAll("[data-goat-stream-ce]");for(var k=0;k<ces.length;k++){var c=ces[k],o=aGet(c,"data-goat-stream-ce");aRem(c,"data-goat-stream-ce");if(o!==null)aSet(c,"contenteditable",o);}}',
  'function syncNode(cur,next,fin){var nt=gNodeType(cur);if(nt!==gNodeType(next))return false;if(nt===3||nt===8){var nv=gNodeVal(next);if(gNodeVal(cur)!==nv)cur.nodeValue=nv;return true;}if(nt!==1||gTagName(cur)!==gTagName(next)||gNsUri(cur)!==gNsUri(next))return false;var cAttrs=gAttrs(cur),nAttrs=gAttrs(next);for(var i=cAttrs.length-1;i>=0;i--){var ca=cAttrs[i],cn=gAttrName(ca),cns=gAttrNs(ca),cloc=gAttrLocal(ca);if(cn==="data-goat-stream-enter")continue;if(cns?!aHasNS(next,cns,cloc):!aHas(next,cn)){if(cns)aRemNS(cur,cns,cloc);else aRem(cur,cn);}}for(var j=0;j<nAttrs.length;j++){var na=nAttrs[j],nn=gAttrName(na),nns=gAttrNs(na),nloc=gAttrLocal(na),nval=gAttrVal(na);if(nns){if(aGetNS(cur,nns,nloc)!==nval)aSetNS(cur,nns,nn,nval);}else{if(aGet(cur,nn)!==nval)aSet(cur,nn,nval);}}syncChildren(cur,next,fin);return true;}',
  'function syncChildren(target,source,fin){var src=Array.prototype.slice.call(gChildNodes(source)),tKids=gChildNodes(target);for(var i=0;i<src.length;i++){var next=src[i],cur=tKids[i];if(!cur){if(!fin&&gNodeType(next)===1&&aGet(document.documentElement,"data-reduced-motion")!=="true"){var nt=String(gTagName(next)||"").toUpperCase();if(nt!=="STYLE"&&nt!=="SCRIPT"&&nt!=="TEMPLATE"){aSet(next,"data-goat-stream-enter","1");next.addEventListener("animationend",function(){aRem(this,"data-goat-stream-enter");},{once:true});}}nAppend(target,next);}else if(!syncNode(cur,next,fin)){nReplace(target,next,cur);}}if(fin){while(gChildNodes(target).length>src.length)nRemove(target,gLastChild(target));}}',
  'function tabTargetId(b){return b?(aGet(b,"data-tab-target")||aGet(b,"aria-controls")||""):"";}',
  'function tabTriggers(list){return list&&list.querySelectorAll?Array.prototype.slice.call(list.querySelectorAll("[data-tab-target],[role=\\"tab\\"][aria-controls]")):[];}',
  'function tabListKey(list,idx){var id=list?aGet(list,"id"):"";return id||("tablist-"+idx);}',
  'function findTabPanel(root,list,tid){if(!tid)return null;var scopes=[];if(list&&list.parentElement)scopes.push(list.parentElement);if(root&&scopes.indexOf(root)===-1)scopes.push(root);for(var s=0;s<scopes.length;s++){var sc=scopes[s];if(!sc||!sc.querySelectorAll)continue;var dp=sc.querySelectorAll("[data-tab-panel]");for(var i=0;i<dp.length;i++){if(aGet(dp[i],"data-tab-panel")===tid)return dp[i];}var ap=sc.querySelectorAll("[role=\\"tabpanel\\"][id]");for(var j=0;j<ap.length;j++){if(aGet(ap[j],"id")===tid)return ap[j];}}var el=document.getElementById?document.getElementById(tid):null;return el&&(!root||!root.contains||root.contains(el))?el:null;}',
  'function panelHasContent(p){if(!p)return false;if(p.childElementCount>0)return true;return (p.textContent||"").trim().length>0;}',
  'function activateTab(root,list,trigger,notify){if(!list||!trigger)return;var trs=tabTriggers(list);for(var i=0;i<trs.length;i++){var b=trs[i],sel=b===trigger;aSet(b,"aria-selected",sel?"true":"false");aSet(b,"tabindex",sel?"0":"-1");if(b.classList)b.classList.toggle("active",sel);var pid=tabTargetId(b),pnl=findTabPanel(root,list,pid);if(pnl){pnl.hidden=!sel;if(sel&&pnl.style&&pnl.style.display==="none")pnl.style.display="";var bid=aGet(b,"id");if(bid&&!aHas(pnl,"aria-labelledby"))aSet(pnl,"aria-labelledby",bid);}}if(notify!==false)scheduleMeasure();}',
  'function syncStreamingTabs(root,fin){if(!root||!root.querySelectorAll)return;var lists=Array.prototype.slice.call(root.querySelectorAll(".nav.nav-pills,[role=\\"tablist\\"]"));var actEl=document.activeElement;for(var i=0;i<lists.length;i++){var list=lists[i],trs=tabTriggers(list);if(trs.length===0)continue;var lk=tabListKey(list,i);if(!defaultTabs[lk]){var def=null;for(var d=0;d<trs.length;d++){if(aGet(trs[d],"aria-selected")==="true"||(trs[d].classList&&trs[d].classList.contains("active"))){def=trs[d];break;}}defaultTabs[lk]=tabTargetId(def||trs[0]);}var byId=ObjCreate(null),streamTr=null,focusTr=null;for(var t=0;t<trs.length;t++){var tr=trs[t],tid=tabTargetId(tr);if(tid)byId[tid]=tr;aRem(tr,"data-goat-tab-streaming");var pnl=findTabPanel(root,list,tid);if(!fin&&panelHasContent(pnl))streamTr=tr;if(pnl&&!pnl.hidden&&actEl&&pnl.contains&&pnl.contains(actEl))focusTr=tr;}if(!fin&&streamTr)aSet(streamTr,"data-goat-tab-streaming","1");var pinId=userPinnedTabs[lk],pinTr=pinId?byId[pinId]:null,defTr=defaultTabs[lk]?byId[defaultTabs[lk]]:null;var chosen=pinTr||focusTr||(!fin?(streamTr||defTr||trs[0]):(defTr||trs[0]));activateTab(root,list,chosen,false);}}',
  `function runScriptsSeq(root,scripts){for(var i=0;i<scripts.length;i++){var en=scripts[i];if(en.type&&en.type!=="text/javascript"&&en.type!=="application/javascript"&&en.type!=="module")continue;try{var ex=document.createElement("script");if(en.type)ex.type=en.type;ex.textContent=en.text;nAppend(root,ex);}catch(err){sendHost({type:${JSON.stringify(GOAT_VIZ_ERROR_TYPE)},kind:"script",message:String(err&&err.message?err.message:err)});}}scheduleMeasure();}`,
  `function applyPatch(p){if(!p||typeof p!=="object")return;var seq=typeof p.seq==="number"?p.seq:lastSeq+1;if(seq<lastSeq)return;lastSeq=seq;var fin=p.isFinal===true;var root=getVizRoot();if(!root)return;var raw=typeof p.html==="string"?p.html:"";if(raw.length>${WIDGET_STREAM_MAX_BYTES})raw=raw.slice(0,${WIDGET_STREAM_MAX_BYTES});var tpl=document.createElement("template");tpl.innerHTML=trimUnclosed(raw,fin);var blocked=Array.prototype.slice.call(tpl.content.querySelectorAll("meta[http-equiv],base,link,iframe,object,embed"));for(var b=0;b<blocked.length;b++){var bp=gParentNode(blocked[b]);if(bp)nRemove(bp,blocked[b]);}var styles=tpl.content.querySelectorAll("style");for(var st=0;st<styles.length;st++){styles[st].textContent=sanitizeStyleText(styles[st].textContent||"");}var scripts=[],blockedSrcs=[],blockedSeen=ObjCreate(null),found=Array.prototype.slice.call(tpl.content.querySelectorAll("script"));for(var i=0;i<found.length;i++){var sc=found[i],rawSrc=aGet(sc,"src"),scTxt=sc.textContent||"";if(rawSrc!==null){var sl=String(rawSrc||"").trim()||"(external)";if(!blockedSeen[sl]){blockedSeen[sl]=true;blockedSrcs.push(sl);}if(scTxt.trim().length>0){scripts.push({type:sc.type||"",text:scTxt});}}else{scripts.push({type:sc.type||"",text:scTxt});}var sp=gParentNode(sc);if(sp)nRemove(sp,sc);}if(blockedSrcs.length>0){var refEl=document.createElement("div");aSet(refEl,"data-goat-script-refusal","1");aSet(refEl,"class","callout callout-warn");aSet(refEl,"role","status");refEl.textContent="External script blocked in offline mode: "+blockedSrcs.join(", ");var fk=gChildNodes(tpl.content)[0];if(fk&&tpl.content.insertBefore)tpl.content.insertBefore(refEl,fk);else nAppend(tpl.content,refEl);}var topKids=gChildNodes(tpl.content);for(var c=0;c<topKids.length;c++){if(gNodeType(topKids[c])===1)stripPartialAttrs(topKids[c],fin);}syncChildren(root,tpl.content,fin);syncStreamingTabs(root,fin);if(fin){unlockControls(root);if(aGet(root,"data-goat-executed")!=="1"){aSet(root,"data-goat-executed","1");if(typeof p.runtimeJs==="string"&&p.runtimeJs.length>0&&!window.__goatChartRuntimeLoaded){window.__goatChartRuntimeLoaded=true;try{var rt=document.createElement("script");rt.id="goat-viz-chart-runtime";rt.textContent=p.runtimeJs;nAppend(document.head||root,rt);}catch(err){sendHost({type:${JSON.stringify(GOAT_VIZ_ERROR_TYPE)},kind:"script",message:String(err&&err.message?err.message:err)});}}runScriptsSeq(root,scripts);}}var emitFinal=fin&&!finalReported;if(emitFinal)finalReported=true;measureAndReport(emitFinal);}`,
  'function measureContentHeight(){var root=getVizRoot(),docEl=document.documentElement,body=document.body,h=0;if(root&&typeof root.getBoundingClientRect==="function"){var r=root.getBoundingClientRect();h=Math.max(root.scrollHeight||0,Math.ceil(r.height||0));}else if(docEl){h=Math.max(docEl.scrollHeight||0,body?body.scrollHeight||0:0,typeof docEl.getBoundingClientRect==="function"?Math.ceil(docEl.getBoundingClientRect().height||0):0);}var vpH=window.innerHeight||0;if(vpH>0&&Math.abs(h-vpH)<=1&&vpH>lastVpH){vhLoopCount++;if(vhLoopCount>=2&&root&&root.style){root.style.minHeight="0px";root.style.height="auto";h=Math.min(h,Math.ceil(root.scrollHeight||vpH));}}else{vhLoopCount=0;}lastVpH=vpH;return Math.min(20000,Math.max(0,Math.ceil(h)));}',
  'function hasVisibleContent(n){if(!n)return false;var kids=gChildNodes(n);if(!kids)return false;for(var i=0;i<kids.length;i++){var c=kids[i],nt=gNodeType(c);if(nt===3&&String(gNodeVal(c)||"").trim().length>0)return true;if(nt===1){var tg=String(gTagName(c)||"").toUpperCase();if(tg==="STYLE"||tg==="SCRIPT"||tg==="TEMPLATE"||tg==="LINK"||tg==="META")continue;if(c.hidden||aHas(c,"hidden"))continue;if(tg==="SVG"||tg==="CANVAS"||tg==="IMG"||tg==="VIDEO"||tg==="HR"||tg==="INPUT"||tg==="BUTTON")return true;if(hasVisibleContent(c))return true;}}return false;}',
  'function hasVisibleElement(n){if(!n)return false;var kids=gChildNodes(n);if(!kids)return false;for(var i=0;i<kids.length;i++){var c=kids[i];if(gNodeType(c)!==1)continue;var tg=String(gTagName(c)||"").toUpperCase();if(tg==="STYLE"||tg==="SCRIPT"||tg==="TEMPLATE"||tg==="LINK"||tg==="META")continue;if(c.hidden||aHas(c,"hidden"))continue;return true;}return false;}',
  `function measureAndReport(forceFinal){var now=Date.now(),h=measureContentHeight(),root=getVizRoot(),vis=hasVisibleContent(root)||(hasVisibleElement(root)&&h>=${LIVE_VISUAL_READY_MIN_HEIGHT_PX});if(!readySent&&vis){readySent=true;sendHost({type:${JSON.stringify(GOAT_VIZ_READY_TYPE)},height:Math.max(${LIVE_VISUAL_READY_MIN_HEIGHT_PX},h)});}if(h<24)return;if(!forceFinal&&now<frozenUntil)return;if(!forceFinal&&Math.abs(h-lastReportedH)<=4)return;reportTimes.push(now);uniqueHeights.add(h);while(reportTimes.length>0&&now-reportTimes[0]>2000)reportTimes.shift();if(!forceFinal&&reportTimes.length>40&&uniqueHeights.size<=8){frozenUntil=now+2000;reportTimes=[];uniqueHeights.clear();return;}if(reportTimes.length<=1)uniqueHeights.clear();lastReportedH=h;sendHost({type:${JSON.stringify(GOAT_VIZ_SIZE_TYPE)},height:h,isFinal:forceFinal===true});if(!hostPort&&window.parent&&window.parent!==window)sendHost({jsonrpc:"2.0",method:${JSON.stringify(SIZE_CHANGED_METHOD)},params:{height:h}});}`,
  'function scheduleMeasure(){if(measureRaf)return;if(nativeRaf){measureRaf=nativeRaf(function(){measureRaf=0;measureAndReport(false);});}else{measureAndReport(false);}}',
  `function onHostMessage(ev){var d=getData(ev);if(!d||typeof d!=="object")return;if(d.type===${JSON.stringify(GOAT_VIZ_PATCH_TYPE)}){applyPatch(d);return;}if(d.type===${JSON.stringify(GOAT_VIZ_THEME_TYPE)}){applyTheme(d);return;}if(d.type===${JSON.stringify(GOAT_VIZ_VISIBILITY_TYPE)}){applyVisibility(d.visible!==false);return;}var p=d.params;if(d.jsonrpc==="2.0"&&d.method===${JSON.stringify(HOST_CONTEXT_CHANGED_METHOD)}&&p&&p.styles){applyTheme({mode:p.theme,highContrast:p.highContrast,reducedMotion:p.reducedMotion,fontScale:p.fontScale,tokens:p.styles.variables});return;}if(d.jsonrpc==="2.0"&&d.method===${JSON.stringify(GOAT_SHORTCUTS_METHOD)}&&p&&Array.isArray(p.shortcuts)&&Array.isArray(p.blocked)){shortcuts=p.shortcuts;blockedShortcuts=p.blocked;}}`,
  `window.addEventListener("message",function(ev){if(getSource(ev)!==window.parent)return;var d=getData(ev);if(d&&d.type===${JSON.stringify(GOAT_VIZ_HANDSHAKE_TYPE)}){var ports=getPorts(ev);if(ports&&ports[0]&&mpAdd&&mpStart){hostPort=ports[0];RApply(mpAdd,hostPort,["message",onHostMessage]);RApply(mpStart,hostPort,[]);scheduleMeasure();}return;}onHostMessage(ev);});`,
  'try{ObjDefProp(window,"__goatVizPatch",{value:applyPatch,writable:false,configurable:false});ObjDefProp(window,"__goatVizTheme",{value:applyTheme,writable:false,configurable:false});ObjDefProp(window,"__goatVizApplyTheme",{value:applyTheme,writable:false,configurable:false});ObjDefProp(window,"__goatVizVisibility",{value:applyVisibility,writable:false,configurable:false});}catch(_e){}',
  `window.addEventListener("error",function(ev){var msg=String((ev&&ev.message)||"Runtime error");if(msg.indexOf("ResizeObserver loop")!==-1)return;sendHost({type:${JSON.stringify(GOAT_VIZ_ERROR_TYPE)},kind:"runtime",message:msg,line:ev&&typeof ev.lineno==="number"?ev.lineno:undefined});});`,
  `window.addEventListener("unhandledrejection",function(ev){var r=ev&&ev.reason,msg=r&&r.message?String(r.message):String(r||"Unhandled promise rejection");if(msg.indexOf("ResizeObserver loop")!==-1)return;sendHost({type:${JSON.stringify(GOAT_VIZ_ERROR_TYPE)},kind:"promise",message:msg});});`,
  'document.addEventListener("click",function(e){var path=e.composedPath?e.composedPath():[e.target],tab=null;for(var i=0;i<path.length;i++){var n=path[i];if(n&&n.matches&&n.matches(".nav.nav-pills [data-tab-target],[role=\\"tablist\\"] [role=\\"tab\\"][aria-controls],[data-tab-target]")){tab=n;break;}}if(!tab)return;var list=tab.closest?tab.closest(".nav.nav-pills,[role=\\"tablist\\"]"):null;if(!list)return;var root=getVizRoot();var allLists=root&&root.querySelectorAll?Array.prototype.slice.call(root.querySelectorAll(".nav.nav-pills,[role=\\"tablist\\"]")):[];var idx=allLists.indexOf(list);var lk=tabListKey(list,idx<0?0:idx),tid=tabTargetId(tab);if(tid)userPinnedTabs[lk]=tid;activateTab(root,list,tab,true);},true);',
  'document.addEventListener("keydown",function(e){var path=e.composedPath?e.composedPath():[e.target],tab=null;for(var i=0;i<path.length;i++){var n=path[i];if(n&&n.matches&&n.matches(".nav.nav-pills [data-tab-target],[role=\\"tablist\\"] [role=\\"tab\\"][aria-controls]")){tab=n;break;}}if(!tab)return;var list=tab.closest?tab.closest(".nav.nav-pills,[role=\\"tablist\\"]"):null;if(!list)return;var trs=tabTriggers(list),idx=trs.indexOf(tab);if(idx===-1)return;var nextIdx=-1;if(e.key==="ArrowRight")nextIdx=(idx+1)%trs.length;else if(e.key==="ArrowLeft")nextIdx=(idx-1+trs.length)%trs.length;else if(e.key==="Home")nextIdx=0;else if(e.key==="End")nextIdx=trs.length-1;else if(e.key==="Enter"||e.key===" ")nextIdx=idx;if(nextIdx===-1)return;e.preventDefault();var nextTab=trs[nextIdx],root=getVizRoot(),allLists=root&&root.querySelectorAll?Array.prototype.slice.call(root.querySelectorAll(".nav.nav-pills,[role=\\"tablist\\"]")):[];var lIdx=allLists.indexOf(list),lk=tabListKey(list,lIdx<0?0:lIdx),tid=tabTargetId(nextTab);if(tid)userPinnedTabs[lk]=tid;activateTab(root,list,nextTab,true);if(nextTab!==tab&&nextTab.focus)nextTab.focus();},true);',
  `document.addEventListener("click",function(e){var path=e.composedPath?e.composedPath():[e.target],link=null;for(var i=0;i<path.length;i++){var n=path[i];if(n&&n.matches&&n.matches("a[href]")){link=n;break;}}if(!link)return;var rawHref=aGet(link,"href")||"";if(rawHref.charAt(0)==="#"){e.preventDefault();var tid=rawHref.slice(1),tgt=tid?document.getElementById(tid):null;if(tgt&&tgt.scrollIntoView)tgt.scrollIntoView({behavior:aGet(document.documentElement,"data-reduced-motion")==="true"?"auto":"smooth"});return;}e.preventDefault();if(!e.isTrusted)return;var parsed;try{parsed=new URL(rawHref,document.baseURI);}catch(_x){return;}if(!/^https?:$/.test(parsed.protocol))return;if(window.parent!==window){if(hostPort)sendHost({type:${JSON.stringify(GOAT_VIZ_OPEN_LINK_TYPE)},href:parsed.href,metaKey:!!e.metaKey,ctrlKey:!!e.ctrlKey});else sendHost({jsonrpc:"2.0",id:"goat-link-"+(++linkSeq),method:${JSON.stringify(OPEN_LINK_METHOD)},params:{url:parsed.href,metaKey:!!e.metaKey,ctrlKey:!!e.ctrlKey}});}else{aSet(link,"target","_blank");aSet(link,"rel","noopener");}},true);`,
  `window.addEventListener("click",function(e){var t=e.composedPath?e.composedPath()[0]:e.target;if(!e.isTrusted||e.defaultPrevented||e.button!==0||e.metaKey||e.ctrlKey||e.shiftKey||e.altKey||!t||t.tagName!=="IMG"||(t.closest&&t.closest("a[href],button")))return;var u=t.currentSrc||t.src;if(u)setTimeout(function(){if(e.defaultPrevented)return;var imgs=[],idx=-1;Array.prototype.forEach.call(document.images||[],function(m){var v=m.currentSrc||m.src;if(!v||(m.closest&&m.closest("a[href],button")))return;if(m===t)idx=imgs.length;imgs.push({src:v,name:m.alt||m.title||""});});sendHost({jsonrpc:"2.0",method:${JSON.stringify(GOAT_OPEN_IMAGE_METHOD)},params:{src:u,name:t.alt||t.title||"",images:imgs,index:idx}});});});`,
  `window.addEventListener("keydown",function(e){var t=e.composedPath?e.composedPath()[0]:e.target,c=e.code||"",l=(e.key||"").toLowerCase(),x=/^[a-z]$/.test(l)?[l]:[l,/^Key[A-Z]$/.test(c)?c.slice(3).toLowerCase():"",l==="+"&&!e.shiftKey&&!e.altKey&&!/^Digit/.test(c)?"":RApply(HasOwn,codeMap,[c])?codeMap[c]:""],matches=function(s){return s&&s.metaKey===e.metaKey&&s.ctrlKey===e.ctrlKey&&s.shiftKey===e.shiftKey&&s.altKey===e.altKey&&x.indexOf(s.key)>-1;};if(!e.isTrusted||e.isComposing||(e.getModifierState&&e.getModifierState("AltGraph")&&!/^[a-z0-9]$/i.test(e.key))||(t&&(t.isContentEditable||/^(?:INPUT|TEXTAREA|SELECT)$/.test(t.tagName)))||!shortcuts.some(matches)||blockedShortcuts.some(matches))return;var fin=function(v){window.removeEventListener("keydown",fin);if(v!==e||e.defaultPrevented)return;e.preventDefault();sendHost({jsonrpc:"2.0",method:${JSON.stringify(GOAT_KEY_DOWN_METHOD)},params:{key:e.key,code:e.code,metaKey:e.metaKey,ctrlKey:e.ctrlKey,shiftKey:e.shiftKey,altKey:e.altKey,repeat:e.repeat}});};window.addEventListener("keydown",fin);setTimeout(function(){window.removeEventListener("keydown",fin);});},true);`,
  'var tipEl=null;function showTip(tg){var tx=tg&&tg.getAttribute?aGet(tg,"data-tooltip"):null;if(!tx)return;if(!tipEl){tipEl=document.createElement("div");tipEl.id="goat-viz-tooltip";nAppend(document.body,tipEl);}tipEl.textContent=tx;tipEl.style.display="block";var r=tg.getBoundingClientRect(),tr=tipEl.getBoundingClientRect(),lf=Math.max(6,Math.min(window.innerWidth-tr.width-6,r.left+(r.width-tr.width)/2)),tp=r.top-tr.height-6;if(tp<6)tp=r.bottom+6;tipEl.style.left=lf+"px";tipEl.style.top=tp+"px";}function hideTip(){if(tipEl)tipEl.style.display="none";}document.addEventListener("pointerover",function(e){var t=e.target&&e.target.closest?e.target.closest("[data-tooltip]"):null;if(t)showTip(t);},true);document.addEventListener("pointerout",function(e){var t=e.target&&e.target.closest?e.target.closest("[data-tooltip]"):null;if(t)hideTip(t);},true);',
  'if(typeof ResizeObserver!=="undefined"){var ro=new ResizeObserver(function(){scheduleMeasure();});if(document.documentElement)ro.observe(document.documentElement);document.addEventListener("DOMContentLoaded",function(){var rt=getVizRoot();if(rt)ro.observe(rt);scheduleMeasure();});}window.addEventListener("load",function(){scheduleMeasure();});',
  "})();",
].join("\n");

export const GOAT_LIVE_VISUAL_BOOTSTRAP_HTML = `<style id="goat-theme">${DEFAULT_THEME_VARS_CSS}</style><style id="goat-live-visual-kit">${GOAT_LIVE_VISUAL_KIT_CSS}</style><script>${GOAT_LIVE_VISUAL_BOOTSTRAP_SCRIPT}</script>`;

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

/**
 * Builds the 1-time opaque-origin `srcdoc` HTML shell exclusively for live visuals (`LiveVisualFrame` / `LiveDialogDocument`).
 * Never used for static `html.render` documents.
 */
export function buildLiveVisualShellHtml(
  initialTheme?: HtmlRenderTheme,
  options?: LiveVisualShellOptions,
): string {
  const mode = initialTheme?.appearance === "light" ? "light" : "dark";
  const hcAttr = initialTheme?.highContrast === true ? ' data-high-contrast="true"' : "";
  const rmAttr = initialTheme?.reducedMotion === true ? ' data-reduced-motion="true"' : "";
  const densityAttr = options?.compact === true ? ' data-density="compact"' : "";
  const themeVarsCss = initialTheme ? rootRule(initialTheme) : DEFAULT_THEME_VARS_CSS;
  const initialStyle = `<style id="goat-theme">${themeVarsCss}</style><style id="goat-live-visual-kit">${GOAT_LIVE_VISUAL_KIT_CSS}</style><script>${GOAT_LIVE_VISUAL_BOOTSTRAP_SCRIPT}</script>`;
  return [
    "<!doctype html>",
    `<html class="${mode}" data-theme="${mode}" data-goat-live-visual="1"${hcAttr}${rmAttr}>`,
    "<head>",
    '<meta charset="utf-8">',
    '<meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover">',
    '<meta http-equiv="x-dns-prefetch-control" content="off">',
    `<meta http-equiv="Content-Security-Policy" content="${GOAT_VIZ_CSP}">`,
    initialStyle,
    "</head>",
    `<body><div id="goat-viz-root"${densityAttr}></div></body>`,
    "</html>",
  ].join("");
}
