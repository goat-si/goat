import {
  HTML_RENDER_COLUMN_WIDTH,
  HTML_RENDER_MAX_FIT_HEIGHT,
} from "@goat/contracts/agentSurface/html";
import {
  GOAT_DARK_THEME_COLORS,
  GOAT_LIGHT_THEME_COLORS,
  type ThemeAppearance,
  type ThemeColors,
} from "./themePalettes.ts";
import { EVENT_CODE_SHORTCUT_KEYS } from "./keybindings.ts";

export const HTML_RENDER_TOOL_NAME = "html_render";
export const HTML_RENDER_MIN_HEIGHT = 80;
export const HTML_RENDER_MAX_HEIGHT = 2000;
export const HTML_RENDER_DEFAULT_HEIGHT = 240;
export const HTML_RENDER_WIDE_WIDTH = 1024;
export const HTML_RENDER_MAX_TITLE_LENGTH = 200;

export const WIDGET_STREAM_MAX_BYTES = 256 * 1024;
export const WIDGET_STATE_MAX_BYTES = 16 * 1024;
export const LIVE_VISUAL_PATCH_THROTTLE_MS = 120;
export const LIVE_VISUAL_HEIGHT_STEP_PX = 72;
export const LIVE_VISUAL_HEIGHT_DEBOUNCE_MS = 250;
export const LIVE_VISUAL_READY_MIN_HEIGHT_PX = 32;

export type WidgetDisplayMode = "inline" | "wide";

export interface HtmlRenderReference {
  readonly attachmentId: string;
  readonly title: string;
  readonly height?: number | undefined;
  readonly mode?: WidgetDisplayMode | undefined;
}

/**
 * The reply column's frame width at the default chat width.
 */
export { HTML_RENDER_COLUMN_WIDTH };

function readDisplayMode(value: unknown): WidgetDisplayMode | undefined {
  return value === "wide" ? "wide" : value === "inline" ? "inline" : undefined;
}

export function readHtmlRenderReference(value: unknown): HtmlRenderReference | undefined {
  if (typeof value !== "object" || value === null) return undefined;
  const { attachmentId, title, height, mode } = value as Record<string, unknown>;
  if (
    typeof attachmentId !== "string" ||
    attachmentId.length === 0 ||
    attachmentId.length > 256 ||
    typeof title !== "string"
  ) {
    return undefined;
  }
  const hasHeight = typeof height === "number" && Number.isFinite(height);
  const parsedMode = readDisplayMode(mode);
  return {
    attachmentId,
    title: title.trim().slice(0, HTML_RENDER_MAX_TITLE_LENGTH) || "HTML",
    ...(hasHeight ? { height: clampHtmlRenderHeight(height) } : {}),
    ...(parsedMode !== undefined ? { mode: parsedMode } : {}),
  };
}

export function htmlRenderReferencesEqual(left: HtmlRenderReference, right: HtmlRenderReference) {
  return (
    left.attachmentId === right.attachmentId &&
    left.title === right.title &&
    left.height === right.height &&
    (left.mode ?? "inline") === (right.mode ?? "inline")
  );
}

/**
 * A page even a few pixels taller than its frame scrolls inside it and takes
 * the reader's scroll, so the frame fits the page. A client that measured the
 * live page passes `contentHeight`, which wins over any initial height hint.
 */
export function htmlRenderFrameHeight(
  reference: HtmlRenderReference,
  _width: number,
  contentHeight?: number,
): number {
  if (contentHeight !== undefined && Number.isFinite(contentHeight)) {
    return Math.min(
      HTML_RENDER_MAX_FIT_HEIGHT,
      Math.max(HTML_RENDER_MIN_HEIGHT, Math.ceil(contentHeight)),
    );
  }
  if (reference.height !== undefined && Number.isFinite(reference.height)) {
    return clampHtmlRenderHeight(reference.height);
  }
  return HTML_RENDER_DEFAULT_HEIGHT;
}

export function htmlRenderFileName(title: string) {
  const name = title
    .replace(/[\\/:*?"<>|\p{Cc}]+/gu, " ")
    .replace(/\s+/g, " ")
    .trim()
    .slice(0, 120)
    .replace(/\p{Surrogate}$/u, "")
    .trim();
  return `${name || "Page"}.html`;
}

export function clampHtmlRenderHeight(height: number): number {
  return Math.min(HTML_RENDER_MAX_HEIGHT, Math.max(HTML_RENDER_MIN_HEIGHT, Math.round(height)));
}

/**
 * Monotonic stepped height growth during streaming (64-80px quantum) to cut
 * virtualized timeline reflows by ~95%, snapping to the exact measured height
 * once `isFinal` is reached.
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
  readonly cdn: boolean;
  readonly compact: boolean;
}

export function parseLiveHtmlFenceMeta(meta: string | undefined): ParsedLiveHtmlFenceMeta {
  if (!meta) return { mode: "inline", title: null, cdn: false, compact: false };
  const trimmed = meta.trim();
  if (!trimmed) return { mode: "inline", title: null, cdn: false, compact: false };
  const mode: WidgetDisplayMode = /(?:^|\s)(?:mode=)?wide(?:\s|$)/i.test(trimmed)
    ? "wide"
    : "inline";
  const cdn = /(?:^|\s)cdn(?:\s|$)/i.test(trimmed);
  const compact = /(?:^|\s)(?:density=)?compact(?:\s|$)/i.test(trimmed);
  const titleMatch = /(?:^|\s)title=(?:"([^"]+)"|'([^']+)'|(\S+))/i.exec(trimmed);
  const title = titleMatch?.[1] ?? titleMatch?.[2] ?? titleMatch?.[3] ?? null;
  return { mode, title, cdn, compact };
}

export type CdnResourceKind = "script" | "style";

export type SanitizedCdnResourceResult =
  | { readonly ok: true; readonly url: string; readonly hostLabel: string }
  | { readonly ok: false };

/**
 * Validates and sanitizes an external CDN resource URL against GOAT 2's curated host allowlist:
 * - Strictly `https:` with no credentials.
 * - Scripts: `cdnjs.cloudflare.com`, `cdn.jsdelivr.net/npm/` (never `/gh/`), `esm.sh` (query & hash stripped).
 * - Stylesheets: same hosts + `fonts.googleapis.com` (only `family` and safe `display` params kept;
 *   `text=` and arbitrary query parameters are stripped to block exfiltration).
 */
export function sanitizeCdnResourceUrl(
  rawUrl: string,
  kind: CdnResourceKind,
): SanitizedCdnResourceResult {
  if (typeof rawUrl !== "string" || rawUrl.trim().length === 0) return { ok: false };
  let parsed: URL;
  try {
    parsed = new URL(rawUrl.trim());
  } catch {
    return { ok: false };
  }
  if (parsed.protocol !== "https:" || parsed.username.length > 0 || parsed.password.length > 0) {
    return { ok: false };
  }
  const host = parsed.hostname.toLowerCase();
  const path = parsed.pathname || "/";
  if (host === "cdnjs.cloudflare.com") {
    parsed.search = "";
    parsed.hash = "";
    return { ok: true, url: parsed.href, hostLabel: "cdnjs" };
  }
  if (host === "cdn.jsdelivr.net" && path.startsWith("/npm/")) {
    parsed.search = "";
    parsed.hash = "";
    return { ok: true, url: parsed.href, hostLabel: "jsdelivr" };
  }
  if (host === "esm.sh") {
    if (kind !== "script") return { ok: false };
    parsed.search = "";
    parsed.hash = "";
    return { ok: true, url: parsed.href, hostLabel: "esm.sh" };
  }
  if (kind === "style" && host === "fonts.googleapis.com") {
    if (path !== "/css2" && path !== "/css") return { ok: false };
    const rawFamilies = parsed.searchParams.getAll("family");
    if (rawFamilies.length === 0 || rawFamilies.length > 10) return { ok: false };
    const cleanParams = new URLSearchParams();
    let totalLen = 0;
    for (const rawFamily of rawFamilies) {
      const family = rawFamily.trim();
      if (!/^[A-Za-z0-9 +:,;@._-]{1,120}$/.test(family)) return { ok: false };
      totalLen += family.length;
      if (totalLen > 400) return { ok: false };
      cleanParams.append("family", family);
    }
    if (!cleanParams.toString()) return { ok: false };
    const display = parsed.searchParams.get("display");
    if (display && /^(?:auto|block|swap|fallback|optional)$/i.test(display)) {
      cleanParams.set("display", display.toLowerCase());
    }
    parsed.search = cleanParams.toString();
    parsed.hash = "";
    return { ok: true, url: parsed.href, hostLabel: "Google Fonts" };
  }
  return { ok: false };
}

/**
 * Extracts deduplicated curated CDN host labels declared in `<script src>` or `<link rel="stylesheet" href>`.
 */
export function extractCdnHostLabels(html: string): ReadonlyArray<string> {
  if (!html) return [];
  const labels: string[] = [];
  const add = (label: string) => {
    if (!labels.includes(label)) labels.push(label);
  };
  const scriptRe = /<script\b[^>]*\bsrc\s*=\s*(?:"([^"]+)"|'([^']+)'|([^\s>]+))/gi;
  let match: RegExpExecArray | null;
  while ((match = scriptRe.exec(html)) !== null) {
    const raw = match[1] ?? match[2] ?? match[3] ?? "";
    const checked = sanitizeCdnResourceUrl(raw, "script");
    if (checked.ok) add(checked.hostLabel);
  }
  const linkRe = /<link\b([^>]*)>/gi;
  while ((match = linkRe.exec(html)) !== null) {
    const attrs = match[1] ?? "";
    if (!/\brel\s*=\s*(?:"stylesheet"|'stylesheet'|stylesheet(?:\s|$))/i.test(attrs)) continue;
    const hrefMatch = /\bhref\s*=\s*(?:"([^"]+)"|'([^']+)'|([^\s>]+))/i.exec(attrs);
    const raw = hrefMatch?.[1] ?? hrefMatch?.[2] ?? hrefMatch?.[3] ?? "";
    const checked = sanitizeCdnResourceUrl(raw, "style");
    if (checked.ok) add(checked.hostLabel);
  }
  return labels;
}

