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

export function parseLiveHtmlFenceMeta(meta: string | undefined): {
  readonly mode: WidgetDisplayMode;
  readonly title: string | null;
} {
  if (!meta) return { mode: "inline", title: null };
  const trimmed = meta.trim();
  if (!trimmed) return { mode: "inline", title: null };
  const mode: WidgetDisplayMode = /(?:^|\s)(?:mode=)?wide(?:\s|$)/i.test(trimmed)
    ? "wide"
    : "inline";
  const titleMatch = /(?:^|\s)title=(?:"([^"]+)"|'([^']+)'|(\S+))/i.exec(trimmed);
  const title = titleMatch?.[1] ?? titleMatch?.[2] ?? titleMatch?.[3] ?? null;
  return { mode, title };
}

/**
 * Trims incomplete trailing HTML tag fragments and unclosed `<style>` blocks
 * during streaming so the offscreen `<template>` parser never flickers or drops
 * styles mid-token.
 */
export function trimIncompleteHtmlTail(html: string, isFinal: boolean): string {
  if (isFinal || html.length === 0) return html;
  let out = html;
  let lower = out.toLowerCase();
  for (const tag of ["style", "script"] as const) {
    const openIdx = lower.lastIndexOf(`<${tag}`);
    if (openIdx !== -1 && lower.indexOf(`</${tag}>`, openIdx) === -1) {
      out = out.slice(0, openIdx);
      lower = out.toLowerCase();
    }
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
  readonly fullscreen?: boolean | undefined;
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

export function goatVizThemeMessage(
  theme: HtmlRenderTheme,
  options?: { readonly fullscreen?: boolean | undefined },
): GoatVizThemeMessage {
  return {
    type: GOAT_VIZ_THEME_TYPE,
    mode: theme.appearance,
    highContrast: theme.highContrast === true,
    reducedMotion: theme.reducedMotion === true,
    fontScale:
      typeof theme.fontScale === "number" && Number.isFinite(theme.fontScale)
        ? theme.fontScale
        : 1,
    ...(typeof options?.fullscreen === "boolean" ? { fullscreen: options.fullscreen } : {}),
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
  // Visualize pages load images only from data: and blob: (CSP img-src); local workspace images
  // arrive inlined as data:image/. The lightbox renders outside that CSP, so a remote URL here
  // would let a page make the app fetch it (and reveal the reader's IP).
  if (typeof src !== "string" || !/^data:image\//i.test(src)) return undefined;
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
 * Strict zero-egress CSP embedded in the opaque-origin srcdoc shell.
 * Sandbox flags (`allow-scripts allow-forms`, never `allow-same-origin`) are enforced
 * on the host `<iframe>` element and Rust `HTML_CSP` HTTP response header.
 */
export const GOAT_VIZ_CSP =
  "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; connect-src blob: data:; worker-src 'none'; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'";

function rootRule(theme: HtmlRenderTheme): string {
  const declarations = Object.entries(theme.variables)
    .map(([name, value]) => `${name}:${value};`)
    .join("");
  return `:root{color-scheme:${theme.appearance};${declarations}}`;
}

const GOAT_VIZ_KIT_CSS = [
  "*,*::before,*::after{box-sizing:border-box}",
  "html{background:transparent;color:var(--foreground);font-family:var(--font-sans);font-size:calc(14px * var(--goat-font-scale,1));line-height:1.5;-webkit-font-smoothing:antialiased;-webkit-text-size-adjust:100%;scrollbar-width:none}",
  "html::-webkit-scrollbar{display:none}",
  "body{margin:0;padding:0;background:transparent;color:var(--foreground);overflow-x:hidden}",
  "body.goat-fullscreen{background:var(--background);padding:16px;padding-bottom:calc(16px + env(safe-area-inset-bottom,0px))}",
  "#goat-viz-root{width:100%;min-width:0;overflow-y:hidden;touch-action:pan-y}",
  "code,kbd,pre,samp{font-family:var(--font-mono)}",
  ":where(:focus-visible){outline:2px solid var(--ring)}:focus-visible{outline-width:2px!important;outline-offset:-2px!important}",
  ":where(img:not(a[href] img,button img)){cursor:zoom-in;max-width:100%;height:auto}",
  "html[data-high-contrast='true']{--muted-foreground:#2e2e2e;--border:#bdbdbd;--input:#8f8f8f}",
  "html.dark[data-high-contrast='true']{--foreground:#ffffff;--muted-foreground:#d6d6d6;--border:rgba(255,255,255,0.26);--input:rgba(255,255,255,0.34)}",
  "html[data-reduced-motion='true'] *,html[data-reduced-motion='true'] *::before,html[data-reduced-motion='true'] *::after{animation-duration:0.001ms!important;animation-iteration-count:1!important;transition-duration:0.001ms!important;scroll-behavior:auto!important}",
  ".viz-grid{display:grid;gap:10px;grid-template-columns:repeat(auto-fit,minmax(min(100%,144px),1fr))}",
  ".card{background:var(--card);color:var(--card-foreground);border:1px solid var(--border);border-radius:var(--radius);padding:12px 14px;box-shadow:none}",
  ".viz-stat{display:flex;flex-direction:column;gap:2px;font-variant-numeric:tabular-nums}",
  ".viz-stat-value{font-size:clamp(1.2rem,3.5vw,1.65rem);font-weight:600;line-height:1.2;font-variant-numeric:tabular-nums}",
  ".viz-stat-label{font-size:12px;color:var(--muted-foreground)}",
  ".viz-row{display:flex;flex-wrap:wrap;align-items:center;gap:8px}",
  ".viz-controls{display:flex;flex-wrap:wrap;align-items:center;gap:6px;margin-bottom:10px}",
  ".btn{display:inline-flex;align-items:center;justify-content:center;gap:6px;padding:6px 10px;font-family:inherit;font-size:12px;font-weight:500;line-height:1.2;color:var(--foreground);background:var(--card);border:1px solid var(--border);border-radius:calc(var(--radius) - 2px);cursor:pointer;text-decoration:none}",
  ".btn:hover:not(:disabled){background:var(--accent-surface)}",
  ".btn:disabled{opacity:0.5;cursor:not-allowed}",
  ".btn-primary{background:var(--primary);color:var(--primary-foreground);border-color:var(--primary)}",
  ".btn-primary:hover:not(:disabled){opacity:0.9}",
  ".nav.nav-pills{display:inline-flex;flex-wrap:wrap;gap:4px;padding:3px;background:var(--muted);border:1px solid var(--border);border-radius:var(--radius)}",
  ".nav.nav-pills button,.nav.nav-pills [role='tab']{padding:5px 10px;font-family:inherit;font-size:12px;font-weight:500;color:var(--muted-foreground);background:transparent;border:0;border-radius:calc(var(--radius) - 3px);cursor:pointer}",
  ".nav.nav-pills [aria-selected='true'],.nav.nav-pills .active{background:var(--card);color:var(--foreground);border:1px solid var(--border)}",
  ".viz-table-wrap,.viz-scroll-x{width:100%;max-width:100%;overflow-x:auto;-webkit-overflow-scrolling:touch;touch-action:pan-x pan-y}",
  ".table{width:100%;border-collapse:collapse;font-size:13px;font-variant-numeric:tabular-nums}",
  ".table th,.table td{padding:7px 10px;border-bottom:1px solid var(--border);text-align:left}",
  ".table th{font-size:12px;font-weight:600;color:var(--muted-foreground);background:var(--muted)}",
  "[data-goat-stream-enter]{animation:goat-viz-enter 140ms ease-out}",
  "@keyframes goat-viz-enter{from{opacity:0}to{opacity:1}}",
  "@media (pointer:coarse){.btn,.nav.nav-pills button,.nav.nav-pills [role='tab'],input,select{min-height:44px;min-width:44px}input,select,textarea{font-size:max(16px,1rem)}}",
  "#goat-viz-tooltip{position:fixed;z-index:9999;pointer-events:none;max-width:260px;padding:5px 8px;font-size:12px;line-height:1.35;color:var(--popover-foreground);background:var(--popover);border:1px solid var(--border);border-radius:6px;display:none}",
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
  "var hostPort=null,readySent=false,lastSeq=-1,finalReported=false,lastReportedH=0,reportTimes=[],uniqueHeights=new Set(),frozenUntil=0,lastVpH=window.innerHeight||0,vhLoopCount=0,measureRaf=0,shortcuts=[],blockedShortcuts=[],linkSeq=0;",
  'function sendHost(raw){var m=nullObj(raw);if(hostPort&&mpPost){try{RApply(mpPost,hostPort,[m]);return;}catch(_e){}}if(rnBridge&&rnPost){try{RApply(rnPost,rnBridge,[RApply(JsonStr,null,[m])]);return;}catch(_e){}}if(window.parent&&window.parent!==window){try{window.parent.postMessage(m,"*");}catch(_e){}}}',
  'function applyTheme(t){if(!t||typeof t!=="object")return;var mode=t.mode==="light"||t.appearance==="light"?"light":"dark",vars=t.tokens||t.variables||(t.styles&&t.styles.variables),hc=t.highContrast===true,rm=t.reducedMotion===true,fs=typeof t.fontScale==="number"&&isFinite(t.fontScale)?Math.min(1.35,Math.max(0.85,t.fontScale)):1,docEl=document.documentElement;if(docEl){docEl.classList.toggle("dark",mode==="dark");docEl.classList.toggle("light",mode==="light");aSet(docEl,"data-theme",mode);if(hc)aSet(docEl,"data-high-contrast","true");else aRem(docEl,"data-high-contrast");if(rm)aSet(docEl,"data-reduced-motion","true");else aRem(docEl,"data-reduced-motion");}if(typeof t.fullscreen==="boolean"&&document.body){document.body.classList.toggle("goat-fullscreen",t.fullscreen);}if(styleEl&&vars&&typeof vars==="object"){var css=":root{color-scheme:"+mode+";--goat-font-scale:"+fs+";";for(var k in vars){if(RApply(HasOwn,vars,[k])&&/^--[a-z0-9-]+$/.test(k))css+=k+":"+String(vars[k]).replace(/[;{}<>]/g,"")+";";}styleEl.textContent=css+"}"+baseCss;}try{window.dispatchEvent(new CustomEvent("themechange",{detail:{mode:mode,highContrast:hc,reducedMotion:rm,fontScale:fs,tokens:vars||{}}}));}catch(_e){}}',
  `try{var hm=/[#&]${THEME_FRAGMENT_KEY}=([^&]*)/.exec(location.hash||"");if(hm){applyTheme(JSON.parse(decodeURIComponent(hm[1])));if(history&&history.replaceState)history.replaceState(history.state,"",location.pathname+location.search);}}catch(_e){}`,
  'function trimUnclosed(html,fin){if(fin||!html)return html||"";var out=html,low=out.toLowerCase(),tags=["style","script"];for(var ti=0;ti<tags.length;ti++){var tk=tags[ti],sIdx=low.lastIndexOf("<"+tk);if(sIdx!==-1&&low.indexOf("</"+tk+">",sIdx)===-1){out=out.slice(0,sIdx);low=out.toLowerCase();}}var lt=out.lastIndexOf("<"),gt=out.lastIndexOf(">");if(lt>gt)out=out.slice(0,lt);return out;}',
  'function isUnsafeUrl(name,val){var clean=val.replace(/[\\u0000-\\u0020]+/g,"").toLowerCase();if(!/^(?:javascript|vbscript|data):/i.test(clean))return false;if((name==="src"||name==="xlink:href")&&/^data:image\\/(?:png|jpeg|jpg|gif|webp|avif|bmp|x-icon);/i.test(clean))return false;return true;}',
  'function stripPartialAttrs(el,fin){if(!el||gNodeType(el)!==1)return;var attrs=gAttrs(el);if(attrs){for(var i=attrs.length-1;i>=0;i--){var a=attrs[i],n=gAttrName(a).toLowerCase(),ns=gAttrNs(a),loc=gAttrLocal(a),v=gAttrVal(a)||"";var stripEvent=!fin&&n.indexOf("on")===0;if(stripEvent||n==="srcdoc"||((n==="href"||n==="src"||n==="action"||n==="formaction"||n==="xlink:href")&&isUnsafeUrl(n,v))){if(ns)aRemNS(el,ns,loc);else aRem(el,gAttrName(a));}}}if(!fin){var tag=String(gTagName(el)||"").toUpperCase();if(tag==="BUTTON"||tag==="INPUT"||tag==="SELECT"||tag==="TEXTAREA"){if(!aHas(el,"disabled")){aSet(el,"disabled","");aSet(el,"data-goat-stream-disabled","1");}}else if(tag==="A"){aSet(el,"aria-disabled","true");aSet(el,"data-goat-stream-disabled","1");}if(aHas(el,"contenteditable")){aSet(el,"data-goat-stream-ce",aGet(el,"contenteditable")||"");aSet(el,"contenteditable","false");}}var kids=gChildNodes(el);for(var j=0;j<kids.length;j++){if(gNodeType(kids[j])===1)stripPartialAttrs(kids[j],fin);}}',
  'function unlockControls(root){if(!root||!root.querySelectorAll)return;var dis=root.querySelectorAll("[data-goat-stream-disabled]");for(var i=0;i<dis.length;i++){var n=dis[i];aRem(n,"data-goat-stream-disabled");if(String(gTagName(n)||"").toUpperCase()==="A")aRem(n,"aria-disabled");else aRem(n,"disabled");}var ces=root.querySelectorAll("[data-goat-stream-ce]");for(var k=0;k<ces.length;k++){var c=ces[k],o=aGet(c,"data-goat-stream-ce");aRem(c,"data-goat-stream-ce");if(o!==null)aSet(c,"contenteditable",o);}}',
  'function syncNode(cur,next,fin){var nt=gNodeType(cur);if(nt!==gNodeType(next))return false;if(nt===3||nt===8){var nv=gNodeVal(next);if(gNodeVal(cur)!==nv)cur.nodeValue=nv;return true;}if(nt!==1||gTagName(cur)!==gTagName(next)||gNsUri(cur)!==gNsUri(next))return false;var cAttrs=gAttrs(cur),nAttrs=gAttrs(next);for(var i=cAttrs.length-1;i>=0;i--){var ca=cAttrs[i],cn=gAttrName(ca),cns=gAttrNs(ca),cloc=gAttrLocal(ca);if(cn==="data-goat-stream-enter")continue;if(cns?!aHasNS(next,cns,cloc):!aHas(next,cn)){if(cns)aRemNS(cur,cns,cloc);else aRem(cur,cn);}}for(var j=0;j<nAttrs.length;j++){var na=nAttrs[j],nn=gAttrName(na),nns=gAttrNs(na),nloc=gAttrLocal(na),nval=gAttrVal(na);if(nns){if(aGetNS(cur,nns,nloc)!==nval)aSetNS(cur,nns,nn,nval);}else{if(aGet(cur,nn)!==nval)aSet(cur,nn,nval);}}syncChildren(cur,next,fin);return true;}',
  'function syncChildren(target,source,fin){var src=Array.prototype.slice.call(gChildNodes(source)),tKids=gChildNodes(target);for(var i=0;i<src.length;i++){var next=src[i],cur=tKids[i];if(!cur){if(!fin&&gNodeType(next)===1&&aGet(document.documentElement,"data-reduced-motion")!=="true"){aSet(next,"data-goat-stream-enter","1");next.addEventListener("animationend",function(){aRem(this,"data-goat-stream-enter");},{once:true});}nAppend(target,next);}else if(!syncNode(cur,next,fin)){nReplace(target,next,cur);}}if(fin){while(gChildNodes(target).length>src.length)nRemove(target,gLastChild(target));}}',
  'function initTabsAndTooltips(root){if(!root||!root.querySelectorAll)return;var btns=root.querySelectorAll("[data-tab-target]");for(var i=0;i<btns.length;i++){var btn=btns[i];if(aGet(btn,"data-goat-tab-bound")==="1")continue;aSet(btn,"data-goat-tab-bound","1");btn.addEventListener("click",function(ev){var b=ev.currentTarget,tid=aGet(b,"data-tab-target"),grp=b.closest(".nav")||root,sibs=grp.querySelectorAll("[data-tab-target]");for(var s=0;s<sibs.length;s++){var sb=sibs[s],sel=sb===b;aSet(sb,"aria-selected",sel?"true":"false");sb.classList.toggle("active",sel);var pid=aGet(sb,"data-tab-target"),p=pid?root.querySelector(\'[data-tab-panel="\'+pid+\'"]\'):null;if(p)p.hidden=!sel;}if(tid){var ap=root.querySelector(\'[data-tab-panel="\'+tid+\'"]\');if(ap)ap.hidden=false;}scheduleMeasure();});}}',
  `function applyPatch(p){if(!p||typeof p!=="object")return;var seq=typeof p.seq==="number"?p.seq:lastSeq+1;if(seq<lastSeq)return;lastSeq=seq;var fin=p.isFinal===true;var root=getVizRoot();if(!root)return;var raw=typeof p.html==="string"?p.html:"";if(raw.length>${WIDGET_STREAM_MAX_BYTES})raw=raw.slice(0,${WIDGET_STREAM_MAX_BYTES});var tpl=document.createElement("template");tpl.innerHTML=trimUnclosed(raw,fin);var blocked=tpl.content.querySelectorAll("meta[http-equiv],base,link,iframe,object,embed");for(var b=0;b<blocked.length;b++){var bp=gParentNode(blocked[b]);if(bp)nRemove(bp,blocked[b]);}var scripts=[],found=tpl.content.querySelectorAll("script");for(var i=0;i<found.length;i++){var sc=found[i];scripts.push({type:sc.type||"",text:sc.textContent||""});var sp=gParentNode(sc);if(sp)nRemove(sp,sc);}var topKids=gChildNodes(tpl.content);for(var c=0;c<topKids.length;c++){if(gNodeType(topKids[c])===1)stripPartialAttrs(topKids[c],fin);}syncChildren(root,tpl.content,fin);if(fin){unlockControls(root);if(aGet(root,"data-goat-executed")!=="1"){aSet(root,"data-goat-executed","1");if(typeof p.runtimeJs==="string"&&p.runtimeJs.length>0&&!window.__goatChartRuntimeLoaded){window.__goatChartRuntimeLoaded=true;try{var rt=document.createElement("script");rt.id="goat-viz-chart-runtime";rt.textContent=p.runtimeJs;nAppend(document.head||root,rt);}catch(err){sendHost({type:${JSON.stringify(GOAT_VIZ_ERROR_TYPE)},kind:"script",message:String(err&&err.message?err.message:err)});}}for(var s=0;s<scripts.length;s++){var en=scripts[s];if(en.type&&en.type!=="text/javascript"&&en.type!=="application/javascript"&&en.type!=="module")continue;try{var ex=document.createElement("script");if(en.type)ex.type=en.type;ex.textContent=en.text;nAppend(root,ex);}catch(err){sendHost({type:${JSON.stringify(GOAT_VIZ_ERROR_TYPE)},kind:"script",message:String(err&&err.message?err.message:err)});}}}initTabsAndTooltips(root);}var emitFinal=fin&&!finalReported;if(emitFinal)finalReported=true;measureAndReport(emitFinal);}`,
  'function measureContentHeight(){var root=getVizRoot(),docEl=document.documentElement,body=document.body,h=0;if(root&&typeof root.getBoundingClientRect==="function"){var r=root.getBoundingClientRect();h=Math.max(root.scrollHeight||0,Math.ceil(r.height||0));}else if(docEl){h=Math.max(docEl.scrollHeight||0,body?body.scrollHeight||0:0,typeof docEl.getBoundingClientRect==="function"?Math.ceil(docEl.getBoundingClientRect().height||0):0);}var vpH=window.innerHeight||0;if(vpH>0&&Math.abs(h-vpH)<=1&&vpH>lastVpH){vhLoopCount++;if(vhLoopCount>=2&&root&&root.style){root.style.minHeight="0px";root.style.height="auto";h=Math.min(h,Math.ceil(root.scrollHeight||vpH));}}else{vhLoopCount=0;}lastVpH=vpH;return Math.min(20000,Math.max(0,Math.ceil(h)));}',
  `function measureAndReport(forceFinal){var now=Date.now(),h=measureContentHeight(),root=getVizRoot(),hasText=root&&root.textContent&&root.textContent.trim().length>0;if(!readySent&&(h>=${LIVE_VISUAL_READY_MIN_HEIGHT_PX}||hasText)){readySent=true;sendHost({type:${JSON.stringify(GOAT_VIZ_READY_TYPE)},height:Math.max(${LIVE_VISUAL_READY_MIN_HEIGHT_PX},h)});}if(h<24)return;if(!forceFinal&&now<frozenUntil)return;if(!forceFinal&&Math.abs(h-lastReportedH)<=4)return;reportTimes.push(now);uniqueHeights.add(h);while(reportTimes.length>0&&now-reportTimes[0]>2000)reportTimes.shift();if(!forceFinal&&reportTimes.length>40&&uniqueHeights.size<=8){frozenUntil=now+2000;reportTimes=[];uniqueHeights.clear();return;}if(reportTimes.length<=1)uniqueHeights.clear();lastReportedH=h;sendHost({type:${JSON.stringify(GOAT_VIZ_SIZE_TYPE)},height:h,isFinal:forceFinal===true});if(!hostPort&&window.parent&&window.parent!==window)sendHost({jsonrpc:"2.0",method:${JSON.stringify(SIZE_CHANGED_METHOD)},params:{height:h}});}`,
  'function scheduleMeasure(){if(measureRaf)return;if(typeof requestAnimationFrame==="function"){measureRaf=requestAnimationFrame(function(){measureRaf=0;measureAndReport(false);});}else{measureAndReport(false);}}',
  `function onHostMessage(ev){var d=getData(ev);if(!d||typeof d!=="object")return;if(d.type===${JSON.stringify(GOAT_VIZ_PATCH_TYPE)}){applyPatch(d);return;}if(d.type===${JSON.stringify(GOAT_VIZ_THEME_TYPE)}){applyTheme(d);return;}var p=d.params;if(d.jsonrpc==="2.0"&&d.method===${JSON.stringify(HOST_CONTEXT_CHANGED_METHOD)}&&p&&p.styles){applyTheme({mode:p.theme,highContrast:p.highContrast,reducedMotion:p.reducedMotion,fontScale:p.fontScale,tokens:p.styles.variables});return;}if(d.jsonrpc==="2.0"&&d.method===${JSON.stringify(GOAT_SHORTCUTS_METHOD)}&&p&&Array.isArray(p.shortcuts)&&Array.isArray(p.blocked)){shortcuts=p.shortcuts;blockedShortcuts=p.blocked;}}`,
  `window.addEventListener("message",function(ev){if(getSource(ev)!==window.parent)return;var d=getData(ev);if(d&&d.type===${JSON.stringify(GOAT_VIZ_HANDSHAKE_TYPE)}){var ports=getPorts(ev);if(ports&&ports[0]&&mpAdd&&mpStart){hostPort=ports[0];RApply(mpAdd,hostPort,["message",onHostMessage]);RApply(mpStart,hostPort,[]);scheduleMeasure();}return;}onHostMessage(ev);});`,
  'try{ObjDefProp(window,"__goatVizPatch",{value:applyPatch,writable:false,configurable:false});ObjDefProp(window,"__goatVizTheme",{value:applyTheme,writable:false,configurable:false});ObjDefProp(window,"__goatVizApplyTheme",{value:applyTheme,writable:false,configurable:false});}catch(_e){}',
  `window.addEventListener("error",function(ev){var msg=String((ev&&ev.message)||"Runtime error");if(msg.indexOf("ResizeObserver loop")!==-1)return;sendHost({type:${JSON.stringify(GOAT_VIZ_ERROR_TYPE)},kind:"runtime",message:msg,line:ev&&typeof ev.lineno==="number"?ev.lineno:undefined});});`,
  `window.addEventListener("unhandledrejection",function(ev){var r=ev&&ev.reason,msg=r&&r.message?String(r.message):String(r||"Unhandled promise rejection");if(msg.indexOf("ResizeObserver loop")!==-1)return;sendHost({type:${JSON.stringify(GOAT_VIZ_ERROR_TYPE)},kind:"promise",message:msg});});`,
  `document.addEventListener("click",function(e){var path=e.composedPath?e.composedPath():[e.target],link=null;for(var i=0;i<path.length;i++){var n=path[i];if(n&&n.matches&&n.matches("a[href]")){link=n;break;}}if(!link)return;var rawHref=aGet(link,"href")||"";if(rawHref.charAt(0)==="#"){e.preventDefault();var tid=rawHref.slice(1),tgt=tid?document.getElementById(tid):null;if(tgt&&tgt.scrollIntoView)tgt.scrollIntoView({behavior:aGet(document.documentElement,"data-reduced-motion")==="true"?"auto":"smooth"});return;}e.preventDefault();if(!e.isTrusted)return;var parsed;try{parsed=new URL(rawHref,document.baseURI);}catch(_x){return;}if(!/^https?:$/.test(parsed.protocol))return;if(window.parent!==window){if(hostPort)sendHost({type:${JSON.stringify(GOAT_VIZ_OPEN_LINK_TYPE)},href:parsed.href,metaKey:!!e.metaKey,ctrlKey:!!e.ctrlKey});else sendHost({jsonrpc:"2.0",id:"goat-link-"+(++linkSeq),method:${JSON.stringify(OPEN_LINK_METHOD)},params:{url:parsed.href,metaKey:!!e.metaKey,ctrlKey:!!e.ctrlKey}});}else{aSet(link,"target","_blank");aSet(link,"rel","noopener");}},true);`,
  `window.addEventListener("click",function(e){var t=e.composedPath?e.composedPath()[0]:e.target;if(!e.isTrusted||e.defaultPrevented||e.button!==0||e.metaKey||e.ctrlKey||e.shiftKey||e.altKey||!t||t.tagName!=="IMG"||(t.closest&&t.closest("a[href],button")))return;var u=t.currentSrc||t.src;if(u)setTimeout(function(){if(e.defaultPrevented)return;var imgs=[],idx=-1;Array.prototype.forEach.call(document.images||[],function(m){var v=m.currentSrc||m.src;if(!v||(m.closest&&m.closest("a[href],button")))return;if(m===t)idx=imgs.length;imgs.push({src:v,name:m.alt||m.title||""});});sendHost({jsonrpc:"2.0",method:${JSON.stringify(GOAT_OPEN_IMAGE_METHOD)},params:{src:u,name:t.alt||t.title||"",images:imgs,index:idx}});});});`,
  `window.addEventListener("keydown",function(e){var t=e.composedPath?e.composedPath()[0]:e.target,c=e.code||"",l=(e.key||"").toLowerCase(),x=/^[a-z]$/.test(l)?[l]:[l,/^Key[A-Z]$/.test(c)?c.slice(3).toLowerCase():"",l==="+"&&!e.shiftKey&&!e.altKey&&!/^Digit/.test(c)?"":RApply(HasOwn,codeMap,[c])?codeMap[c]:""],matches=function(s){return s&&s.metaKey===e.metaKey&&s.ctrlKey===e.ctrlKey&&s.shiftKey===e.shiftKey&&s.altKey===e.altKey&&x.indexOf(s.key)>-1;};if(!e.isTrusted||e.isComposing||(e.getModifierState&&e.getModifierState("AltGraph")&&!/^[a-z0-9]$/i.test(e.key))||(t&&(t.isContentEditable||/^(?:INPUT|TEXTAREA|SELECT)$/.test(t.tagName)))||!shortcuts.some(matches)||blockedShortcuts.some(matches))return;var fin=function(v){window.removeEventListener("keydown",fin);if(v!==e||e.defaultPrevented)return;e.preventDefault();sendHost({jsonrpc:"2.0",method:${JSON.stringify(GOAT_KEY_DOWN_METHOD)},params:{key:e.key,code:e.code,metaKey:e.metaKey,ctrlKey:e.ctrlKey,shiftKey:e.shiftKey,altKey:e.altKey,repeat:e.repeat}});};window.addEventListener("keydown",fin);setTimeout(function(){window.removeEventListener("keydown",fin);});},true);`,
  'var tipEl=null;function showTip(tg){var tx=tg&&tg.getAttribute?aGet(tg,"data-tooltip"):null;if(!tx)return;if(!tipEl){tipEl=document.createElement("div");tipEl.id="goat-viz-tooltip";nAppend(document.body,tipEl);}tipEl.textContent=tx;tipEl.style.display="block";var r=tg.getBoundingClientRect(),tr=tipEl.getBoundingClientRect(),lf=Math.max(6,Math.min(window.innerWidth-tr.width-6,r.left+(r.width-tr.width)/2)),tp=r.top-tr.height-6;if(tp<6)tp=r.bottom+6;tipEl.style.left=lf+"px";tipEl.style.top=tp+"px";}function hideTip(){if(tipEl)tipEl.style.display="none";}document.addEventListener("pointerover",function(e){var t=e.target&&e.target.closest?e.target.closest("[data-tooltip]"):null;if(t)showTip(t);},true);document.addEventListener("pointerout",function(e){var t=e.target&&e.target.closest?e.target.closest("[data-tooltip]"):null;if(t)hideTip(t);},true);',
  'if(typeof ResizeObserver!=="undefined"){var ro=new ResizeObserver(function(){scheduleMeasure();});if(document.documentElement)ro.observe(document.documentElement);document.addEventListener("DOMContentLoaded",function(){var rt=getVizRoot();if(rt)ro.observe(rt);scheduleMeasure();});}window.addEventListener("load",function(){scheduleMeasure();});',
  "})();",
].join("\n");

export const GOAT_VIZ_BOOTSTRAP_HTML = `<style id="goat-theme">${DEFAULT_THEME_CSS}</style><script>${GOAT_VIZ_BOOTSTRAP_SCRIPT}</script>`;

/**
 * Builds the 1-time opaque-origin `srcdoc` HTML shell for `LiveVisualFrame`.
 * Never reassigned per streaming token — incremental fragments stream over `MessageChannel` (`goat/patch`).
 */
export function buildLiveVisualShellHtml(initialTheme?: HtmlRenderTheme): string {
  const mode = initialTheme?.appearance === "light" ? "light" : "dark";
  const hcAttr = initialTheme?.highContrast === true ? ' data-high-contrast="true"' : "";
  const rmAttr = initialTheme?.reducedMotion === true ? ' data-reduced-motion="true"' : "";
  const initialStyle = initialTheme
    ? `<style id="goat-theme">${rootRule(initialTheme)}${GOAT_VIZ_KIT_CSS}</style><script>${GOAT_VIZ_BOOTSTRAP_SCRIPT}</script>`
    : GOAT_VIZ_BOOTSTRAP_HTML;
  return [
    "<!doctype html>",
    `<html class="${mode}" data-theme="${mode}"${hcAttr}${rmAttr}>`,
    "<head>",
    '<meta charset="utf-8">',
    '<meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover">',
    '<meta http-equiv="x-dns-prefetch-control" content="off">',
    `<meta http-equiv="Content-Security-Policy" content="${GOAT_VIZ_CSP}">`,
    initialStyle,
    "</head>",
    '<body><div id="goat-viz-root"></div></body>',
    "</html>",
  ].join("");
}
