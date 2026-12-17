// Moved from packages/v1 shared htmlRender.ts (Cut 2B): Visualize (html_render) references, the frame and live-visual
// protocol, its message builders and readers, and the theme a frame is drawn with, shared by the web and the phone.
// Frame-height fitting (its ceiling is a v1 contract constant) and the frame document with its default palettes
// stay in @goat2/shared.
import type { ThemeAppearance, ThemeColors } from "./themePalettes.ts";

// This package builds without DOM or Node types. Every client that runs it (browser, Electron, Hermes on the phone)
// has the WHATWG TextEncoder; this is the part of it the byte budgets use.
declare const TextEncoder: new () => { encode(input: string): Uint8Array };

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
  sans: '-apple-system, BlinkMacSystemFont, "Pretendard Variable", "Pretendard", "Apple SD Gothic Neo", "Malgun Gothic", "Segoe UI", system-ui, sans-serif',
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
      "--surface-canvas": colors.canvas,
      "--surface-code-well": colors.codeBackground,
      "--surface-card": colors.surface,
      "--surface-card-raised": colors.surfaceRaised,
      "--surface-overlay": colors.surfaceOverlay,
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

export const HOST_CONTEXT_CHANGED_METHOD = "ui/notifications/host-context-changed";
export const OPEN_LINK_METHOD = "ui/open-link";
export const SIZE_CHANGED_METHOD = "ui/notifications/size-changed";
export const GOAT_SHORTCUTS_METHOD = "goat/notifications/shortcuts";
export const GOAT_KEY_DOWN_METHOD = "goat/notifications/keydown";
export const GOAT_OPEN_IMAGE_METHOD = "goat/notifications/open-image";
export const THEME_FRAGMENT_KEY = "goat-theme";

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