/**
 * Extracts the longest balanced top-level CSS prefix from an unclosed streaming `<style>` body
 * in O(n), tracking `{`/`}` depth, single/double-quoted strings (with `\` escapes), and `/* ... *\/` comments.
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
 * Strips `@charset`, `@import`, and remote/script `url(...)` references from author `<style>` text
 * (preserving local `#id` SVG fragment refs and `data:image/*`), and wraps in `@layer goat-user { ... }`
 * so author styles override `@layer goat-reset`/`@layer goat-kit` while `@layer goat-host !important` always wins.
 */
export function sanitizeInlineStyleText(cssText: string): string {
  if (!cssText) return "";
  const out = cssText
    .replace(/@charset\b[^;]*(?:;|$)/gi, "")
    .replace(/@import\b[^;]*(?:;|$)/gi, "")
    .replace(/url\s*\(\s*(['"]?)\s*(?:(?:https?:)?\/\/|javascript:|vbscript:)[^)]*\1\s*\)/gi, "none")
    .trim();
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

const utf8Encoder = new TextEncoder();

export function truncateWidgetHtmlToBudget(
  html: string,
  maxBytes: number = WIDGET_STREAM_MAX_BYTES,
): { readonly html: string; readonly truncated: boolean } {
  if (utf8Encoder.encode(html).byteLength <= maxBytes) {
    return { html, truncated: false };
  }
  // Binary search UTF-16 boundary whose UTF-8 byte length stays within budget without splitting surrogates.
  let low = 0;
  let high = html.length;
  while (low < high) {
    const mid = (low + high + 1) >> 1;
    if (utf8Encoder.encode(html.slice(0, mid)).byteLength <= maxBytes) {
      low = mid;
    } else {
      high = mid - 1;
    }
  }
  let end = low;
  if (end > 0) {
    const code = html.charCodeAt(end - 1);
    if (code >= 0xd800 && code <= 0xdbff) end -= 1;
  }
  return { html: html.slice(0, end), truncated: true };
}

export interface HtmlRenderFonts {
  readonly sans: string;
  readonly mono: string;
}

export const HTML_RENDER_DEFAULT_FONTS: HtmlRenderFonts = {
  sans: '-apple-system, BlinkMacSystemFont, "Segoe UI", system-ui, sans-serif',
  // Concrete names only: some engines alias `ui-monospace` to the proportional UI font.
  mono: '"SF Mono", "SFMono-Regular", Menlo, Consolas, "Liberation Mono", monospace',
};

export interface HtmlRenderTheme {
  readonly appearance: ThemeAppearance;
  readonly highContrast?: boolean | undefined;
  readonly reducedMotion?: boolean | undefined;
  readonly fontScale?: number | undefined;
  readonly variables: Readonly<Record<string, string>>;
}

const FIXED_COLORS = {
  light: {
    success: "#10b981",
    successForeground: "#047857",
    info: "#3b82f6",
    infoForeground: "#1d4ed8",
    chart: ["#0d9488", "#d97706", "#9333ea", "#e11d48", "#65a30d"],
  },
  dark: {
    success: "#10b981",
    successForeground: "#34d399",
    info: "#3b82f6",
    infoForeground: "#60a5fa",
    chart: ["#2dd4bf", "#fbbf24", "#c084fc", "#fb7185", "#a3e635"],
  },
} as const;

export interface HtmlRenderThemeOptions {
  readonly highContrast?: boolean | undefined;
  readonly reducedMotion?: boolean | undefined;
  readonly fontScale?: number | undefined;
}

/** Uses app tokens, except --accent is the brand color rather than a neutral hover surface. */
export function htmlRenderTheme(
  colors: ThemeColors,
  appearance: ThemeAppearance,
  fonts: HtmlRenderFonts = HTML_RENDER_DEFAULT_FONTS,
  options?: HtmlRenderThemeOptions,
): HtmlRenderTheme {
  const fixed = FIXED_COLORS[appearance];
  const highContrast = options?.highContrast === true;
  const reducedMotion = options?.reducedMotion === true;
  const rawScale = options?.fontScale;
  const fontScale =
    typeof rawScale === "number" && Number.isFinite(rawScale)
      ? Math.min(1.35, Math.max(0.85, rawScale))
      : 1;
  return {
    appearance,
    highContrast,
    reducedMotion,
    fontScale,
    variables: {
      "--background": colors.canvas,
      "--foreground": colors.text,
      "--muted": colors.muted,
      "--muted-foreground": colors.mutedForeground,
      "--card": colors.surface,
      "--card-foreground": colors.text,
      "--popover": colors.surfaceOverlay,
      "--popover-foreground": colors.text,
      "--secondary": colors.secondary,
      "--secondary-foreground": colors.secondaryForeground,
      "--border": colors.border,
      "--input": colors.input,
      "--ring": colors.focus,
      "--primary": colors.messageAction,
      "--primary-foreground": colors.messageActionForeground,
      "--accent": colors.accent,
      "--accent-foreground": colors.accentForeground,
      "--accent-surface": colors.accentSurface,
      "--accent-surface-foreground": colors.accentSurfaceForeground,
      "--destructive": colors.error,
      "--destructive-foreground": colors.errorForeground,
      "--destructive-surface": colors.errorSurface,
      "--warning": colors.warning,
      "--warning-foreground": colors.warningForeground,
      "--warning-surface": colors.warningSurface,
      "--success": fixed.success,
      "--success-foreground": fixed.successForeground,
      "--info": fixed.info,
      "--info-foreground": fixed.infoForeground,
      "--code-background": colors.codeBackground,
      "--code-foreground": colors.codeForeground,
      "--chart-1": colors.accent,
      ...Object.fromEntries(fixed.chart.map((color, index) => [`--chart-${index + 2}`, color])),
      "--radius": "0.625rem",
      "--font-sans": fonts.sans,
      "--font-mono": fonts.mono,
      "--goat-font-scale": String(fontScale),
    },
  };
}

// Canonical GOAT 2 Visualize & MCP Apps bridge methods (zero legacy t3 aliases).
export const GOAT_VIZ_HANDSHAKE_TYPE = "goat/init";
export const GOAT_VIZ_PATCH_TYPE = "goat/patch";
export const GOAT_VIZ_THEME_TYPE = "goat/theme";
export const GOAT_VIZ_READY_TYPE = "goat/ready";
export const GOAT_VIZ_SIZE_TYPE = "goat/size";
export const GOAT_VIZ_RESIZE_TYPE = "goat/resize";
export const GOAT_VIZ_ERROR_TYPE = "goat/error";
export const GOAT_VIZ_OPEN_LINK_TYPE = "goat/open-link";
export const GOAT_VIZ_FOLLOW_UP_TYPE = "goat/follow-up";
export const GOAT_VIZ_STATE_WRITE_TYPE = "goat/state-write";
export const GOAT_VIZ_VISIBILITY_TYPE = "goat/visibility";

const HOST_CONTEXT_CHANGED_METHOD = "ui/notifications/host-context-changed";
const OPEN_LINK_METHOD = "ui/open-link";
const SIZE_CHANGED_METHOD = "ui/notifications/size-changed";
const GOAT_SHORTCUTS_METHOD = "goat/notifications/shortcuts";
const GOAT_KEY_DOWN_METHOD = "goat/notifications/keydown";
const GOAT_OPEN_IMAGE_METHOD = "goat/notifications/open-image";
const THEME_FRAGMENT_KEY = "goat-theme";

export interface GoatVizPatchMessage {
  readonly type: typeof GOAT_VIZ_PATCH_TYPE;
  readonly html: string;
  readonly isFinal: boolean;
  readonly seq: number;
  readonly runtimeJs?: string | undefined;
}

export interface GoatVizThemeMessage {
  readonly type: typeof GOAT_VIZ_THEME_TYPE;
  readonly mode: ThemeAppearance;
  readonly highContrast: boolean;
  readonly reducedMotion: boolean;
  readonly fontScale: number;
  readonly tokens: Readonly<Record<string, string>>;
}

export interface GoatVizReadyMessage {
  readonly type: typeof GOAT_VIZ_READY_TYPE;
  readonly height: number;
}

export interface GoatVizResizeMessage {
  readonly type: typeof GOAT_VIZ_SIZE_TYPE | typeof GOAT_VIZ_RESIZE_TYPE;
  readonly height: number;
  readonly isFinal: boolean;
}

export type GoatVizErrorKind = "runtime" | "promise" | "script";

export interface GoatVizErrorMessage {
  readonly type: typeof GOAT_VIZ_ERROR_TYPE;
  readonly kind: GoatVizErrorKind;
  readonly message: string;
  readonly line?: number | undefined;
}

export interface GoatVizOpenLinkMessage {
  readonly type: typeof GOAT_VIZ_OPEN_LINK_TYPE;
  readonly href: string;
  readonly metaKey: boolean;
  readonly ctrlKey: boolean;
}

export interface GoatVizFollowUpMessage {
  readonly type: typeof GOAT_VIZ_FOLLOW_UP_TYPE;
  readonly prompt: string;
  readonly title?: string | undefined;
}

export interface GoatVizStateWriteMessage {
  readonly type: typeof GOAT_VIZ_STATE_WRITE_TYPE;
  readonly modelContent?: unknown;
  readonly privateContent?: unknown;
}

export interface GoatVizVisibilityMessage {
  readonly type: typeof GOAT_VIZ_VISIBILITY_TYPE;
  readonly visible: boolean;
}

export function goatVizVisibilityMessage(visible: boolean): GoatVizVisibilityMessage {
  return { type: GOAT_VIZ_VISIBILITY_TYPE, visible };
}

export function goatVizPatchMessage(
  html: string,
  isFinal: boolean,
  seq: number,
  runtimeJs?: string,
): GoatVizPatchMessage {
  return runtimeJs
    ? { type: GOAT_VIZ_PATCH_TYPE, html, isFinal, seq, runtimeJs }
    : { type: GOAT_VIZ_PATCH_TYPE, html, isFinal, seq };
}

export function goatVizThemeMessage(theme: HtmlRenderTheme): GoatVizThemeMessage {
  return {
    type: GOAT_VIZ_THEME_TYPE,
    mode: theme.appearance,
    highContrast: theme.highContrast === true,
    reducedMotion: theme.reducedMotion === true,
    fontScale:
      typeof theme.fontScale === "number" && Number.isFinite(theme.fontScale)
        ? theme.fontScale
        : 1,
    tokens: theme.variables,
  };
}

export function readGoatVizReady(data: unknown): GoatVizReadyMessage | undefined {
  if (typeof data !== "object" || data === null) return undefined;
  const { type, height } = data as Record<string, unknown>;
  if (type !== GOAT_VIZ_READY_TYPE) return undefined;
  if (typeof height !== "number" || !Number.isFinite(height) || height < 0) return undefined;
  return { type: GOAT_VIZ_READY_TYPE, height };
}

export function readGoatVizResize(data: unknown): GoatVizResizeMessage | undefined {
  if (typeof data !== "object" || data === null) return undefined;
  const { type, height, isFinal } = data as Record<string, unknown>;
  if (type !== GOAT_VIZ_SIZE_TYPE && type !== GOAT_VIZ_RESIZE_TYPE) return undefined;
  if (typeof height !== "number" || !Number.isFinite(height) || height <= 0) return undefined;
  return {
    type,
    height,
    isFinal: isFinal === true,
  };
}

export function readGoatVizError(data: unknown): GoatVizErrorMessage | undefined {
  if (typeof data !== "object" || data === null) return undefined;
  const { type, kind, message, line } = data as Record<string, unknown>;
  if (type !== GOAT_VIZ_ERROR_TYPE || typeof message !== "string" || message.trim().length === 0) {
    return undefined;
  }
  const normalizedKind: GoatVizErrorKind =
    kind === "promise" || kind === "script" ? kind : "runtime";
  const normalizedLine =
    typeof line === "number" && Number.isInteger(line) && line >= 0 ? line : undefined;
  return {
    type: GOAT_VIZ_ERROR_TYPE,
    kind: normalizedKind,
    message: message.slice(0, 500),
    ...(normalizedLine !== undefined ? { line: normalizedLine } : {}),
  };
}

export function readGoatVizOpenLink(data: unknown): GoatVizOpenLinkMessage | undefined {
  if (typeof data !== "object" || data === null) return undefined;
  const { type, href, metaKey, ctrlKey } = data as Record<string, unknown>;
  if (type !== GOAT_VIZ_OPEN_LINK_TYPE) return undefined;
  if (typeof href !== "string" || !/^https?:\/\//i.test(href)) return undefined;
  return {
    type: GOAT_VIZ_OPEN_LINK_TYPE,
    href,
    metaKey: metaKey === true,
    ctrlKey: ctrlKey === true,
  };
}

export function readGoatVizFollowUp(data: unknown): GoatVizFollowUpMessage | undefined {
  if (typeof data !== "object" || data === null) return undefined;
  const { type, prompt, title } = data as Record<string, unknown>;
  if (type !== GOAT_VIZ_FOLLOW_UP_TYPE || typeof prompt !== "string") return undefined;
  const trimmed = prompt.trim().slice(0, 4000);
  if (trimmed.length === 0) return undefined;
  const cleanTitle =
    typeof title === "string" && title.trim().length > 0
      ? title.trim().slice(0, HTML_RENDER_MAX_TITLE_LENGTH)
      : undefined;
  return {
    type: GOAT_VIZ_FOLLOW_UP_TYPE,
    prompt: trimmed,
    ...(cleanTitle !== undefined ? { title: cleanTitle } : {}),
  };
}

export function readGoatVizStateWrite(data: unknown): GoatVizStateWriteMessage | undefined {
  if (typeof data !== "object" || data === null) return undefined;
  const { type, modelContent, privateContent } = data as Record<string, unknown>;
  if (type !== GOAT_VIZ_STATE_WRITE_TYPE) return undefined;
  try {
    const serialized = JSON.stringify({ modelContent, privateContent });
    if (utf8Encoder.encode(serialized).byteLength > WIDGET_STATE_MAX_BYTES) return undefined;
  } catch {
    return undefined;
  }
  return { type: GOAT_VIZ_STATE_WRITE_TYPE, modelContent, privateContent };
}

export function readHtmlRenderContentHeight(data: unknown): number | undefined {
  const vizSize = readGoatVizResize(data);
  if (vizSize !== undefined) return vizSize.height;
  if (typeof data !== "object" || data === null) return undefined;
  const { jsonrpc, method, params } = data as Record<string, unknown>;
  if (jsonrpc !== "2.0" || method !== SIZE_CHANGED_METHOD) return undefined;
  const height =
    typeof params === "object" && params !== null
      ? (params as { height?: unknown }).height
      : undefined;
  return typeof height === "number" && Number.isFinite(height) && height > 0 ? height : undefined;
}

export function readHtmlRenderLinkRequest(data: unknown):
  | {
      readonly id: string | number;
      readonly url: string;
      readonly metaKey: boolean;
      readonly ctrlKey: boolean;
    }
  | undefined {
  if (typeof data !== "object" || data === null) return undefined;
  const { jsonrpc, id, method, params } = data as Record<string, unknown>;
  if (jsonrpc !== "2.0" || method !== OPEN_LINK_METHOD) return undefined;
  if (typeof id !== "string" && typeof id !== "number") return undefined;
  if (typeof params !== "object" || params === null) return undefined;
  const { url, metaKey, ctrlKey } = params as Record<string, unknown>;
  return typeof url === "string" && /^https?:\/\//i.test(url)
    ? { id, url, metaKey: metaKey === true, ctrlKey: ctrlKey === true }
    : undefined;
}

interface HtmlRenderImage {
  readonly src: string;
  readonly name: string;
}

function readHtmlRenderImage(src: unknown, name: unknown): HtmlRenderImage | undefined {
  if (typeof src !== "string" || !/^(?:https?:\/\/|data:image\/)/i.test(src)) return undefined;
  const trimmed = typeof name === "string" ? name.trim() : "";
  const last = trimmed.charCodeAt(HTML_RENDER_MAX_TITLE_LENGTH - 1);
  const end = HTML_RENDER_MAX_TITLE_LENGTH - (last >= 0xd800 && last <= 0xdbff ? 1 : 0);
  const label = trimmed.slice(0, end);
  return { src, name: label || "Image" };
}

export function readHtmlRenderImageRequest(
  data: unknown,
): { readonly images: ReadonlyArray<HtmlRenderImage>; readonly index: number } | undefined {
  if (typeof data !== "object" || data === null) return undefined;
  const record = data as Record<string, unknown>;
  let payload: Record<string, unknown> | undefined;
  if (record.type === "goat/open-image") {
    payload = record;
  } else if (
    record.jsonrpc === "2.0" &&
    record.method === GOAT_OPEN_IMAGE_METHOD &&
    typeof record.params === "object" &&
    record.params !== null
  ) {
    payload = record.params as Record<string, unknown>;
  }
  if (payload === undefined) return undefined;
  const { src, name, images, index } = payload;
  const clicked = readHtmlRenderImage(src, name);
  if (clicked === undefined) return undefined;
  const gallery: HtmlRenderImage[] = [];
  let at = -1;
  if (Array.isArray(images)) {
    images.forEach((entry: unknown, position) => {
      if (typeof entry !== "object" || entry === null) return;
      const image = readHtmlRenderImage(
        (entry as Record<string, unknown>).src,
        (entry as Record<string, unknown>).name,
      );
      if (image === undefined) return;
      if (position === index) at = gallery.length;
      gallery.push(image);
    });
  }
  return at >= 0 && gallery[at]?.src === clicked.src
    ? { images: gallery, index: at }
    : { images: [clicked], index: 0 };
}

export function readHtmlRenderKeyDown(data: unknown):
  | {
      readonly key: string;
      readonly code: string;
      readonly metaKey: boolean;
      readonly ctrlKey: boolean;
      readonly shiftKey: boolean;
      readonly altKey: boolean;
      readonly repeat: boolean;
    }
  | undefined {
  if (typeof data !== "object" || data === null) return undefined;
  const record = data as Record<string, unknown>;
  let payload: Record<string, unknown> | undefined;
  if (record.type === "goat/keydown") {
    payload = record;
  } else if (
    record.jsonrpc === "2.0" &&
    record.method === GOAT_KEY_DOWN_METHOD &&
    typeof record.params === "object" &&
    record.params !== null
  ) {
    payload = record.params as Record<string, unknown>;
  }
  if (payload === undefined) return undefined;
  const { key, code, metaKey, ctrlKey, shiftKey, altKey, repeat } = payload;
  if (typeof key !== "string" || typeof code !== "string") return undefined;
  return {
    key,
    code,
    metaKey: metaKey === true,
    ctrlKey: ctrlKey === true,
    shiftKey: shiftKey === true,
    altKey: altKey === true,
    repeat: repeat === true,
  };
}

export interface HtmlRenderShortcut {
  readonly key: string;
  readonly metaKey: boolean;
  readonly ctrlKey: boolean;
  readonly shiftKey: boolean;
  readonly altKey: boolean;
}

export function htmlRenderShortcutsMessages(
  shortcuts: ReadonlyArray<HtmlRenderShortcut>,
  blocked: ReadonlyArray<HtmlRenderShortcut>,
) {
  return [{ jsonrpc: "2.0", method: GOAT_SHORTCUTS_METHOD, params: { shortcuts, blocked } }] as const;
}

export function htmlRenderResult(id: string | number) {
  return { jsonrpc: "2.0", id, result: {} } as const;
}

export function htmlRenderThemeFragment(theme: HtmlRenderTheme): string {
  return `#${THEME_FRAGMENT_KEY}=${encodeURIComponent(JSON.stringify(theme))}`;
}

export function htmlRenderThemeMessage(theme: HtmlRenderTheme) {
  return {
    jsonrpc: "2.0",
    method: HOST_CONTEXT_CHANGED_METHOD,
    params: {
      theme: theme.appearance,
      highContrast: theme.highContrast === true,
      reducedMotion: theme.reducedMotion === true,
      fontScale: theme.fontScale ?? 1,
      styles: { variables: theme.variables },
    },
  } as const;
}

/**
 * Strict zero-egress CSP embedded in the default opaque-origin srcdoc shell.
 * Sandbox flags (`allow-scripts allow-forms`, never `allow-same-origin`) are enforced
 * on the host `<iframe>` element and Rust `HTML_CSP` HTTP response header.
 */
export const GOAT_VIZ_CSP =
  "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; connect-src 'none'; worker-src 'none'; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'";

/**
 * Curated opt-in CDN CSP for `live-html cdn` when `visuals.allowCdn` is enabled.
 * Locks `connect-src 'none'`, `form-action 'none'`, and `img-src data: blob:` so widgets
 * can load vetted libraries/fonts without fetch/XHR/WebSocket/form/pixel exfiltration.
 */
export const GOAT_VIZ_CDN_CSP =
  "default-src 'none'; script-src 'unsafe-inline' https://cdnjs.cloudflare.com https://cdn.jsdelivr.net/npm/ https://esm.sh; style-src 'unsafe-inline' https://cdnjs.cloudflare.com https://cdn.jsdelivr.net/npm/ https://fonts.googleapis.com; img-src data: blob:; font-src https://fonts.gstatic.com https://cdnjs.cloudflare.com https://cdn.jsdelivr.net/npm/ data:; connect-src 'none'; worker-src 'none'; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'";

function rootRule(theme: HtmlRenderTheme): string {
  const declarations = Object.entries(theme.variables)
    .map(([name, value]) => `${name}:${value};`)
    .join("");
  return `:root{color-scheme:${theme.appearance};${declarations}}`;
}

export const GOAT_VIZ_KIT_CSS = [
  "@layer goat-host,goat-reset,goat-kit,goat-user;",
  "@layer goat-host{",
  "[hidden],[data-tab-panel][hidden],[role='tabpanel'][hidden]{display:none!important}",
  "#goat-viz-root{container-type:inline-size!important;width:100%!important;min-width:0!important;overflow-y:hidden!important;touch-action:pan-y}",
  "body.goat-fullscreen{background:var(--background);padding:16px;padding-bottom:calc(16px + env(safe-area-inset-bottom,0px));overflow-y:auto}",
  "body.goat-fullscreen #goat-viz-root{overflow-y:visible!important;touch-action:auto}",
  ":where(:focus-visible){outline:2px solid var(--ring)}:focus-visible{outline-width:2px!important;outline-offset:-2px!important}",
  "html[data-high-contrast='true']{--muted-foreground:#2e2e2e;--border:#bdbdbd;--input:#8f8f8f}",
  "html.dark[data-high-contrast='true']{--foreground:#ffffff;--muted-foreground:#d6d6d6;--border:rgba(255,255,255,0.26);--input:rgba(255,255,255,0.34)}",
  "[data-goat-tab-streaming='1']::after{content:''!important;display:inline-block!important;width:6px!important;height:6px!important;border-radius:999px!important;background:var(--accent)!important;animation:goat-tab-pulse 1.1s ease-in-out infinite!important}",
  "@keyframes goat-tab-pulse{0%,100%{opacity:0.35;transform:scale(0.85)}50%{opacity:1;transform:scale(1)}}",
  "[data-goat-stream-enter]{animation:goat-viz-enter 140ms ease-out}",
  "@keyframes goat-viz-enter{from{opacity:0}to{opacity:1}}",
  "#goat-viz-tooltip{position:fixed!important;z-index:9999!important;pointer-events:none!important;max-width:260px;padding:5px 8px;font-size:12px;line-height:1.35;color:var(--popover-foreground);background:var(--popover);border:1px solid var(--border);border-radius:6px;display:none}",
  "html[data-reduced-motion='true'] *,html[data-reduced-motion='true'] *::before,html[data-reduced-motion='true'] *::after{animation-duration:0.001ms!important;animation-iteration-count:1!important;transition-duration:0.001ms!important;scroll-behavior:auto!important}",
  "html[data-reduced-motion='true'] [data-goat-tab-streaming='1']::after{animation:none!important;opacity:1!important;transform:none!important}",
  "html[data-goat-paused='true'] *,html[data-goat-paused='true'] *::before,html[data-goat-paused='true'] *::after{animation-play-state:paused!important}",
  "@media (prefers-reduced-motion:reduce){*,*::before,*::after{animation-duration:0.001ms!important;animation-iteration-count:1!important;transition-duration:0.001ms!important;scroll-behavior:auto!important}[data-goat-tab-streaming='1']::after{animation:none!important;opacity:1!important;transform:none!important}}",
  "}",
  "@layer goat-reset{",
  "*,*::before,*::after{box-sizing:border-box}",
  "html{background:transparent;color:var(--foreground);font-family:var(--font-sans);font-size:calc(14px * var(--goat-font-scale,1));line-height:1.5;-webkit-font-smoothing:antialiased;-webkit-text-size-adjust:100%;scrollbar-width:none}",
  "html::-webkit-scrollbar{display:none}",
  "body{margin:0;padding:0;background:transparent;color:var(--foreground);overflow-x:hidden}",
  "h1,h2,h3,h4{margin:0 0 8px;font-weight:600;line-height:1.25;letter-spacing:-0.02em;text-wrap:balance;word-break:keep-all}",
  "h1{font-size:1.35rem}h2{font-size:1.12rem}h3{font-size:0.98rem}h4{font-size:0.9rem}",
  "p{margin:0 0 8px;max-width:65ch}",
  "small{font-size:0.8rem;color:var(--muted-foreground)}",
  "hr{border:0;border-top:1px solid var(--border);margin:12px 0}",
  "a{color:var(--accent);text-decoration:underline;text-underline-offset:2px}",
  "ul,ol{margin:0 0 10px;padding-left:20px}li+li{margin-top:3px}",
  "code,kbd,pre,samp{font-family:var(--font-mono)}",
  "code{font-size:0.86em;padding:1px 5px;border-radius:4px;background:var(--muted);border:1px solid var(--border)}",
  "pre{margin:0 0 10px;padding:10px 12px;border-radius:calc(var(--radius) - 2px);background:var(--code-background,var(--muted));color:var(--code-foreground,var(--foreground));border:1px solid var(--border);overflow-x:auto;font-size:12px;line-height:1.45}",
  "pre code{padding:0;border:0;background:transparent}",
  "blockquote{margin:0 0 10px;padding:9px 12px;border:1px solid var(--border);border-radius:calc(var(--radius) - 2px);background:var(--muted);color:var(--foreground)}",
  "button{display:inline-flex;align-items:center;justify-content:center;gap:6px;padding:6px 10px;font:inherit;font-size:12px;font-weight:500;line-height:1.2;color:var(--foreground);background:var(--card);border:1px solid var(--border);border-radius:calc(var(--radius) - 2px);cursor:pointer}",
  "button:hover:not(:disabled){background:var(--accent-surface)}",
  "button:disabled{opacity:0.5;cursor:not-allowed}",
  "input,select,textarea{font-family:inherit;font-size:13px;color:var(--foreground);background:var(--card);border:1px solid var(--input);border-radius:calc(var(--radius) - 3px);padding:5px 8px}",
  "table{width:100%;border-collapse:collapse;font-size:13px;font-variant-numeric:tabular-nums}",
  "th,td{padding:7px 10px;border-bottom:1px solid var(--border);text-align:left}",
  "th{font-size:11px;font-weight:600;color:var(--muted-foreground);background:var(--muted)}",
  "tbody tr:hover{background:var(--accent-surface)}",
  "dl{margin:0 0 10px;display:grid;gap:4px}dt{font-size:12px;color:var(--muted-foreground);word-break:keep-all}dd{margin:0 0 6px;font-variant-numeric:tabular-nums}",
  "details{border:1px solid var(--border);border-radius:calc(var(--radius) - 2px);background:var(--card);padding:8px 12px}summary{cursor:pointer;font-weight:500;word-break:keep-all}",
  ":where(img:not(a[href] img,button img)){cursor:zoom-in;max-width:100%;height:auto}",
  "svg,canvas{max-width:100%;display:block}",
  "}",
  "@layer goat-kit{",
  ".viz-grid,.stat-grid{display:grid;gap:10px;grid-template-columns:repeat(auto-fit,minmax(min(100%,144px),1fr))}",
  ".card,.stat-card{background:var(--card);color:var(--card-foreground);border:1px solid var(--border);border-radius:var(--radius);padding:12px 14px;min-width:0}",
  ".viz-stat,.stat-card{display:flex;flex-direction:column;gap:4px;min-width:0;font-variant-numeric:tabular-nums}",
  ".stat-card dl{margin:0;display:flex;flex-direction:column;gap:4px}",
  ".stat-card dt,.viz-stat-label,.stat-label{margin:0;font-size:12px;color:var(--muted-foreground);word-break:keep-all}",
  ".stat-card dd,.viz-stat-value,.stat-value{margin:0;font-size:clamp(1.2rem,3.5vw,1.65rem);font-weight:600;line-height:1.2;letter-spacing:-0.02em;font-variant-numeric:tabular-nums}",
  ".viz-stat-delta,.stat-delta{display:inline-flex;align-items:center;gap:4px;font-size:11px;font-weight:500;font-variant-numeric:tabular-nums;padding:1px 7px;border-radius:999px;border:1px solid var(--border);width:fit-content;background:var(--muted);color:var(--muted-foreground)}",
  ".stat-delta.up{color:var(--success-foreground);background:color-mix(in srgb,var(--success) 10%,var(--card));border-color:color-mix(in srgb,var(--success) 28%,var(--border))}",
  ".stat-delta.down{color:var(--destructive-foreground);background:var(--destructive-surface);border-color:color-mix(in srgb,var(--destructive) 30%,var(--border))}",
  ".stat-delta.flat{color:var(--muted-foreground)}",
  ".bar-list{display:flex;flex-direction:column;gap:8px;min-width:0}",
  ".bar-row{display:flex;flex-direction:column;gap:4px;min-width:0}",
  ".bar-head{display:flex;align-items:baseline;justify-content:space-between;gap:8px;font-size:12px}",
  ".bar-label{color:var(--foreground);font-weight:500;word-break:keep-all;min-width:0}",
  ".bar-value{color:var(--muted-foreground);font-variant-numeric:tabular-nums;white-space:nowrap}",
  ".bar-track{width:100%;height:8px;border-radius:999px;background:var(--muted);border:1px solid var(--border);overflow:hidden}",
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
  ".step{display:flex;align-items:flex-start;gap:10px;padding:8px 10px;border:1px solid var(--border);border-radius:calc(var(--radius) - 2px);background:var(--card);min-width:0}",
  ".step-dot{width:8px;height:8px;margin-top:6px;flex:0 0 auto;border-radius:999px;background:var(--border)}",
  ".step.done .step-dot{background:var(--success)}",
  ".step.active .step-dot{background:var(--accent)}",
  ".step-body{display:flex;flex-direction:column;gap:2px;min-width:0}",
  ".step-title{font-size:13px;font-weight:600;color:var(--foreground);word-break:keep-all}",
  ".step-desc{font-size:12px;color:var(--muted-foreground)}",
  ".callout{padding:10px 12px;border:1px solid var(--border);border-radius:calc(var(--radius) - 2px);background:var(--muted);color:var(--foreground);font-size:13px;line-height:1.45;min-width:0}",
  ".callout-info{background:color-mix(in srgb,var(--info) 8%,var(--card));border-color:color-mix(in srgb,var(--info) 26%,var(--border));color:var(--foreground)}",
  ".callout-warn{background:var(--warning-surface);border-color:color-mix(in srgb,var(--warning) 32%,var(--border));color:var(--warning-foreground)}",
  ".callout-ok{background:color-mix(in srgb,var(--success) 8%,var(--card));border-color:color-mix(in srgb,var(--success) 26%,var(--border));color:var(--success-foreground)}",
  ".callout-err{background:var(--destructive-surface);border-color:color-mix(in srgb,var(--destructive) 32%,var(--border));color:var(--destructive-foreground)}",
  ".badge,.pill{display:inline-flex;align-items:center;gap:4px;padding:2px 8px;border-radius:999px;border:1px solid var(--border);background:var(--muted);color:var(--foreground);font-size:11px;font-weight:500;line-height:1.35;font-variant-numeric:tabular-nums;white-space:nowrap}",
  ".badge-ok,.pill-ok{color:var(--success-foreground);background:color-mix(in srgb,var(--success) 10%,var(--card));border-color:color-mix(in srgb,var(--success) 28%,var(--border))}",
  ".badge-warn,.pill-warn{color:var(--warning-foreground);background:var(--warning-surface);border-color:color-mix(in srgb,var(--warning) 32%,var(--border))}",
  ".badge-err,.pill-err{color:var(--destructive-foreground);background:var(--destructive-surface);border-color:color-mix(in srgb,var(--destructive) 32%,var(--border))}",
  ".badge-info,.pill-info{color:var(--info-foreground);background:color-mix(in srgb,var(--info) 10%,var(--card));border-color:color-mix(in srgb,var(--info) 28%,var(--border))}",
  ".badge-accent,.pill-accent{color:var(--accent);background:color-mix(in srgb,var(--accent) 10%,var(--card));border-color:color-mix(in srgb,var(--accent) 28%,var(--border))}",
  "details.accordion{padding:0;border:1px solid var(--border);border-radius:calc(var(--radius) - 2px);background:var(--card);min-width:0}",
  "details.accordion+details.accordion{margin-top:6px}",
  "details.accordion>summary{list-style:none;display:flex;align-items:center;justify-content:space-between;gap:8px;padding:9px 12px;font-size:13px;font-weight:500;color:var(--foreground);cursor:pointer;word-break:keep-all}",
  "details.accordion>summary::-webkit-details-marker{display:none}",
  "details.accordion>summary::after{content:'';width:7px;height:7px;border-right:1.5px solid var(--muted-foreground);border-bottom:1.5px solid var(--muted-foreground);transform:rotate(-45deg);transition:transform 140ms ease-out;flex:0 0 auto}",
  "details.accordion[open]>summary::after{transform:rotate(45deg)}",
  "details.accordion>*:not(summary){padding:0 12px 10px}",
  ".viz-row{display:flex;flex-wrap:wrap;align-items:center;gap:8px;min-width:0}",
  ".viz-controls{display:flex;flex-wrap:wrap;align-items:center;gap:6px;margin-bottom:10px}",
  ".btn{display:inline-flex;align-items:center;justify-content:center;gap:6px;padding:6px 10px;font-size:12px;font-weight:500;line-height:1.2;color:var(--foreground);background:var(--card);border:1px solid var(--border);border-radius:calc(var(--radius) - 2px);cursor:pointer;text-decoration:none}",
  ".btn:hover:not(:disabled){background:var(--accent-surface)}",
  ".btn:disabled{opacity:0.5;cursor:not-allowed}",
  ".btn-primary{background:var(--primary);color:var(--primary-foreground);border-color:var(--primary)}",
  ".btn-primary:hover:not(:disabled){opacity:0.9}",
  ".nav.nav-pills,[role='tablist'],.segmented{display:inline-flex;flex-wrap:wrap;gap:4px;padding:3px;background:var(--muted);border:1px solid var(--border);border-radius:var(--radius);width:fit-content;max-width:100%}",
  ".nav.nav-pills button,.nav.nav-pills [role='tab'],[role='tablist'] [role='tab'],.segmented button,.segmented label{padding:5px 10px;font-size:12px;font-weight:500;color:var(--muted-foreground);background:transparent;border:1px solid transparent;border-radius:calc(var(--radius) - 3px);cursor:pointer;display:inline-flex;align-items:center;gap:6px}",
  ".nav.nav-pills [aria-selected='true'],.nav.nav-pills .active,[role='tablist'] [role='tab'][aria-selected='true'],[role='tablist'] [role='tab'].active,.segmented [aria-selected='true'],.segmented .active,.segmented input[type='radio']:checked+label{background:var(--card);color:var(--foreground);border-color:var(--border);font-weight:600}",
  ".segmented input[type='radio']{position:absolute;opacity:0;pointer-events:none}",
  ".viz-table-wrap,.viz-scroll-x{width:100%;max-width:100%;overflow-x:auto;-webkit-overflow-scrolling:touch;touch-action:pan-x pan-y}",
  ".table{width:100%;border-collapse:collapse;font-size:13px;font-variant-numeric:tabular-nums}",
  ".table th,.table td{padding:7px 10px;border-bottom:1px solid var(--border);text-align:left}",
  ".table th{font-size:11px;font-weight:600;color:var(--muted-foreground);background:var(--muted)}",
  ".viz-table-wrap thead th{position:sticky;top:0;z-index:1;background:var(--muted)}",
  ".table tbody tr:hover{background:var(--accent-surface)}",
  ".table .num,table .num{text-align:right;font-variant-numeric:tabular-nums}",
  ".density-compact,#goat-viz-root[data-density='compact']{font-size:0.92em}",
  ".density-compact .card,.density-compact .stat-card,#goat-viz-root[data-density='compact'] .card,#goat-viz-root[data-density='compact'] .stat-card{padding:8px 10px}",
  ".density-compact .viz-grid,.density-compact .stat-grid,.density-compact .split-2,.density-compact .split-3,.density-compact .diff-grid,#goat-viz-root[data-density='compact'] .viz-grid,#goat-viz-root[data-density='compact'] .stat-grid,#goat-viz-root[data-density='compact'] .split-2,#goat-viz-root[data-density='compact'] .split-3,#goat-viz-root[data-density='compact'] .diff-grid{gap:6px}",
  ".density-compact .table th,.density-compact .table td,#goat-viz-root[data-density='compact'] .table th,#goat-viz-root[data-density='compact'] .table td{padding:4px 8px}",
  ".viz-editorial{line-height:1.6}",
  ".viz-editorial h1,.viz-editorial h2{font-weight:500;letter-spacing:-0.025em}",
  ".viz-console{font-variant-numeric:tabular-nums}",
  ".viz-console .stat-value,.viz-console .bar-value,.viz-console td{font-family:var(--font-mono)}",
  "@media (pointer:coarse){.btn,.nav.nav-pills button,.nav.nav-pills [role='tab'],[role='tablist'] [role='tab'],.segmented button,.segmented label,details.accordion>summary,input,select{min-height:44px;min-width:44px}input,select,textarea{font-size:max(16px,1rem)}}",
  "}",
].join("");

const DEFAULT_DARK_THEME = htmlRenderTheme(GOAT_DARK_THEME_COLORS, "dark");
const DEFAULT_LIGHT_THEME = htmlRenderTheme(GOAT_LIGHT_THEME_COLORS, "light");
const DEFAULT_THEME_CSS = `${rootRule(DEFAULT_DARK_THEME)}@media (prefers-color-scheme: light){${rootRule(DEFAULT_LIGHT_THEME)}}${GOAT_VIZ_KIT_CSS}`;

/**
 * Canonical GOAT 2 Visualize Bootstrap v2 runtime script.
 * Aligned with `crates/goat2-host-assets/src/assets/html_bootstrap.html` so
 * `viz-v4-merge` can wire single-SSOT seamlessly.
 */
const GOAT_VIZ_BOOTSTRAP_SCRIPT = [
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
  `var styleEl=document.getElementById("goat-theme"),vizRoot=document.getElementById("goat-viz-root"),baseCss=${JSON.stringify(GOAT_VIZ_KIT_CSS)},codeMap=${JSON.stringify(EVENT_CODE_SHORTCUT_KEYS)};`,
  "function getVizRoot(){if(!vizRoot)vizRoot=document.getElementById('goat-viz-root');return vizRoot||document.body;}",
  "var hostPort=null,readySent=false,lastSeq=-1,finalReported=false,lastReportedH=0,reportTimes=[],uniqueHeights=new Set(),frozenUntil=0,lastVpH=window.innerHeight||0,vhLoopCount=0,measureRaf=0,shortcuts=[],blockedShortcuts=[],linkSeq=0,allowCdn=Boolean(document.documentElement&&(aGet(document.documentElement,'data-goat-allow-cdn')==='true'||aGet(document.documentElement,'data-goat-allow-cdn')==='1')),userPinnedTabs=ObjCreate(null),defaultTabs=ObjCreate(null);",
  'var nativeRaf=typeof window.requestAnimationFrame==="function"?window.requestAnimationFrame.bind(window):null,nativeCaf=typeof window.cancelAnimationFrame==="function"?window.cancelAnimationFrame.bind(window):null,nativeSetInterval=typeof window.setInterval==="function"?window.setInterval.bind(window):null;',
  'var hostVis=true,docVis=document.visibilityState!=="hidden",vizPaused=false,rafSeq=1,pausedRafs=[],liveRafs=ObjCreate(null);',
  'function flushPausedRafs(){if(vizPaused||pausedRafs.length===0||!nativeRaf)return;var batch=pausedRafs.splice(0,pausedRafs.length);for(var i=0;i<batch.length;i++){(function(en){liveRafs[en.id]=nativeRaf(function(ts){delete liveRafs[en.id];if(vizPaused){pausedRafs.push(en);return;}en.cb(ts);});})(batch[i]);}}',
  'function syncVizPause(){var next=!(hostVis&&docVis);if(next===vizPaused)return;vizPaused=next;if(document.documentElement){if(vizPaused)aSet(document.documentElement,"data-goat-paused","true");else aRem(document.documentElement,"data-goat-paused");}if(!vizPaused)flushPausedRafs();}',
  'function applyVisibility(v){hostVis=v!==false;syncVizPause();}',
  'if(nativeRaf&&nativeCaf){window.requestAnimationFrame=function(cb){if(typeof cb!=="function")return 0;var id=++rafSeq,en={id:id,cb:cb};if(vizPaused){pausedRafs.push(en);return id;}liveRafs[id]=nativeRaf(function(ts){delete liveRafs[id];if(vizPaused){pausedRafs.push(en);return;}cb(ts);});return id;};window.cancelAnimationFrame=function(id){if(liveRafs[id]!==undefined){nativeCaf(liveRafs[id]);delete liveRafs[id];}for(var i=pausedRafs.length-1;i>=0;i--){if(pausedRafs[i].id===id)pausedRafs.splice(i,1);}};}',
  'if(nativeSetInterval){window.setInterval=function(fn,ms){var args=Array.prototype.slice.call(arguments,2);return nativeSetInterval(function(){if(vizPaused)return;if(typeof fn==="function")fn.apply(window,args);},ms);};}',
  'if(document.addEventListener){document.addEventListener("visibilitychange",function(){docVis=document.visibilityState!=="hidden";syncVizPause();});}',
  'function sendHost(raw){var m=nullObj(raw);if(hostPort&&mpPost){try{RApply(mpPost,hostPort,[m]);return;}catch(_e){}}if(rnBridge&&rnPost){try{RApply(rnPost,rnBridge,[RApply(JsonStr,null,[m])]);return;}catch(_e){}}if(window.parent&&window.parent!==window){try{window.parent.postMessage(m,"*");}catch(_e){}}}',
  'function applyTheme(t){if(!t||typeof t!=="object")return;var mode=t.mode==="light"||t.appearance==="light"?"light":"dark",vars=t.tokens||t.variables||(t.styles&&t.styles.variables),hc=t.highContrast===true,rm=t.reducedMotion===true,fs=typeof t.fontScale==="number"&&isFinite(t.fontScale)?Math.min(1.35,Math.max(0.85,t.fontScale)):1,docEl=document.documentElement;if(docEl){docEl.classList.toggle("dark",mode==="dark");docEl.classList.toggle("light",mode==="light");aSet(docEl,"data-theme",mode);if(hc)aSet(docEl,"data-high-contrast","true");else aRem(docEl,"data-high-contrast");if(rm)aSet(docEl,"data-reduced-motion","true");else aRem(docEl,"data-reduced-motion");}if(styleEl&&vars&&typeof vars==="object"){var css=":root{color-scheme:"+mode+";--goat-font-scale:"+fs+";";for(var k in vars){if(RApply(HasOwn,vars,[k])&&/^--[a-z0-9-]+$/.test(k))css+=k+":"+String(vars[k]).replace(/[;{}<>]/g,"")+";";}styleEl.textContent=css+"}"+baseCss;}try{window.dispatchEvent(new CustomEvent("themechange",{detail:{mode:mode,highContrast:hc,reducedMotion:rm,fontScale:fs,tokens:vars||{}}}));}catch(_e){}}',
  `try{var hm=/[#&]${THEME_FRAGMENT_KEY}=([^&]*)/.exec(location.hash||"");if(hm){applyTheme(JSON.parse(decodeURIComponent(hm[1])));if(history&&history.replaceState)history.replaceState(history.state,"",location.pathname+location.search);}}catch(_e){}`,
  'function extractCompleteCssPrefix(css){if(typeof css!=="string"||!css)return "";var d=0,q="",c=false,end=0;for(var i=0;i<css.length;i++){var ch=css.charAt(i);if(c){if(ch==="*"&&css.charAt(i+1)==="/"){c=false;i++;}continue;}if(q){if(ch==="\\\\"){i++;continue;}if(ch===q)q="";continue;}if(ch==="/"&&css.charAt(i+1)==="*"){c=true;i++;continue;}if(ch==="\'"||ch==="\\""){q=ch;continue;}if(ch==="{"){d++;}else if(ch==="}"){if(d>0){d--;if(d===0)end=i+1;}}else if(ch===";"&&d===0){end=i+1;}}return end>0?css.slice(0,end):"";}',
  'function trimUnclosed(html,fin){if(fin||!html)return html||"";var out=html,low=out.toLowerCase();var scIdx=low.lastIndexOf("<script");if(scIdx!==-1&&low.indexOf("</script",scIdx)===-1){out=out.slice(0,scIdx);low=out.toLowerCase();}var stIdx=low.lastIndexOf("<style");if(stIdx!==-1&&low.indexOf("</style",stIdx)===-1){var gtSt=out.indexOf(">",stIdx);if(gtSt===-1){out=out.slice(0,stIdx);}else{var okCss=extractCompleteCssPrefix(out.slice(gtSt+1));out=okCss?out.slice(0,stIdx)+"<style>"+okCss+"</style>":out.slice(0,stIdx);}low=out.toLowerCase();}var cmIdx=out.lastIndexOf("<!--");if(cmIdx!==-1&&out.indexOf("-->",cmIdx+4)===-1)out=out.slice(0,cmIdx);var lt=out.lastIndexOf("<"),gt=out.lastIndexOf(">");if(lt>gt)out=out.slice(0,lt);return out;}',
  'function isUnsafeUrl(name,val){var clean=val.replace(/[\\u0000-\\u0020]+/g,"").toLowerCase();if(!/^(?:javascript|vbscript|data):/i.test(clean))return false;if((name==="src"||name==="xlink:href")&&/^data:image\\/(?:png|jpeg|jpg|gif|webp|avif|bmp|x-icon);/i.test(clean))return false;return true;}',
  'function isDeclarativeTab(el){return Boolean(el&&(aHas(el,"data-tab-target")||(aGet(el,"role")==="tab"&&aHas(el,"aria-controls"))));}',
  'function sanitizeCdnUrl(rawUrl,kind){if(!allowCdn||typeof rawUrl!=="string")return null;var u;try{u=new URL(rawUrl.trim());}catch(_e){return null;}if(u.protocol!=="https:"||u.username||u.password)return null;var h=u.hostname.toLowerCase(),p=u.pathname||"/";if(h==="cdnjs.cloudflare.com"){u.search="";u.hash="";return u.href;}if(h==="cdn.jsdelivr.net"&&p.indexOf("/npm/")===0){u.search="";u.hash="";return u.href;}if(h==="esm.sh"&&kind==="script"){u.search="";u.hash="";return u.href;}if(kind==="style"&&h==="fonts.googleapis.com"&&(p==="/css2"||p==="/css")){var fams=u.searchParams.getAll("family");if(!fams||fams.length===0||fams.length>10)return null;var cp=new URLSearchParams(),tlen=0;for(var i=0;i<fams.length;i++){var fm=String(fams[i]).trim();if(!/^[A-Za-z0-9 +:,;@._-]{1,120}$/.test(fm))return null;tlen+=fm.length;if(tlen>400)return null;cp.append("family",fm);}if(!cp.toString())return null;var dp=u.searchParams.get("display");if(dp&&/^(?:auto|block|swap|fallback|optional)$/i.test(dp))cp.set("display",dp.toLowerCase());u.search=cp.toString();u.hash="";return u.href;}return null;}',
  'function installRuntimeDomGuard(){var sp=typeof HTMLScriptElement!=="undefined"?HTMLScriptElement.prototype:null,lp=typeof HTMLLinkElement!=="undefined"?HTMLLinkElement.prototype:null;var sDesc=sp?ObjGetDesc(sp,"src"):null;if(sp&&sDesc&&sDesc.set){try{ObjDefProp(sp,"src",{configurable:false,enumerable:Boolean(sDesc.enumerable),get:function(){return sDesc.get?RApply(sDesc.get,this,[]):"";},set:function(v){var safe=sanitizeCdnUrl(String(v||""),"script");if(!safe){aRem(this,"src");return;}RApply(sDesc.set,this,[safe]);}});}catch(_e){}}var lHref=lp?ObjGetDesc(lp,"href"):null;if(lp&&lHref&&lHref.set){try{ObjDefProp(lp,"href",{configurable:false,enumerable:Boolean(lHref.enumerable),get:function(){return lHref.get?RApply(lHref.get,this,[]):"";},set:function(v){var rel=String(aGet(this,"rel")||"").trim().toLowerCase();var safe=(rel===""||rel==="stylesheet")?sanitizeCdnUrl(String(v||""),"style"):null;if(!safe){aRem(this,"href");return;}RApply(lHref.set,this,[safe]);}});}catch(_e){}}var lRel=lp?ObjGetDesc(lp,"rel"):null;if(lp&&lRel&&lRel.set){try{ObjDefProp(lp,"rel",{configurable:false,enumerable:Boolean(lRel.enumerable),get:function(){return lRel.get?RApply(lRel.get,this,[]):"";},set:function(v){var rv=String(v||"").trim().toLowerCase();if(rv!=="stylesheet"){aRem(this,"rel");aRem(this,"href");return;}RApply(lRel.set,this,["stylesheet"]);var cur=aGet(this,"href");if(cur!==null&&!sanitizeCdnUrl(cur,"style"))aRem(this,"href");}});}catch(_e){}}function guardAttr(el,name,val,ns){var tag=String(gTagName(el)||"").toUpperCase(),an=String(name||"").toLowerCase(),sv=String(val==null?"":val);if(tag==="SCRIPT"&&an==="src"){var ss=sanitizeCdnUrl(sv,"script");if(!ss){aRem(el,"src");return;}sv=ss;}else if(tag==="LINK"&&an==="rel"){if(sv.trim().toLowerCase()!=="stylesheet"){aRem(el,"rel");aRem(el,"href");return;}sv="stylesheet";var lh=aGet(el,"href");if(lh!==null&&!sanitizeCdnUrl(lh,"style"))aRem(el,"href");}else if(tag==="LINK"&&an==="href"){var lr=String(aGet(el,"rel")||"").trim().toLowerCase(),sh=(lr===""||lr==="stylesheet")?sanitizeCdnUrl(sv,"style"):null;if(!sh){aRem(el,"href");return;}sv=sh;}else if((tag==="BASE"&&an==="href")||(tag==="META"&&an==="http-equiv")||((tag==="IFRAME"||tag==="OBJECT"||tag==="EMBED")&&(an==="src"||an==="data"||an==="srcdoc"))){return;}if(ns!==undefined)return aSetNS(el,ns,name,sv);return aSet(el,name,sv);}if(EP&&mSetAttr){try{ObjDefProp(EP,"setAttribute",{configurable:false,writable:false,value:function(name,val){return guardAttr(this,name,val,undefined);}});}catch(_e){}}if(EP&&mSetAttrNS){try{ObjDefProp(EP,"setAttributeNS",{configurable:false,writable:false,value:function(ns,name,val){return guardAttr(this,name,val,ns);}});}catch(_e){}}}installRuntimeDomGuard();',
  'function sanitizeStyleText(css){if(typeof css!=="string"||!css)return "";var out=css.replace(/@charset\\b[^;]*(?:;|$)/gi,"").replace(/@import\\b[^;]*(?:;|$)/gi,"").replace(/url\\s*\\(\\s*([\'"\\s]?)(?:(?:https?:)?\\/\\/|javascript:|vbscript:)[^)]*\\1\\s*\\)/gi,"none").trim();return out?"@layer goat-user{"+out+"}":"";}',
  'function stripPartialAttrs(el,fin){if(!el||gNodeType(el)!==1)return;var attrs=gAttrs(el);if(attrs){for(var i=attrs.length-1;i>=0;i--){var a=attrs[i],n=gAttrName(a).toLowerCase(),ns=gAttrNs(a),loc=gAttrLocal(a),v=gAttrVal(a)||"";var stripEvent=!fin&&n.indexOf("on")===0;if(stripEvent||n==="srcdoc"||((n==="href"||n==="src"||n==="action"||n==="formaction"||n==="xlink:href")&&isUnsafeUrl(n,v))){if(ns)aRemNS(el,ns,loc);else aRem(el,gAttrName(a));}}}if(!fin){var tag=String(gTagName(el)||"").toUpperCase();if(tag==="BUTTON"||tag==="INPUT"||tag==="SELECT"||tag==="TEXTAREA"){if(!isDeclarativeTab(el)&&!aHas(el,"disabled")){aSet(el,"disabled","");aSet(el,"data-goat-stream-disabled","1");}}else if(tag==="A"){aSet(el,"aria-disabled","true");aSet(el,"data-goat-stream-disabled","1");}if(aHas(el,"contenteditable")){aSet(el,"data-goat-stream-ce",aGet(el,"contenteditable")||"");aSet(el,"contenteditable","false");}}var kids=gChildNodes(el);for(var j=0;j<kids.length;j++){if(gNodeType(kids[j])===1)stripPartialAttrs(kids[j],fin);}}',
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
  `function runScriptsSeq(root,scripts){function step(idx){if(idx>=scripts.length){scheduleMeasure();return;}var en=scripts[idx];if(en.type&&en.type!=="text/javascript"&&en.type!=="application/javascript"&&en.type!=="module"){step(idx+1);return;}try{var ex=document.createElement("script");if(en.type)ex.type=en.type;if(en.src){ex.async=false;ex.src=en.src;ex.onload=function(){step(idx+1);};ex.onerror=function(){step(idx+1);};nAppend(root,ex);return;}ex.textContent=en.text;nAppend(root,ex);}catch(err){sendHost({type:${JSON.stringify(GOAT_VIZ_ERROR_TYPE)},kind:"script",message:String(err&&err.message?err.message:err)});}step(idx+1);}step(0);}`,
  `function applyPatch(p){if(!p||typeof p!=="object")return;var seq=typeof p.seq==="number"?p.seq:lastSeq+1;if(seq<lastSeq)return;lastSeq=seq;var fin=p.isFinal===true;var root=getVizRoot();if(!root)return;var raw=typeof p.html==="string"?p.html:"";if(raw.length>${WIDGET_STREAM_MAX_BYTES})raw=raw.slice(0,${WIDGET_STREAM_MAX_BYTES});var tpl=document.createElement("template");tpl.innerHTML=trimUnclosed(raw,fin);var blocked=Array.prototype.slice.call(tpl.content.querySelectorAll("meta[http-equiv],base,link,iframe,object,embed"));for(var b=0;b<blocked.length;b++){var bel=blocked[b];if(String(gTagName(bel)||"").toUpperCase()==="LINK"&&allowCdn){var rel=String(aGet(bel,"rel")||"").trim().toLowerCase(),safeHref=rel==="stylesheet"?sanitizeCdnUrl(aGet(bel,"href")||"","style"):null;if(safeHref){aSet(bel,"href",safeHref);continue;}}var bp=gParentNode(bel);if(bp)nRemove(bp,bel);}var styles=tpl.content.querySelectorAll("style");for(var st=0;st<styles.length;st++){styles[st].textContent=sanitizeStyleText(styles[st].textContent||"");}var scripts=[],found=Array.prototype.slice.call(tpl.content.querySelectorAll("script"));for(var i=0;i<found.length;i++){var sc=found[i],rawSrc=aGet(sc,"src");if(rawSrc!==null){var safeSrc=sanitizeCdnUrl(rawSrc,"script");if(safeSrc)scripts.push({type:sc.type||"",src:safeSrc,text:""});}else{scripts.push({type:sc.type||"",src:null,text:sc.textContent||""});}var sp=gParentNode(sc);if(sp)nRemove(sp,sc);}var topKids=gChildNodes(tpl.content);for(var c=0;c<topKids.length;c++){if(gNodeType(topKids[c])===1)stripPartialAttrs(topKids[c],fin);}syncChildren(root,tpl.content,fin);syncStreamingTabs(root,fin);if(fin){unlockControls(root);if(aGet(root,"data-goat-executed")!=="1"){aSet(root,"data-goat-executed","1");if(typeof p.runtimeJs==="string"&&p.runtimeJs.length>0&&!window.__goatChartRuntimeLoaded){window.__goatChartRuntimeLoaded=true;try{var rt=document.createElement("script");rt.id="goat-viz-chart-runtime";rt.textContent=p.runtimeJs;nAppend(document.head||root,rt);}catch(err){sendHost({type:${JSON.stringify(GOAT_VIZ_ERROR_TYPE)},kind:"script",message:String(err&&err.message?err.message:err)});}}runScriptsSeq(root,scripts);}}var emitFinal=fin&&!finalReported;if(emitFinal)finalReported=true;measureAndReport(emitFinal);}`,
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

export const GOAT_VIZ_BOOTSTRAP_HTML = `<style id="goat-theme">${DEFAULT_THEME_CSS}</style><script>${GOAT_VIZ_BOOTSTRAP_SCRIPT}</script>`;

export interface LiveVisualShellOptions {
  readonly allowCdn?: boolean | undefined;
  readonly compact?: boolean | undefined;
}

/**
 * Builds the 1-time opaque-origin `srcdoc` HTML shell for `LiveVisualFrame`.
 * Never reassigned per streaming token — incremental fragments stream over `MessageChannel` (`goat/patch`).
 */
export function buildLiveVisualShellHtml(
  initialTheme?: HtmlRenderTheme,
  options?: LiveVisualShellOptions,
): string {
  const mode = initialTheme?.appearance === "light" ? "light" : "dark";
  const hcAttr = initialTheme?.highContrast === true ? ' data-high-contrast="true"' : "";
  const rmAttr = initialTheme?.reducedMotion === true ? ' data-reduced-motion="true"' : "";
  const cdnEnabled = options?.allowCdn === true;
  const cdnAttr = cdnEnabled ? ' data-goat-allow-cdn="true"' : "";
  const densityAttr = options?.compact === true ? ' data-density="compact"' : "";
  const csp = cdnEnabled ? GOAT_VIZ_CDN_CSP : GOAT_VIZ_CSP;
  const initialStyle = initialTheme
    ? `<style id="goat-theme">${rootRule(initialTheme)}${GOAT_VIZ_KIT_CSS}</style><script>${GOAT_VIZ_BOOTSTRAP_SCRIPT}</script>`
    : GOAT_VIZ_BOOTSTRAP_HTML;
  return [
    "<!doctype html>",
    `<html class="${mode}" data-theme="${mode}"${hcAttr}${rmAttr}${cdnAttr}>`,
    "<head>",
    '<meta charset="utf-8">',
    '<meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover">',
    '<meta http-equiv="x-dns-prefetch-control" content="off">',
    `<meta http-equiv="Content-Security-Policy" content="${csp}">`,
    initialStyle,
    "</head>",
    `<body><div id="goat-viz-root"${densityAttr}></div></body>`,
    "</html>",
  ].join("");
}
