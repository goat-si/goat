import {
  isBlockedSandboxEgressUrl,
  SANDBOX_EGRESS_LOCKDOWN_SNIPPET,
  scheduleDoubleRafReveal,
} from "@goat2/client";
import { memo, useCallback, useContext, useEffect, useMemo, useRef, useState } from "react";
import * as ReactNative from "react-native";
import { Platform, Pressable, View } from "react-native";
import { WebView, type WebViewMessageEvent } from "react-native-webview";

import { AppActivityIndicator } from "../../components/ui/AppActivityIndicator";
import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text } from "../../components/ui/AppText";
import {
  buildGoatVizThemeInjectScript,
  createGoatVizThemePayload,
  mobileHtmlRenderTheme,
  type GoatVizThemePayload,
  type MobileHtmlRenderTheme,
  type MobileSafeAreaInsets,
} from "../../lib/htmlRenderTheme";
import { LIVE_VISUAL_CONTRAST_FALLBACKS } from "../../lib/mobileTheme";
import { tryOpenWebLink } from "../../lib/openExternalUrl";
import { useAppearancePreferences } from "../settings/appearance/AppearancePreferencesProvider";
import {
  generateBridgeSecret,
  getCachedWidgetHeight,
  mobileWidgetWebViewLru,
  setCachedWidgetHeight,
  ThreadWidgetVisibilityContext,
  useWidgetWebViewSlot,
  type WidgetWebViewLruPool,
} from "./widgetWebViewLru";

export { generateBridgeSecret };

export const LIVE_VISUAL_BASE_URL = "about:blank";
// Narrowed to about:blank ONLY: react-native-webview originWhitelist is not a deny policy,
// data:* is unnecessary for <img src="data:..."> subresources and risks top-level data:text/html nav.
export const LIVE_VISUAL_ORIGIN_WHITELIST: ReadonlyArray<string> = ["about:blank"];
export const LIVE_VISUAL_PATCH_THROTTLE_MS = 135;
export const LIVE_VISUAL_HEIGHT_STEP_PX = 64;
export const LIVE_VISUAL_HEIGHT_DEBOUNCE_MS = 250;
export const LIVE_VISUAL_MIN_HEIGHT = 80;
export const LIVE_VISUAL_MAX_HEIGHT = 20_000;
export const LIVE_VISUAL_DEFAULT_HEIGHT = 220;
export const LIVE_VISUAL_TOUCH_RECENCY_MS = 1500;
export const WIDGET_STREAM_MAX_BYTES = 256 * 1024;
export const LIVE_VISUAL_MAX_CRASH_RECOVERIES = 3;

export const LIVE_VISUAL_CSP =
  "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; connect-src blob: data:; worker-src 'none'; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none';";

export type LiveVisualMode = "inline" | "wide";

export interface LiveVisualRuntimeError {
  readonly kind: "runtime" | "promise" | "script";
  readonly message: string;
  readonly line?: number | undefined;
}

export type LiveVisualBridgeMessage =
  | { readonly type: "goat/ready"; readonly height: number }
  | { readonly type: "goat/size"; readonly height: number; readonly isFinal: boolean }
  | { readonly type: "goat/overflow"; readonly x: boolean; readonly y: boolean }
  | {
      readonly type: "goat/error";
      readonly kind: "runtime" | "promise" | "script";
      readonly message: string;
      readonly line?: number | undefined;
    }
  | { readonly type: "goat/open-link"; readonly href: string }
  | {
      readonly type: "goat/follow-up";
      readonly prompt: string;
      readonly title?: string | undefined;
    };

export interface LiveVisualPatchPayload {
  readonly html: string;
  readonly isFinal: boolean;
  readonly seq: number;
  readonly runtimeJs?: string | undefined;
}

type VizChartRuntimeModule = typeof import("@goat2/client/viz-chart-runtime");

// Matches `@goat2/client/viz-chart-runtime`'s `needsChartRuntime` so non-chart
// widgets never trigger a dynamic import or inject a single byte of runtime.
const MOBILE_CHART_RUNTIME_PRECHECK_RE =
  /\b(?:new\s+(?:window\.)?Chart\s*\(|Chart\.register\b|Chart\.defaults\b|GoatViz\b)|(?:cdn\.jsdelivr\.net\/npm\/chart\.js|cdnjs\.cloudflare\.com\/ajax\/libs\/Chart\.js|unpkg\.com\/chart\.js|chart(?:\.umd)?(?:\.min)?\.js)/i;

let cachedVizChartRuntimeModule: VizChartRuntimeModule | null = null;
let pendingVizChartRuntimePromise: Promise<VizChartRuntimeModule> | null = null;

function loadVizChartRuntimeModule(): Promise<VizChartRuntimeModule> {
  if (cachedVizChartRuntimeModule) {
    return Promise.resolve(cachedVizChartRuntimeModule);
  }
  if (!pendingVizChartRuntimePromise) {
    pendingVizChartRuntimePromise = import("@goat2/client/viz-chart-runtime").then(
      (mod) => {
        cachedVizChartRuntimeModule = mod;
        return mod;
      },
      (err: unknown) => {
        pendingVizChartRuntimePromise = null;
        throw err;
      },
    );
  }
  return pendingVizChartRuntimePromise;
}

const BRIDGE_SECRET_HEX_LENGTH = 32;

function timingSafeEqualString(left: string, right: string): boolean {
  if (left.length !== right.length) return false;
  let diff = 0;
  for (let index = 0; index < left.length; index += 1) {
    diff |= left.charCodeAt(index) ^ right.charCodeAt(index);
  }
  return diff === 0;
}

const withoutFragment = (url: string) => url.split("#", 1)[0] ?? "";

export function isRecentNativeTouch(lastTouchEndAt: number, now = Date.now()): boolean {
  return lastTouchEndAt > 0 && now >= lastTouchEndAt && now - lastTouchEndAt <= LIVE_VISUAL_TOUCH_RECENCY_MS;
}

/**
 * Blocks all top-level and subframe navigation away from `about:blank`.
 * External links must use the authenticated `goat/open-link` bridge with native touch recency.
 */
export function shouldAllowLiveVisualNavigation(request: {
  readonly url: string;
  readonly isTopFrame?: boolean | undefined;
}): boolean {
  if (typeof request.url !== "string") return false;
  if (isBlockedSandboxEgressUrl(request.url)) return false;
  return withoutFragment(request.url) === LIVE_VISUAL_BASE_URL;
}

/**
 * Validates the per-instance 128-bit `bridgeSecret` on every `onMessage` event
 * (hardening Android's `ReactNativeWebView` against spoofed messages) and parses
 * canonical `goat/*` messages only.
 */
export function parseLiveVisualBridgeMessage(
  raw: string,
  expectedSecret: string,
): LiveVisualBridgeMessage | null {
  if (
    typeof raw !== "string" ||
    typeof expectedSecret !== "string" ||
    expectedSecret.length !== BRIDGE_SECRET_HEX_LENGTH
  ) {
    return null;
  }
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return null;
  }
  if (typeof parsed !== "object" || parsed === null) return null;
  const record = parsed as Record<string, unknown>;
  if (
    typeof record.secret !== "string" ||
    !timingSafeEqualString(record.secret, expectedSecret)
  ) {
    return null;
  }
  switch (record.type) {
    case "goat/ready": {
      if (typeof record.height !== "number" || !Number.isFinite(record.height)) return null;
      return { type: "goat/ready", height: Math.max(0, record.height) };
    }
    case "goat/size": {
      if (typeof record.height !== "number" || !Number.isFinite(record.height)) return null;
      return {
        type: "goat/size",
        height: Math.max(0, record.height),
        isFinal: record.isFinal === true,
      };
    }
    case "goat/overflow": {
      if (typeof record.x !== "boolean" || typeof record.y !== "boolean") return null;
      return { type: "goat/overflow", x: record.x, y: record.y };
    }
    case "goat/error": {
      const kind =
        record.kind === "promise" || record.kind === "script" ? record.kind : "runtime";
      const message =
        typeof record.message === "string" && record.message.trim().length > 0
          ? record.message.trim().slice(0, 500)
          : "Render error";
      const line =
        typeof record.line === "number" && Number.isFinite(record.line) ? record.line : undefined;
      return { type: "goat/error", kind, message, ...(line !== undefined ? { line } : {}) };
    }
    case "goat/open-link": {
      if (typeof record.href !== "string" || !/^https?:\/\//i.test(record.href)) return null;
      return { type: "goat/open-link", href: record.href };
    }
    case "goat/follow-up": {
      if (typeof record.prompt !== "string" || record.prompt.trim().length === 0) return null;
      const title = typeof record.title === "string" ? record.title.trim().slice(0, 120) : undefined;
      return {
        type: "goat/follow-up",
        prompt: record.prompt.trim().slice(0, 4000),
        ...(title ? { title } : {}),
      };
    }
    default:
      return null;
  }
}

export function clampLiveVisualHeight(height: number): number {
  if (!Number.isFinite(height) || height <= 0) return LIVE_VISUAL_MIN_HEIGHT;
  return Math.min(LIVE_VISUAL_MAX_HEIGHT, Math.max(LIVE_VISUAL_MIN_HEIGHT, Math.ceil(height)));
}

/**
 * Quantizes height monotonically in 64px steps during streaming to avoid
 * LegendList reflow thrashing, then snaps once to exact measured height on final.
 */
export function computeSteppedStreamHeight(
  currentHeight: number,
  measuredHeight: number,
  isFinal: boolean,
): number {
  const clamped = clampLiveVisualHeight(measuredHeight);
  if (isFinal) return clamped;
  const stepped = Math.ceil(clamped / LIVE_VISUAL_HEIGHT_STEP_PX) * LIVE_VISUAL_HEIGHT_STEP_PX;
  return Math.min(LIVE_VISUAL_MAX_HEIGHT, Math.max(currentHeight, stepped));
}

function serializeScriptValue(value: unknown): string {
  return JSON.stringify(value)
    .replace(/</g, "\\u003c")
    .replace(/\u2028/g, "\\u2028")
    .replace(/\u2029/g, "\\u2029");
}

function sanitizeCssValue(value: string): string {
  return String(value).replace(/[;{}<>]/g, "");
}

function buildInitialThemeCss(theme?: GoatVizThemePayload): string {
  if (!theme) return ":root{color-scheme:dark;}";
  const entries = Object.entries(theme.tokens)
    .filter(([name]) => /^--[a-z0-9-]+$/.test(name))
    .map(([name, value]) => `${name}:${sanitizeCssValue(value)};`)
    .join("");
  return `:root{color-scheme:${theme.mode === "light" ? "light" : "dark"};${entries}}`;
}

const LIVE_VISUAL_KIT_CSS = [
  "@layer goat-host,goat-reset,goat-kit,goat-user;",
  "@layer goat-host{",
  "html[data-goat-live-visual='1'] [hidden],html[data-goat-live-visual='1'] [data-tab-panel][hidden],html[data-goat-live-visual='1'] [role='tabpanel'][hidden]{display:none !important}",
  "#goat-viz-root{width:100%;box-sizing:border-box;overflow-y:hidden;touch-action:pan-y;min-width:0}",
  "html[data-goat-live-visual='1'] #goat-viz-root{container-type:inline-size !important;width:100% !important;min-width:0 !important;overflow-y:hidden !important}",
  "body.goat-fullscreen{background:var(--background,transparent);padding:12px 16px max(env(safe-area-inset-bottom,0px),var(--goat-safe-area-bottom,0px))}",
  "html[data-goat-live-visual='1'] body.goat-fullscreen{overflow-y:auto}",
  "html[data-goat-live-visual='1'] body.goat-fullscreen #goat-viz-root{overflow-y:visible !important;touch-action:auto}",
  ":where(:focus-visible){outline:2px solid var(--ring,currentColor);outline-offset:-2px}",
  "[data-goat-tab-streaming='1']::after{content:'' !important;display:inline-block !important;width:6px !important;height:6px !important;border-radius:999px !important;background:var(--accent,currentColor) !important;animation:goatTabPulse 1.1s ease-in-out infinite !important}",
  "@keyframes goatTabPulse{0%,100%{opacity:0.35;transform:scale(0.85)}50%{opacity:1;transform:scale(1)}}",
  "[data-goat-stream-enter]{animation:goatVizFadeIn 140ms ease-out}",
  "@keyframes goatVizFadeIn{from{opacity:0}to{opacity:1}}",
  'html[data-reduced-motion="true"] [data-goat-stream-enter]{animation:none !important}',
  'html[data-reduced-motion="true"] [data-goat-tab-streaming="1"]::after{animation:none !important;opacity:1 !important;transform:none !important}',
  'html[data-goat-paused="true"] *,html[data-goat-paused="true"] *::before,html[data-goat-paused="true"] *::after{animation-play-state:paused !important}',
  "@media (prefers-reduced-motion:reduce){[data-goat-stream-enter]{animation:none !important}[data-goat-tab-streaming='1']::after{animation:none !important;opacity:1 !important;transform:none !important}}",
  "}",
  "@layer goat-reset{",
  "*,*::before,*::after{box-sizing:border-box}",
  "html{background:transparent;color:var(--foreground,CanvasText);font-family:var(--font-sans,-apple-system,BlinkMacSystemFont,system-ui,sans-serif);font-size:calc(14px * var(--goat-font-scale,1));line-height:1.5;-webkit-font-smoothing:antialiased;-webkit-text-size-adjust:100%;scrollbar-width:none}",
  "html::-webkit-scrollbar{display:none}",
  "body{margin:0;padding:0;background:transparent;color:var(--foreground,CanvasText);overflow-x:hidden}",
  "code,kbd,pre,samp{font-family:var(--font-mono,Menlo,Consolas,monospace)}",
  "input,select,textarea{font-family:inherit;font-size:0.88rem;color:var(--foreground,inherit);background:var(--card,transparent);border:1px solid var(--input,var(--border,currentColor));border-radius:var(--radius,8px);padding:5px 8px}",
  "table{width:100%;border-collapse:collapse;font-size:0.875rem;font-variant-numeric:tabular-nums}",
  "th,td{padding:8px 10px;border-bottom:1px solid var(--border,currentColor);text-align:left;white-space:nowrap}",
  "th{background:var(--muted,transparent);color:var(--muted-foreground,inherit);font-weight:600}",
  "svg,canvas{max-width:100%;display:block}",
  "html[data-goat-live-visual='1'] h1,html[data-goat-live-visual='1'] h2,html[data-goat-live-visual='1'] h3,html[data-goat-live-visual='1'] h4{margin:0 0 8px;font-weight:600;line-height:1.25;letter-spacing:-0.02em;text-wrap:balance;word-break:keep-all}",
  "html[data-goat-live-visual='1'] h1{font-size:1.35rem}html[data-goat-live-visual='1'] h2{font-size:1.12rem}html[data-goat-live-visual='1'] h3{font-size:0.98rem}html[data-goat-live-visual='1'] h4{font-size:0.9rem}",
  "html[data-goat-live-visual='1'] p{margin:0 0 8px;max-width:65ch}",
  "html[data-goat-live-visual='1'] small{font-size:0.8rem;color:var(--muted-foreground,inherit)}",
  "html[data-goat-live-visual='1'] hr{border:0;border-top:1px solid var(--border,currentColor);margin:12px 0}",
  "html[data-goat-live-visual='1'] a{color:var(--accent,currentColor);text-decoration:underline;text-underline-offset:2px}",
  "html[data-goat-live-visual='1'] ul,html[data-goat-live-visual='1'] ol{margin:0 0 10px;padding-left:20px}html[data-goat-live-visual='1'] li+li{margin-top:3px}",
  "html[data-goat-live-visual='1'] code{font-size:0.86em;padding:1px 5px;border-radius:4px;background:var(--muted,transparent);border:1px solid var(--border,currentColor)}",
  "html[data-goat-live-visual='1'] pre{margin:0 0 10px;padding:10px 12px;border-radius:var(--radius,8px);background:var(--code-background,var(--muted,transparent));color:var(--code-foreground,var(--foreground,inherit));border:1px solid var(--border,currentColor);overflow-x:auto;font-size:0.82rem;line-height:1.45}",
  "html[data-goat-live-visual='1'] pre code{padding:0;border:0;background:transparent}",
  "html[data-goat-live-visual='1'] blockquote{margin:0 0 10px;padding:9px 12px;border:1px solid var(--border,currentColor);border-radius:var(--radius,8px);background:var(--muted,transparent);color:var(--foreground,inherit)}",
  "html[data-goat-live-visual='1'] button{display:inline-flex;align-items:center;justify-content:center;gap:6px;padding:6px 12px;border-radius:var(--radius,8px);border:1px solid var(--border,currentColor);background:var(--card,transparent);color:var(--foreground,inherit);font:inherit;font-size:0.875rem;font-weight:500;cursor:pointer}",
  "html[data-goat-live-visual='1'] button:disabled{opacity:0.55;cursor:default}",
  "html[data-goat-live-visual='1'] th,html[data-goat-live-visual='1'] td{white-space:normal}",
  "html[data-goat-live-visual='1'] dl{margin:0 0 10px;display:grid;gap:4px}html[data-goat-live-visual='1'] dt{font-size:0.8rem;color:var(--muted-foreground,inherit);word-break:keep-all}html[data-goat-live-visual='1'] dd{margin:0 0 6px;font-variant-numeric:tabular-nums}",
  "html[data-goat-live-visual='1'] details{border:1px solid var(--border,currentColor);border-radius:var(--radius,8px);background:var(--card,transparent);padding:8px 12px}html[data-goat-live-visual='1'] summary{cursor:pointer;font-weight:500;word-break:keep-all}",
  "}",
  "@layer goat-kit{",
  ".viz-grid,.stat-grid{display:grid;gap:10px;grid-template-columns:repeat(auto-fit,minmax(min(100%,144px),1fr))}",
  ".card,.stat-card{background:var(--card,transparent);color:var(--card-foreground,var(--foreground,inherit));border:1px solid var(--border,currentColor);border-radius:var(--radius,10px);padding:12px 14px;min-width:0}",
  ".viz-stat{display:flex;flex-direction:column;gap:4px;min-width:0}",
  "html[data-goat-live-visual='1'] .viz-stat,.stat-card{display:flex;flex-direction:column;gap:4px;min-width:0;font-variant-numeric:tabular-nums}",
  ".stat-card dl{margin:0;display:flex;flex-direction:column;gap:4px}",
  ".viz-stat-label{font-size:0.8rem;color:var(--muted-foreground,inherit)}",
  "html[data-goat-live-visual='1'] .viz-stat-label,.stat-card dt,.stat-label{margin:0;font-size:0.8rem;color:var(--muted-foreground,inherit);word-break:keep-all}",
  ".viz-stat-value{font-size:clamp(1.2rem,3.5vw,1.65rem);font-weight:600;line-height:1.2;font-variant-numeric:tabular-nums}",
  "html[data-goat-live-visual='1'] .viz-stat-value,.stat-card dd,.stat-value{margin:0;font-size:clamp(1.2rem,3.5vw,1.65rem);font-weight:600;line-height:1.2;letter-spacing:-0.02em;font-variant-numeric:tabular-nums}",
  "html[data-goat-live-visual='1'] .viz-stat-delta,.stat-delta{display:inline-flex;align-items:center;gap:4px;font-size:0.75rem;font-weight:500;font-variant-numeric:tabular-nums;padding:1px 7px;border-radius:999px;border:1px solid var(--border,currentColor);width:fit-content;background:var(--muted,transparent);color:var(--muted-foreground,inherit)}",
  ".stat-delta.up{color:var(--success-foreground,var(--foreground));background:color-mix(in srgb,var(--success,currentColor) 10%,var(--card,transparent));border-color:color-mix(in srgb,var(--success,currentColor) 28%,var(--border,currentColor))}",
  ".stat-delta.down{color:var(--destructive-foreground,var(--foreground));background:var(--destructive-surface,transparent);border-color:color-mix(in srgb,var(--destructive,currentColor) 30%,var(--border,currentColor))}",
  ".bar-list{display:flex;flex-direction:column;gap:8px;min-width:0}",
  ".bar-row{display:flex;flex-direction:column;gap:4px;min-width:0}",
  ".bar-head{display:flex;align-items:baseline;justify-content:space-between;gap:8px;font-size:0.82rem}",
  ".bar-label{color:var(--foreground,inherit);font-weight:500;word-break:keep-all;min-width:0}",
  ".bar-value{color:var(--muted-foreground,inherit);font-variant-numeric:tabular-nums;white-space:nowrap}",
  ".bar-track{width:100%;height:8px;border-radius:999px;background:var(--muted,transparent);border:1px solid var(--border,currentColor);overflow:hidden}",
  ".bar-fill{height:100%;border-radius:999px;background:var(--chart-1,var(--accent,currentColor));transition:transform 180ms ease-out}",
  ".bar-fill.ok{background:var(--success,currentColor)}",
  ".bar-fill.warn{background:var(--warning,currentColor)}",
  ".bar-fill.err{background:var(--destructive,currentColor)}",
  ".bar-fill.accent{background:var(--accent,currentColor)}",
  ".split-2,.diff-grid{display:grid;gap:10px;grid-template-columns:repeat(2,minmax(0,1fr));min-width:0}",
  ".split-3{display:grid;gap:10px;grid-template-columns:repeat(3,minmax(0,1fr));min-width:0}",
  ".split-2>*,.split-3>*,.diff-grid>*{min-inline-size:0}",
  "@container (max-width:480px){.split-2,.split-3,.diff-grid{grid-template-columns:1fr}}",
  ".stepper{list-style:none;margin:0;padding:0;display:flex;flex-direction:column;gap:8px;min-width:0}",
  ".step{display:flex;align-items:flex-start;gap:10px;padding:8px 10px;border:1px solid var(--border,currentColor);border-radius:var(--radius,8px);background:var(--card,transparent);min-width:0}",
  ".step-dot{width:8px;height:8px;margin-top:6px;flex:0 0 auto;border-radius:999px;background:var(--border,currentColor)}",
  ".step.done .step-dot{background:var(--success,currentColor)}",
  ".step.active .step-dot{background:var(--accent,currentColor)}",
  ".step-body{display:flex;flex-direction:column;gap:2px;min-width:0}",
  ".step-title{font-size:0.86rem;font-weight:600;color:var(--foreground,inherit);word-break:keep-all}",
  ".step-desc{font-size:0.8rem;color:var(--muted-foreground,inherit)}",
  ".callout{padding:10px 12px;border:1px solid var(--border,currentColor);border-radius:var(--radius,8px);background:var(--muted,transparent);color:var(--foreground,inherit);font-size:0.86rem;line-height:1.45;min-width:0}",
  ".callout-info{background:color-mix(in srgb,var(--info,currentColor) 8%,var(--card,transparent));border-color:color-mix(in srgb,var(--info,currentColor) 26%,var(--border,currentColor))}",
  ".callout-warn{background:var(--warning-surface,transparent);border-color:color-mix(in srgb,var(--warning,currentColor) 32%,var(--border,currentColor));color:var(--warning-foreground,inherit)}",
  ".callout-ok{background:color-mix(in srgb,var(--success,currentColor) 8%,var(--card,transparent));border-color:color-mix(in srgb,var(--success,currentColor) 26%,var(--border,currentColor));color:var(--success-foreground,inherit)}",
  ".callout-err{background:var(--destructive-surface,transparent);border-color:color-mix(in srgb,var(--destructive,currentColor) 32%,var(--border,currentColor));color:var(--destructive-foreground,inherit)}",
  ".badge,.pill{display:inline-flex;align-items:center;gap:4px;padding:2px 8px;border-radius:999px;border:1px solid var(--border,currentColor);background:var(--muted,transparent);color:var(--foreground,inherit);font-size:0.75rem;font-weight:500;line-height:1.35;font-variant-numeric:tabular-nums;white-space:nowrap}",
  ".badge-ok,.pill-ok{color:var(--success-foreground,inherit);background:color-mix(in srgb,var(--success,currentColor) 10%,var(--card,transparent));border-color:color-mix(in srgb,var(--success,currentColor) 28%,var(--border,currentColor))}",
  ".badge-warn,.pill-warn{color:var(--warning-foreground,inherit);background:var(--warning-surface,transparent);border-color:color-mix(in srgb,var(--warning,currentColor) 32%,var(--border,currentColor))}",
  ".badge-err,.pill-err{color:var(--destructive-foreground,inherit);background:var(--destructive-surface,transparent);border-color:color-mix(in srgb,var(--destructive,currentColor) 32%,var(--border,currentColor))}",
  ".badge-info,.pill-info{color:var(--info-foreground,inherit);background:color-mix(in srgb,var(--info,currentColor) 10%,var(--card,transparent));border-color:color-mix(in srgb,var(--info,currentColor) 28%,var(--border,currentColor))}",
  ".badge-accent,.pill-accent{color:var(--accent,inherit);background:color-mix(in srgb,var(--accent,currentColor) 10%,var(--card,transparent));border-color:color-mix(in srgb,var(--accent,currentColor) 28%,var(--border,currentColor))}",
  "details.accordion{padding:0;border:1px solid var(--border,currentColor);border-radius:var(--radius,8px);background:var(--card,transparent);min-width:0}",
  "details.accordion+details.accordion{margin-top:6px}",
  "details.accordion>summary{list-style:none;display:flex;align-items:center;justify-content:space-between;gap:8px;padding:9px 12px;font-size:0.86rem;font-weight:500;color:var(--foreground,inherit);cursor:pointer;word-break:keep-all}",
  "details.accordion>summary::-webkit-details-marker{display:none}",
  "details.accordion>summary::after{content:'';width:7px;height:7px;border-right:1.5px solid var(--muted-foreground,currentColor);border-bottom:1.5px solid var(--muted-foreground,currentColor);transform:rotate(-45deg);transition:transform 140ms ease-out;flex:0 0 auto}",
  "details.accordion[open]>summary::after{transform:rotate(45deg)}",
  "details.accordion>*:not(summary){padding:0 12px 10px}",
  ".viz-row{display:flex;flex-wrap:wrap;align-items:center;gap:8px;min-width:0}",
  ".viz-controls{display:flex;flex-wrap:wrap;align-items:center;gap:6px;margin-bottom:10px}",
  ".btn{display:inline-flex;align-items:center;justify-content:center;gap:6px;padding:6px 12px;border-radius:var(--radius,8px);border:1px solid var(--border,currentColor);background:var(--secondary,transparent);color:var(--secondary-foreground,var(--foreground,inherit));font:inherit;font-size:0.875rem;font-weight:500;cursor:pointer}",
  ".btn-primary{background:var(--primary,currentColor);color:var(--primary-foreground,var(--background,inherit));border-color:var(--primary,currentColor)}",
  ".nav.nav-pills,[role='tablist'],.segmented{display:inline-flex;flex-wrap:wrap;gap:4px;padding:3px;margin:0 0 10px 0;list-style:none;border-radius:var(--radius,8px);background:var(--muted,transparent);border:1px solid var(--border,currentColor);max-width:100%}",
  ".nav.nav-pills button,.nav.nav-pills [role='tab'],[role='tablist'] [role='tab'],.segmented button,.segmented label{border:1px solid transparent;background:transparent;color:var(--muted-foreground,inherit);border-radius:calc(var(--radius,8px) - 2px);padding:5px 10px;font:inherit;font-size:0.85rem;font-weight:500;cursor:pointer;display:inline-flex;align-items:center;gap:6px}",
  ".nav.nav-pills button[aria-selected='true'],.nav.nav-pills button.active,.nav.nav-pills [role='tab'][aria-selected='true'],[role='tablist'] [role='tab'][aria-selected='true'],[role='tablist'] [role='tab'].active,.segmented [aria-selected='true'],.segmented .active,.segmented input[type='radio']:checked+label{background:var(--card,transparent);color:var(--foreground,inherit);border-color:var(--border,currentColor);font-weight:600}",
  ".segmented input[type='radio']{position:absolute;opacity:0;pointer-events:none}",
  ".viz-table-wrap,.viz-scroll-x{overflow-x:auto;-webkit-overflow-scrolling:touch;touch-action:pan-x pan-y;max-width:100%}",
  ".table{width:100%;border-collapse:collapse;font-size:0.875rem;font-variant-numeric:tabular-nums}",
  ".table th,.table td{padding:8px 10px;border-bottom:1px solid var(--border,currentColor);text-align:left}",
  ".table th{background:var(--muted,transparent);color:var(--muted-foreground,inherit);font-weight:600}",
  "html[data-goat-live-visual='1'] .viz-table-wrap thead th{position:sticky;top:0;z-index:1;background:var(--muted,var(--card,transparent))}",
  ".table .num,table .num{text-align:right;font-variant-numeric:tabular-nums}",
  ".density-compact,#goat-viz-root[data-density='compact']{font-size:0.92em}",
  ".density-compact .card,.density-compact .stat-card,#goat-viz-root[data-density='compact'] .card,#goat-viz-root[data-density='compact'] .stat-card{padding:8px 10px}",
  ".density-compact .viz-grid,.density-compact .stat-grid,.density-compact .split-2,.density-compact .split-3,.density-compact .diff-grid,#goat-viz-root[data-density='compact'] .viz-grid,#goat-viz-root[data-density='compact'] .stat-grid,#goat-viz-root[data-density='compact'] .split-2,#goat-viz-root[data-density='compact'] .split-3,#goat-viz-root[data-density='compact'] .diff-grid{gap:6px}",
  ".density-compact .table th,.density-compact .table td,#goat-viz-root[data-density='compact'] .table th,#goat-viz-root[data-density='compact'] .table td{padding:4px 8px}",
  ".viz-editorial{line-height:1.6}",
  ".viz-console{font-variant-numeric:tabular-nums}",
  ".viz-console .stat-value,.viz-console .bar-value,.viz-console td{font-family:var(--font-mono,Menlo,Consolas,monospace)}",
  'html[data-high-contrast="true"] .card,html[data-high-contrast="true"] .btn{border-width:2px}',
  "@media (pointer:coarse){.btn,.nav.nav-pills button,.nav.nav-pills [role='tab'],[role='tablist'] [role='tab'],.segmented button,.segmented label,details.accordion>summary,input,select,[role=tab]{min-height:44px;min-width:44px}input,select,textarea{font-size:max(16px,1rem)}}",
  "}",
].join("");

export interface MobileLiveVisualShellOptions {
  readonly compact?: boolean | undefined;
}

/**
 * Builds the 1-time static bootstrap shell loaded into the WebView at `about:blank`.
 * Streaming chunks are injected via `window.__goatVizPatch(...)` without reloading.
 * Hardened against same-realm prototype pollution (`Object.prototype.toJSON`),
 * DOM clobbering (`<form><input name="attributes">`), DNS prefetch, self-navigation
 * elements, SVG/MathML namespace mismatches, and ResizeObserver/MutationObserver thrashing.
 */
export function buildLiveVisualBootstrapShell(
  bridgeSecret: string,
  initialTheme?: GoatVizThemePayload,
  fullscreen = false,
  options?: MobileLiveVisualShellOptions,
): string {
  const modeClass = initialTheme?.mode === "light" ? "light" : "dark";
  const highContrastAttr = initialTheme?.highContrast ? ' data-high-contrast="true"' : "";
  const reducedMotionAttr = initialTheme?.reducedMotion ? ' data-reduced-motion="true"' : "";
  const densityAttr = options?.compact === true ? ' data-density="compact"' : "";
  const bodyClass = fullscreen ? ' class="goat-fullscreen"' : "";
  const themeCss = buildInitialThemeCss(initialTheme);
  const encodedSecret = serializeScriptValue(bridgeSecret);
  const encodedContrastFallbacks = serializeScriptValue(LIVE_VISUAL_CONTRAST_FALLBACKS);

  const runtimeScript = `${SANDBOX_EGRESS_LOCKDOWN_SNIPPET}(function(){
var secret=${encodedSecret};
var contrastFallbacks=${encodedContrastFallbacks};
var MAX_BYTES=${WIDGET_STREAM_MAX_BYTES};
var MIN_H=24,MAX_H=20000,SLACK=4;

// Capture built-ins & RN bridge before any widget script runs (prevents Object.prototype.toJSON & prototype theft).
var apply=Reflect.apply;
var defineProp=Object.defineProperty;
var getDesc=Object.getOwnPropertyDescriptor;
var createNull=Object.create;
var hasOwn=Object.prototype.hasOwnProperty;
var jsonStringify=JSON.stringify;
var arraySlice=Array.prototype.slice;
var rnBridge=window.ReactNativeWebView;
var rnPost=rnBridge&&typeof rnBridge.postMessage==="function"?rnBridge.postMessage:null;
try{delete window.ReactNativeWebView;}catch(e){}
try{defineProp(window,"ReactNativeWebView",{value:undefined,writable:false,configurable:false});}catch(e){}

// Capture Node/Element/Attr prototype getters & methods to defeat DOM Clobbering.
var nodeProto=Node.prototype;
var elemProto=Element.prototype;
var attrProto=typeof Attr!=="undefined"?Attr.prototype:null;
var getNodeTypeDesc=getDesc(nodeProto,"nodeType");
var getFirstChildDesc=getDesc(nodeProto,"firstChild");
var getNextSiblingDesc=getDesc(nodeProto,"nextSibling");
var getParentNodeDesc=getDesc(nodeProto,"parentNode");
var getChildNodesDesc=getDesc(nodeProto,"childNodes");
var nodeValueDesc=getDesc(nodeProto,"nodeValue");
var textContentDesc=getDesc(nodeProto,"textContent");
var getTagNameDesc=getDesc(elemProto,"tagName");
var getNSDesc=getDesc(elemProto,"namespaceURI");
var getAttrsDesc=getDesc(elemProto,"attributes");
var getAttrNameDesc=attrProto?getDesc(attrProto,"name"):null;
var getAttrValDesc=attrProto?getDesc(attrProto,"value"):null;
var getAttrNSDesc=attrProto?getDesc(attrProto,"namespaceURI"):null;

var appendChildFn=nodeProto.appendChild;
var replaceChildFn=nodeProto.replaceChild;
var removeChildFn=nodeProto.removeChild;
var getAttrFn=elemProto.getAttribute;
var getAttrNSFn=elemProto.getAttributeNS;
var setAttrFn=elemProto.setAttribute;
var setAttrNSFn=elemProto.setAttributeNS;
var hasAttrFn=elemProto.hasAttribute;
var hasAttrNSFn=elemProto.hasAttributeNS;
var removeAttrFn=elemProto.removeAttribute;
var removeAttrNSFn=elemProto.removeAttributeNS;
var addEventFn=EventTarget.prototype.addEventListener;
var removeEventFn=EventTarget.prototype.removeEventListener;

function gNodeType(n){return getNodeTypeDesc&&getNodeTypeDesc.get?apply(getNodeTypeDesc.get,n,[]):n.nodeType;}
function gFirstChild(n){return getFirstChildDesc&&getFirstChildDesc.get?apply(getFirstChildDesc.get,n,[]):n.firstChild;}
function gNextSibling(n){return getNextSiblingDesc&&getNextSiblingDesc.get?apply(getNextSiblingDesc.get,n,[]):n.nextSibling;}
function gParentNode(n){return getParentNodeDesc&&getParentNodeDesc.get?apply(getParentNodeDesc.get,n,[]):n.parentNode;}
function gChildNodes(n){var list=getChildNodesDesc&&getChildNodesDesc.get?apply(getChildNodesDesc.get,n,[]):n.childNodes;return apply(arraySlice,list,[]);}
function gNodeValue(n){return nodeValueDesc&&nodeValueDesc.get?apply(nodeValueDesc.get,n,[]):n.nodeValue;}
function sNodeValue(n,v){if(nodeValueDesc&&nodeValueDesc.set){apply(nodeValueDesc.set,n,[v]);}else{n.nodeValue=v;}}
function gTextContent(n){return textContentDesc&&textContentDesc.get?apply(textContentDesc.get,n,[]):n.textContent;}
function gTagName(el){return getTagNameDesc&&getTagNameDesc.get?apply(getTagNameDesc.get,el,[]):el.tagName;}
function gNS(el){return getNSDesc&&getNSDesc.get?apply(getNSDesc.get,el,[]):el.namespaceURI;}
function gAttrs(el){var list=getAttrsDesc&&getAttrsDesc.get?apply(getAttrsDesc.get,el,[]):el.attributes;return list?apply(arraySlice,list,[]):[];}
function gAttrName(a){return getAttrNameDesc&&getAttrNameDesc.get?apply(getAttrNameDesc.get,a,[]):a.name;}
function gAttrVal(a){return getAttrValDesc&&getAttrValDesc.get?apply(getAttrValDesc.get,a,[]):a.value;}
function gAttrNS(a){return getAttrNSDesc&&getAttrNSDesc.get?apply(getAttrNSDesc.get,a,[]):a.namespaceURI;}

var root=document.getElementById("goat-viz-root");
var themeStyle=document.getElementById("goat-viz-theme");
var userPinnedTabs=createNull(null);
var defaultTabs=createNull(null);
var lastSeq=-1,readySent=false,executedFinal=false,lastReportedH=0,lastOverflow="";
var sizeTimes=[],sizeVals=[],frozenUntil=0,vhClamped=false,rafPending=false;
var tooltipEl=null;

var nativeRaf=typeof window.requestAnimationFrame==="function"?window.requestAnimationFrame.bind(window):null;
var nativeCaf=typeof window.cancelAnimationFrame==="function"?window.cancelAnimationFrame.bind(window):null;
var nativeSetInterval=typeof window.setInterval==="function"?window.setInterval.bind(window):null;
var hostVisible=true,docVisible=document.visibilityState!=="hidden",vizPaused=false,rafSeq=1,pausedRafs=[],liveRafs=createNull(null);
function flushPausedRafs(){
  if(vizPaused||pausedRafs.length===0||!nativeRaf)return;
  var batch=pausedRafs.splice(0,pausedRafs.length);
  for(var i=0;i<batch.length;i++){
    (function(en){
      liveRafs[en.id]=nativeRaf(function(ts){
        delete liveRafs[en.id];
        if(vizPaused){pausedRafs.push(en);return;}
        en.cb(ts);
      });
    })(batch[i]);
  }
}
function syncVizPause(){
  var next=!(hostVisible&&docVisible);
  if(next===vizPaused)return;
  vizPaused=next;
  if(vizPaused){apply(setAttrFn,document.documentElement,["data-goat-paused","true"]);}
  else{apply(removeAttrFn,document.documentElement,["data-goat-paused"]);}
  if(!vizPaused)flushPausedRafs();
}
function applyVisibility(v){hostVisible=v!==false;syncVizPause();}
if(nativeRaf&&nativeCaf){
  window.requestAnimationFrame=function(cb){
    if(typeof cb!=="function")return 0;
    var id=++rafSeq,en={id:id,cb:cb};
    if(vizPaused){pausedRafs.push(en);return id;}
    liveRafs[id]=nativeRaf(function(ts){
      delete liveRafs[id];
      if(vizPaused){pausedRafs.push(en);return;}
      cb(ts);
    });
    return id;
  };
  window.cancelAnimationFrame=function(id){
    if(liveRafs[id]!==undefined){nativeCaf(liveRafs[id]);delete liveRafs[id];}
    for(var i=pausedRafs.length-1;i>=0;i--){if(pausedRafs[i].id===id)pausedRafs.splice(i,1);}
  };
}
if(nativeSetInterval){
  window.setInterval=function(fn,ms){
    if(typeof fn!=="function"){
      return apply(nativeSetInterval,window,arguments);
    }
    var args=apply(arraySlice,arguments,[2]);
    return nativeSetInterval(function(){
      if(vizPaused)return;
      fn.apply(window,args);
    },ms);
  };
}
apply(addEventFn,document,["visibilitychange",function(){docVisible=document.visibilityState!=="hidden";syncVizPause();}]);

function post(payload){
  if(!rnPost||!rnBridge)return;
  var out=createNull(null);
  out.secret=secret;
  for(var k in payload){
    if(apply(hasOwn,payload,[k])){
      var v=payload[k];
      if(v!==undefined)out[k]=v;
    }
  }
  try{
    var serialized=apply(jsonStringify,JSON,[out]);
    apply(rnPost,rnBridge,[serialized]);
  }catch(e){}
}

function reportError(kind,msg,line){
  var text=String(msg||"Render error");
  if(text.indexOf("ResizeObserver loop")!==-1)return;
  post({type:"goat/error",kind:kind,message:text.slice(0,500),line:typeof line==="number"?line:undefined});
}

apply(addEventFn,window,["error",function(e){
  reportError("runtime",e&&(e.message||String(e.error||"")),e&&e.lineno);
}]);
apply(addEventFn,window,["unhandledrejection",function(e){
  var r=e&&e.reason;
  reportError("promise",r&&r.message?r.message:String(r||"Unhandled rejection"));
}]);

function extractCompleteCssPrefix(css){
  if(typeof css!=="string"||!css)return "";
  var depth=0,quote="",inComment=false,safeEnd=0;
  for(var i=0;i<css.length;i++){
    var ch=css.charAt(i);
    if(inComment){
      if(ch==="*"&&css.charAt(i+1)==="/"){inComment=false;i++;}
      continue;
    }
    if(quote){
      if(ch==="\\\\"){i++;continue;}
      if(ch===quote)quote="";
      continue;
    }
    if(ch==="/"&&css.charAt(i+1)==="*"){inComment=true;i++;continue;}
    if(ch==="'"||ch==='\"'){quote=ch;continue;}
    if(ch==="{"){depth++;}
    else if(ch==="}"){if(depth>0){depth--;if(depth===0)safeEnd=i+1;}}
    else if(ch===";"&&depth===0){safeEnd=i+1;}
  }
  return safeEnd>0?css.slice(0,safeEnd):"";
}

function trimUnclosedTail(html,isFinal){
  if(isFinal)return html;
  var out=html;
  var lower=out.toLowerCase();
  var scriptOpen=lower.lastIndexOf("<script");
  if(scriptOpen!==-1&&lower.indexOf("</"+"script>",scriptOpen)===-1){
    out=out.slice(0,scriptOpen);
    lower=out.toLowerCase();
  }
  var styleOpen=lower.lastIndexOf("<style");
  if(styleOpen!==-1&&lower.indexOf("</"+"style>",styleOpen)===-1){
    var styleGt=out.indexOf(">",styleOpen);
    if(styleGt===-1){
      out=out.slice(0,styleOpen);
    }else{
      var completeCss=extractCompleteCssPrefix(out.slice(styleGt+1));
      out=completeCss?out.slice(0,styleOpen)+"<style>"+completeCss+"</"+"style>":out.slice(0,styleOpen);
    }
    lower=out.toLowerCase();
  }
  var commentOpen=out.lastIndexOf("<!--");
  if(commentOpen!==-1&&out.indexOf("-->",commentOpen+4)===-1){
    out=out.slice(0,commentOpen);
  }
  var lastLt=out.lastIndexOf("<");
  var lastGt=out.lastIndexOf(">");
  if(lastLt>lastGt){
    out=out.slice(0,lastLt);
  }
  return out;
}

var URL_ATTRS={href:1,src:1,action:1,formaction:1,"xlink:href":1};
var FORBIDDEN_TAGS={BASE:1,LINK:1,IFRAME:1,OBJECT:1,EMBED:1};

function normalizeUrlScheme(val){
  return String(val||"").replace(/[\\u0000-\\u0020]+/g,"").toLowerCase();
}

function isDangerousUrl(attrName,val,isFinal){
  var norm=normalizeUrlScheme(val);
  if(/^(?:javascript|vbscript):/i.test(norm))return true;
  if(/^data:/i.test(norm)){
    if(!isFinal)return true;
    if((attrName==="src"||attrName==="xlink:href")&&/^data:image\\/(?:png|jpeg|jpg|gif|webp|avif|bmp|x-icon);/i.test(norm))return false;
    return true;
  }
  return false;
}

function isDeclarativeTab(el){
  if(!el)return false;
  if(apply(hasAttrFn,el,["data-tab-target"]))return true;
  return apply(getAttrFn,el,["role"])==="tab"&&apply(hasAttrFn,el,["aria-controls"]);
}

function fixMutedTextCss(css){
  return css.replace(/(^|[{;\\s])color\\s*:\\s*var\\(\\s*--muted\\s*(?:,[^()]*(?:\\([^()]*\\)[^()]*)*)?\\)/gi,"$1color:var(--muted-foreground)");
}

function sanitizeStyleText(css){
  if(typeof css!=="string"||!css)return "";
  var out=fixMutedTextCss(css.replace(/@charset\\b[^;]*(?:;|$)/gi,"").replace(/@import\\b[^;]*(?:;|$)/gi,"").replace(/url\\s*\\(\\s*(['"]?)\\s*(?:(?:https?:)?\\/\\/|javascript:|vbscript:)[^)]*\\1\\s*\\)/gi,"none")).trim();
  return out?"@layer goat-user{"+out+"}":"";
}

function sanitizeAndCollectScripts(node,isFinal,scriptsOut){
  var child=gFirstChild(node);
  while(child){
    var next=gNextSibling(child);
    if(gNodeType(child)===1){
      var tag=String(gTagName(child)||"").toUpperCase();
      if(tag==="SCRIPT"){
        scriptsOut.push(child);
        var p=gParentNode(child);
        if(p)apply(removeChildFn,p,[child]);
        child=next;
        continue;
      }
      if(tag==="STYLE"){
        child.textContent=sanitizeStyleText(gTextContent(child)||"");
        child=next;
        continue;
      }
      if(FORBIDDEN_TAGS[tag]||(tag==="META"&&apply(hasAttrFn,child,["http-equiv"]))){
        var fp=gParentNode(child);
        if(fp)apply(removeChildFn,fp,[child]);
        child=next;
        continue;
      }
      var attrs=gAttrs(child);
      for(var i=attrs.length-1;i>=0;i--){
        var a=attrs[i];
        var aName=gAttrName(a);
        var aLower=String(aName||"").toLowerCase();
        var aVal=gAttrVal(a);
        var aNS=gAttrNS(a);
        var removeIt=false;
        if(aLower==="srcdoc"){
          removeIt=true;
        }else if(!isFinal&&aLower.indexOf("on")===0){
          removeIt=true;
        }else if(URL_ATTRS[aLower]&&isDangerousUrl(aLower,aVal,isFinal)){
          removeIt=true;
        }
        if(removeIt){
          if(aNS){apply(removeAttrNSFn,child,[aNS,aName.indexOf(":")!==-1?aName.split(":")[1]:aName]);}
          else{apply(removeAttrFn,child,[aName]);}
        }else if(aLower==="style"&&/var\\(\\s*--muted\\b/i.test(aVal||"")){
          var fixedStyle=fixMutedTextCss(aVal||"");
          if(fixedStyle!==aVal){apply(setAttrFn,child,[aName,fixedStyle]);}
        }else if(aLower==="fill"&&(tag==="TEXT"||tag==="TSPAN")&&/^\\s*var\\(\\s*--muted\\s*(?:,[^)]*)?\\)\\s*$/i.test(aVal||"")){
          apply(setAttrFn,child,[aName,"var(--muted-foreground)"]);
        }
      }
      if(!isFinal){
        if(tag==="BUTTON"||tag==="INPUT"||tag==="SELECT"||tag==="TEXTAREA"){
          if(!isDeclarativeTab(child)){
            apply(setAttrFn,child,["disabled","disabled"]);
          }
        }else if(tag==="A"){
          apply(setAttrFn,child,["aria-disabled","true"]);
        }
        if(apply(hasAttrFn,child,["contenteditable"])){
          apply(setAttrFn,child,["contenteditable","false"]);
        }
      }
      sanitizeAndCollectScripts(child,isFinal,scriptsOut);
    }
    child=next;
  }
}

function syncElementAttrs(target,source){
  var tAttrs=gAttrs(target);
  for(var i=tAttrs.length-1;i>=0;i--){
    var ta=tAttrs[i];
    var tName=gAttrName(ta);
    var tNS=gAttrNS(ta);
    if(tName==="data-goat-stream-enter"||tName==="data-goat-executed")continue;
    var localName=tNS&&tName.indexOf(":")!==-1?tName.split(":")[1]:tName;
    var exists=tNS?apply(hasAttrNSFn,source,[tNS,localName]):apply(hasAttrFn,source,[tName]);
    if(!exists){
      if(tNS){apply(removeAttrNSFn,target,[tNS,localName]);}
      else{apply(removeAttrFn,target,[tName]);}
    }
  }
  var sAttrs=gAttrs(source);
  for(var j=0;j<sAttrs.length;j++){
    var sa=sAttrs[j];
    var sName=gAttrName(sa);
    var sVal=gAttrVal(sa);
    var sNS=gAttrNS(sa);
    if(sNS){
      var sLocal=sName.indexOf(":")!==-1?sName.split(":")[1]:sName;
      if(apply(getAttrNSFn,target,[sNS,sLocal])!==sVal){
        apply(setAttrNSFn,target,[sNS,sName,sVal]);
      }
    }else if(apply(getAttrFn,target,[sName])!==sVal){
      apply(setAttrFn,target,[sName,sVal]);
    }
  }
}

function synchronizeChildren(target,source,isFinal){
  var sNodes=gChildNodes(source);
  var tNodes=gChildNodes(target);
  for(var i=0;i<sNodes.length;i++){
    var incoming=sNodes[i];
    var existing=tNodes[i];
    if(!existing){
      if(!isFinal&&gNodeType(incoming)===1){
        var incTag=String(gTagName(incoming)||"").toUpperCase();
        if(incTag!=="STYLE"&&incTag!=="SCRIPT"&&incTag!=="TEMPLATE"){
          apply(setAttrFn,incoming,["data-goat-stream-enter","1"]);
          apply(addEventFn,incoming,["animationend",function(){apply(removeAttrFn,this,["data-goat-stream-enter"]);},{once:true}]);
        }
      }
      apply(appendChildFn,target,[incoming]);
    }else if(gNodeType(existing)===gNodeType(incoming)){
      var nt=gNodeType(existing);
      if(nt===3||nt===8){
        if(gNodeValue(existing)!==gNodeValue(incoming))sNodeValue(existing,gNodeValue(incoming));
      }else if(nt===1&&gTagName(existing)===gTagName(incoming)&&gNS(existing)===gNS(incoming)){
        syncElementAttrs(existing,incoming);
        synchronizeChildren(existing,incoming,isFinal);
      }else{
        apply(replaceChildFn,target,[incoming,existing]);
      }
    }else{
      apply(replaceChildFn,target,[incoming,existing]);
    }
  }
  if(isFinal){
    var currentNodes=gChildNodes(target);
    for(var k=currentNodes.length-1;k>=sNodes.length;k--){
      apply(removeChildFn,target,[currentNodes[k]]);
    }
  }
}

function tabTargetId(b){
  return b?(apply(getAttrFn,b,["data-tab-target"])||apply(getAttrFn,b,["aria-controls"])||""):"";
}
function tabTriggers(list){
  return list&&list.querySelectorAll?apply(arraySlice,list.querySelectorAll('[data-tab-target],[role="tab"][aria-controls]'),[]):[];
}
function tabListKey(list,idx){
  var id=list?apply(getAttrFn,list,["id"]):"";
  return id||("tablist-"+idx);
}
function findTabPanel(list,tid){
  if(!tid)return null;
  var scopes=[];
  if(list&&list.parentElement)scopes.push(list.parentElement);
  if(root&&scopes.indexOf(root)===-1)scopes.push(root);
  for(var s=0;s<scopes.length;s++){
    var sc=scopes[s];
    if(!sc||!sc.querySelectorAll)continue;
    var dp=sc.querySelectorAll("[data-tab-panel]");
    for(var i=0;i<dp.length;i++){
      if(apply(getAttrFn,dp[i],["data-tab-panel"])===tid)return dp[i];
    }
    var ap=sc.querySelectorAll('[role="tabpanel"][id]');
    for(var j=0;j<ap.length;j++){
      if(apply(getAttrFn,ap[j],["id"])===tid)return ap[j];
    }
  }
  var el=document.getElementById?document.getElementById(tid):null;
  return el&&(!root||!root.contains||root.contains(el))?el:null;
}
function panelHasContent(p){
  if(!p)return false;
  if(p.childElementCount>0)return true;
  return (gTextContent(p)||"").trim().length>0;
}
function activateTab(list,trigger,notify){
  if(!list||!trigger)return;
  var trs=tabTriggers(list);
  for(var i=0;i<trs.length;i++){
    var b=trs[i],sel=b===trigger;
    apply(setAttrFn,b,["aria-selected",sel?"true":"false"]);
    apply(setAttrFn,b,["tabindex",sel?"0":"-1"]);
    if(b.classList)b.classList.toggle("active",sel);
    var pid=tabTargetId(b),pnl=findTabPanel(list,pid);
    if(pnl){
      pnl.hidden=!sel;
      if(sel&&pnl.style&&pnl.style.display==="none")pnl.style.display="";
      var bid=apply(getAttrFn,b,["id"]);
      if(bid&&!apply(hasAttrFn,pnl,["aria-labelledby"]))apply(setAttrFn,pnl,["aria-labelledby",bid]);
    }
  }
  if(notify!==false)scheduleMeasure();
}
function syncStreamingTabs(isFinal){
  if(!root||!root.querySelectorAll)return;
  var lists=apply(arraySlice,root.querySelectorAll('.nav.nav-pills,[role="tablist"]'),[]);
  var actEl=document.activeElement;
  for(var i=0;i<lists.length;i++){
    var list=lists[i],trs=tabTriggers(list);
    if(trs.length===0)continue;
    var lk=tabListKey(list,i);
    if(!defaultTabs[lk]){
      var def=null;
      for(var d=0;d<trs.length;d++){
        if(apply(getAttrFn,trs[d],["aria-selected"])==="true"||(trs[d].classList&&trs[d].classList.contains("active"))){
          def=trs[d];
          break;
        }
      }
      defaultTabs[lk]=tabTargetId(def||trs[0]);
    }
    var byId=createNull(null),streamTr=null,focusTr=null;
    for(var t=0;t<trs.length;t++){
      var tr=trs[t],tid=tabTargetId(tr);
      if(tid)byId[tid]=tr;
      apply(removeAttrFn,tr,["data-goat-tab-streaming"]);
      var pnl=findTabPanel(list,tid);
      if(!isFinal&&panelHasContent(pnl))streamTr=tr;
      if(pnl&&!pnl.hidden&&actEl&&pnl.contains&&pnl.contains(actEl))focusTr=tr;
    }
    if(!isFinal&&streamTr)apply(setAttrFn,streamTr,["data-goat-tab-streaming","1"]);
    var pinId=userPinnedTabs[lk],pinTr=pinId?byId[pinId]:null,defTr=defaultTabs[lk]?byId[defaultTabs[lk]]:null;
    var chosen=pinTr||focusTr||(!isFinal?(streamTr||defTr||trs[0]):(defTr||trs[0]));
    activateTab(list,chosen,false);
  }
}

function initAutoTabs(){
  syncStreamingTabs(true);
}

function initTooltips(){
  if(tooltipEl)return;
  tooltipEl=document.createElement("div");
  tooltipEl.style.cssText="position:fixed;z-index:9999;pointer-events:none;display:none;max-width:240px;padding:6px 10px;border-radius:8px;font-size:12px;background:var(--popover,var(--card));color:var(--popover-foreground,var(--foreground));border:1px solid var(--border)";
  apply(appendChildFn,document.body,[tooltipEl]);
  apply(addEventFn,root,["click",function(e){
    var el=e.target&&e.target.closest?e.target.closest("[data-tooltip]"):null;
    if(!el){tooltipEl.style.display="none";return;}
    var text=apply(getAttrFn,el,["data-tooltip"]);
    if(!text)return;
    tooltipEl.textContent=text;
    tooltipEl.style.display="block";
    var r=el.getBoundingClientRect();
    var left=Math.max(8,Math.min(window.innerWidth-248,r.left));
    var top=Math.max(8,r.top-36);
    tooltipEl.style.left=left+"px";
    tooltipEl.style.top=top+"px";
  }]);
}

function runPendingScripts(scripts){
  if(executedFinal)return;
  executedFinal=true;
  for(var i=0;i<scripts.length;i++){
    var src=scripts[i];
    if(apply(getAttrFn,src,["data-goat-executed"])==="1")continue;
    var attrs=gAttrs(src),kept=[],hasSrc=false;
    for(var j=0;j<attrs.length;j++){
      var a=attrs[j],aName=gAttrName(a),aVal=gAttrVal(a);
      if(String(aName||"").toLowerCase()==="src"){hasSrc=true;}
      else{kept.push({name:aName,value:aVal});}
    }
    var codeText=gTextContent(src)||"";
    if(hasSrc&&codeText.trim().length===0)continue;
    var el=document.createElement("script");
    apply(setAttrFn,el,["data-goat-executed","1"]);
    for(var k=0;k<kept.length;k++){
      apply(setAttrFn,el,[kept[k].name,kept[k].value]);
    }
    el.textContent=codeText;
    try{
      apply(appendChildFn,root,[el]);
    }catch(err){
      reportError("script",err&&err.message?err.message:String(err));
    }
  }
  scheduleMeasure();
}

function checkOverflow(){
  var d=document.documentElement,b=document.body;
  var x=Math.max(d.scrollWidth,b?b.scrollWidth:0,root?root.scrollWidth:0)>window.innerWidth+1;
  var y=Math.max(d.scrollHeight,b?b.scrollHeight:0)>window.innerHeight+1;
  var key=x+","+y;
  if(key===lastOverflow)return;
  lastOverflow=key;
  post({type:"goat/overflow",x:x,y:y});
}

function measureContentHeight(){
  if(!root)return 0;
  var h=Math.ceil(Math.max(root.scrollHeight,root.getBoundingClientRect().height));
  if(window.innerHeight>0&&Math.abs(h-window.innerHeight)<=1&&!vhClamped){
    vhClamped=true;
    var prev=root.style.minHeight;
    root.style.minHeight="0px";
    var clamped=Math.ceil(root.getBoundingClientRect().height);
    root.style.minHeight=prev;
    if(clamped>0&&clamped<h)h=clamped;
    vhClamped=false;
  }
  return Math.max(MIN_H,Math.min(MAX_H,h));
}

function hasVisibleContent(node){
  if(!node)return false;
  var kids=gChildNodes(node);
  for(var i=0;i<kids.length;i++){
    var c=kids[i],nt=gNodeType(c);
    if(nt===3&&String(gNodeValue(c)||"").trim().length>0)return true;
    if(nt===1){
      var tg=String(gTagName(c)||"").toUpperCase();
      if(tg==="STYLE"||tg==="SCRIPT"||tg==="TEMPLATE"||tg==="LINK"||tg==="META")continue;
      if(c.hidden||apply(hasAttrFn,c,["hidden"]))continue;
      if(tg==="SVG"||tg==="CANVAS"||tg==="IMG"||tg==="VIDEO"||tg==="HR"||tg==="INPUT"||tg==="BUTTON")return true;
      if(hasVisibleContent(c))return true;
    }
  }
  return false;
}
function hasVisibleElement(node){
  if(!node)return false;
  var kids=gChildNodes(node);
  for(var i=0;i<kids.length;i++){
    var c=kids[i];
    if(gNodeType(c)!==1)continue;
    var tg=String(gTagName(c)||"").toUpperCase();
    if(tg==="STYLE"||tg==="SCRIPT"||tg==="TEMPLATE"||tg==="LINK"||tg==="META")continue;
    if(c.hidden||apply(hasAttrFn,c,["hidden"]))continue;
    return true;
  }
  return false;
}
function measureAndReport(isFinal){
  checkOverflow();
  var now=Date.now();
  if(!isFinal&&now<frozenUntil)return;
  var h=measureContentHeight();
  var vis=hasVisibleContent(root)||(hasVisibleElement(root)&&h>=32);
  if(!readySent&&vis){
    readySent=true;
    post({type:"goat/ready",height:h});
  }
  if(!isFinal&&Math.abs(h-lastReportedH)<SLACK)return;
  sizeTimes.push(now);
  sizeVals.push(h);
  while(sizeTimes.length>0&&now-sizeTimes[0]>2000){
    sizeTimes.shift();
    sizeVals.shift();
  }
  if(!isFinal&&sizeTimes.length>40){
    var uniq=createNull(null);
    var count=0;
    for(var i=0;i<sizeVals.length;i++){
      if(!uniq[sizeVals[i]]){uniq[sizeVals[i]]=1;count++;}
    }
    if(count<=8){
      frozenUntil=now+2000;
      return;
    }
  }
  lastReportedH=h;
  post({type:"goat/size",height:h,isFinal:!!isFinal});
}

function scheduleMeasure(){
  if(rafPending)return;
  rafPending=true;
  var raf=nativeRaf||function(cb){return setTimeout(cb,16);};
  raf(function(){
    rafPending=false;
    measureAndReport(false);
  });
}

function applyPatch(payload){
  if(!payload||typeof payload!=="object"||!root)return;
  if(document.documentElement)apply(setAttrFn,document.documentElement,["data-goat-live-visual","1"]);
  var seq=typeof payload.seq==="number"?payload.seq:lastSeq+1;
  if(seq<=lastSeq)return;
  lastSeq=seq;
  var isFinal=payload.isFinal===true;
  var rawHtml=typeof payload.html==="string"?payload.html:"";
  if(rawHtml.length>MAX_BYTES){
    rawHtml=rawHtml.slice(0,MAX_BYTES);
  }
  var safeHtml=trimUnclosedTail(rawHtml,isFinal);
  var tpl=document.createElement("template");
  tpl.innerHTML=safeHtml;
  var scripts=[];
  sanitizeAndCollectScripts(tpl.content,isFinal,scripts);
  var blockedSrcs=[],blockedSeen=createNull(null);
  for(var bs=0;bs<scripts.length;bs++){
    var rawSrc=apply(getAttrFn,scripts[bs],["src"]);
    if(rawSrc!==null){
      var sl=String(rawSrc||"").trim()||"(external)";
      if(!blockedSeen[sl]){blockedSeen[sl]=true;blockedSrcs.push(sl);}
    }
  }
  if(blockedSrcs.length>0){
    var refEl=document.createElement("div");
    apply(setAttrFn,refEl,["data-goat-script-refusal","1"]);
    apply(setAttrFn,refEl,["class","callout callout-warn"]);
    apply(setAttrFn,refEl,["role","status"]);
    refEl.textContent="External script blocked in offline mode: "+blockedSrcs.join(", ");
    var firstTpl=gFirstChild(tpl.content);
    if(firstTpl&&tpl.content.insertBefore)tpl.content.insertBefore(refEl,firstTpl);
    else apply(appendChildFn,tpl.content,[refEl]);
  }
  synchronizeChildren(root,tpl.content,isFinal);
  syncStreamingTabs(isFinal);
  var emitFinal=isFinal&&!executedFinal;
  if(isFinal){
    if(typeof payload.runtimeJs==="string"&&payload.runtimeJs.length>0&&!window.__goatChartRuntimeLoaded){
      window.__goatChartRuntimeLoaded=true;
      var rtEl=document.createElement("script");
      apply(setAttrFn,rtEl,["id","goat-viz-chart-runtime"]);
      apply(setAttrFn,rtEl,["data-goat-executed","1"]);
      rtEl.textContent=payload.runtimeJs;
      try{
        apply(appendChildFn,document.head||root,[rtEl]);
      }catch(rtErr){
        reportError("script",rtErr&&rtErr.message?rtErr.message:String(rtErr));
      }
    }
    runPendingScripts(scripts);
    initTooltips();
  }
  measureAndReport(emitFinal);
}

function parseCssRgb(c){
  if(typeof c!=="string")return null;
  var s=c.trim();
  if(s.charAt(0)==="#"){
    var h=s.slice(1);
    if(h.length===3)h=h[0]+h[0]+h[1]+h[1]+h[2]+h[2];
    if(/^[0-9a-f]{6}$/i.test(h))return [parseInt(h.slice(0,2),16),parseInt(h.slice(2,4),16),parseInt(h.slice(4,6),16)];
    return null;
  }
  var m=/^rgba?\\(\\s*([0-9.]+)\\s*[,\\s]\\s*([0-9.]+)\\s*[,\\s]\\s*([0-9.]+)/i.exec(s);
  return m?[Number(m[1]),Number(m[2]),Number(m[3])]:null;
}
function relLum(rgb){
  var out=0,w=[0.2126,0.7152,0.0722];
  for(var i=0;i<3;i++){var n=Math.max(0,Math.min(255,rgb[i]))/255;out+=w[i]*(n<=0.03928?n/12.92:Math.pow((n+0.055)/1.055,2.4));}
  return out;
}
function contrastRatio(a,b){var la=relLum(a),lb=relLum(b);return (Math.max(la,lb)+0.05)/(Math.min(la,lb)+0.05);}

function applyTheme(theme){
  if(!theme||typeof theme!=="object"||!theme.tokens||typeof theme.tokens!=="object")return;
  var mode=theme.mode==="light"?"light":"dark";
  document.documentElement.classList.toggle("dark",mode==="dark");
  document.documentElement.classList.toggle("light",mode==="light");
  if(theme.highContrast){apply(setAttrFn,document.documentElement,["data-high-contrast","true"]);}
  else{apply(removeAttrFn,document.documentElement,["data-high-contrast"]);}
  if(theme.reducedMotion){apply(setAttrFn,document.documentElement,["data-reduced-motion","true"]);}
  else{apply(removeAttrFn,document.documentElement,["data-reduced-motion"]);}
  var tokens=createNull(null);
  for(var k in theme.tokens){
    if(apply(hasOwn,theme.tokens,[k])&&/^--[a-z0-9-]+$/.test(k)){
      tokens[k]=String(theme.tokens[k]).replace(/[;{}<>]/g,"");
    }
  }
  var bgRgb=parseCssRgb(tokens["--card"])||parseCssRgb(tokens["--background"])||(mode==="light"?[255,255,255]:[24,24,24]);
  var mfRgb=parseCssRgb(tokens["--muted-foreground"]);
  if(!tokens["--muted-foreground"]||(mfRgb&&contrastRatio(mfRgb,bgRgb)<4.5)){
    tokens["--muted-foreground"]=contrastFallbacks[mode].mutedForeground;
  }
  if(!tokens["--card-foreground"]){
    tokens["--card-foreground"]=tokens["--foreground"]||contrastFallbacks[mode].foreground;
  }
  var css=":root{color-scheme:"+mode+";";
  for(var tk in tokens){
    if(apply(hasOwn,tokens,[tk])){
      css+=tk+":"+tokens[tk]+";";
    }
  }
  css+="}";
  if(themeStyle)themeStyle.textContent=css;
  try{
    window.dispatchEvent(new CustomEvent("themechange",{detail:theme}));
  }catch(e){}
}

defineProp(window,"__goatVizPatch",{value:applyPatch,writable:false,configurable:false,enumerable:false});
defineProp(window,"__goatVizApplyTheme",{value:applyTheme,writable:false,configurable:false,enumerable:false});
defineProp(window,"__goatVizVisibility",{value:applyVisibility,writable:false,configurable:false,enumerable:false});

apply(addEventFn,document,["click",function(e){
  var tab=e.target&&e.target.closest?e.target.closest('.nav.nav-pills [data-tab-target],[role="tablist"] [role="tab"][aria-controls],[data-tab-target]'):null;
  if(tab){
    var list=tab.closest?tab.closest('.nav.nav-pills,[role="tablist"]'):null;
    if(list&&root){
      var allLists=apply(arraySlice,root.querySelectorAll('.nav.nav-pills,[role="tablist"]'),[]);
      var lIdx=allLists.indexOf(list);
      var lk=tabListKey(list,lIdx<0?0:lIdx);
      var tid=tabTargetId(tab);
      if(tid)userPinnedTabs[lk]=tid;
      activateTab(list,tab,true);
    }
    return;
  }
  var a=e.target&&e.target.closest?e.target.closest("a[href]"):null;
  if(!a)return;
  var href=apply(getAttrFn,a,["href"])||"";
  if(href.charAt(0)==="#"){
    e.preventDefault();
    var targetId=href.slice(1);
    var target=targetId?document.getElementById(targetId):null;
    if(target&&typeof target.scrollIntoView==="function"){
      target.scrollIntoView({behavior:"smooth",block:"nearest"});
    }
    return;
  }
  e.preventDefault();
  if(e.isTrusted&&/^https?:\\/\\//i.test(href)){
    post({type:"goat/open-link",href:href});
  }
},true]);

apply(addEventFn,document,["keydown",function(e){
  var tab=e.target&&e.target.closest?e.target.closest('.nav.nav-pills [data-tab-target],[role="tablist"] [role="tab"][aria-controls]'):null;
  if(!tab)return;
  var list=tab.closest?tab.closest('.nav.nav-pills,[role="tablist"]'):null;
  if(!list||!root)return;
  var trs=tabTriggers(list),idx=trs.indexOf(tab);
  if(idx===-1)return;
  var nextIdx=-1;
  if(e.key==="ArrowRight")nextIdx=(idx+1)%trs.length;
  else if(e.key==="ArrowLeft")nextIdx=(idx-1+trs.length)%trs.length;
  else if(e.key==="Home")nextIdx=0;
  else if(e.key==="End")nextIdx=trs.length-1;
  else if(e.key==="Enter"||e.key===" ")nextIdx=idx;
  if(nextIdx===-1)return;
  e.preventDefault();
  var nextTab=trs[nextIdx];
  var allLists=apply(arraySlice,root.querySelectorAll('.nav.nav-pills,[role="tablist"]'),[]);
  var lIdx=allLists.indexOf(list),lk=tabListKey(list,lIdx<0?0:lIdx),tid=tabTargetId(nextTab);
  if(tid)userPinnedTabs[lk]=tid;
  activateTab(list,nextTab,true);
  if(nextTab!==tab&&nextTab.focus)nextTab.focus();
},true]);

// Single rAF-coalesced ResizeObserver always reporting isFinal=false (never bypasses SLACK/oscillation breaker).
if(window.ResizeObserver&&root){
  var ro=new ResizeObserver(scheduleMeasure);
  ro.observe(root);
}
})();`;

  return `<!doctype html><html class="${modeClass}" data-goat-live-visual="1"${highContrastAttr}${reducedMotionAttr}><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover"><meta http-equiv="x-dns-prefetch-control" content="off"><meta http-equiv="Content-Security-Policy" content="${LIVE_VISUAL_CSP}"><style id="goat-viz-theme">${themeCss}</style><style id="goat-viz-kit">${LIVE_VISUAL_KIT_CSS}</style></head><body${bodyClass}><div id="goat-viz-root"${densityAttr}></div><script>${runtimeScript}</script></body></html>`;
}

export function buildLiveVisualVisibilityScript(visible: boolean): string {
  return `(function(){if(typeof window.__goatVizVisibility==="function"){window.__goatVizVisibility(${visible ? "true" : "false"});}})();true;`;
}

export function buildLiveVisualPatchScript(payload: LiveVisualPatchPayload): string {
  const cappedHtml =
    payload.html.length > WIDGET_STREAM_MAX_BYTES
      ? payload.html.slice(0, WIDGET_STREAM_MAX_BYTES)
      : payload.html;
  const patchBody: {
    html: string;
    isFinal: boolean;
    seq: number;
    runtimeJs?: string;
  } = {
    html: cappedHtml,
    isFinal: payload.isFinal,
    seq: payload.seq,
  };
  if (typeof payload.runtimeJs === "string" && payload.runtimeJs.length > 0) {
    patchBody.runtimeJs = payload.runtimeJs;
  }
  const encoded = serializeScriptValue(patchBody);
  return `(function(){if(typeof window.__goatVizPatch==="function"){window.__goatVizPatch(${encoded});}})();true;`;
}

function readOptionalRnExport<K extends keyof typeof ReactNative>(
  key: K,
): (typeof ReactNative)[K] | undefined {
  try {
    return ReactNative[key];
  } catch {
    return undefined;
  }
}

function useLiveVisualTheme(safeAreaInsets?: Partial<MobileSafeAreaInsets> | null): MobileHtmlRenderTheme {
  const { themeId, themeAppearance, themeVariables, systemColorsActive } =
    useAppearancePreferences();
  const [reducedMotion, setReducedMotion] = useState(false);

  useEffect(() => {
    let active = true;
    const accessibility = readOptionalRnExport("AccessibilityInfo");
    if (typeof accessibility?.isReduceMotionEnabled === "function") {
      void accessibility
        .isReduceMotionEnabled()
        .then((enabled) => {
          if (active) setReducedMotion(Boolean(enabled));
        })
        .catch(() => {});
    }
    const subscription =
      typeof accessibility?.addEventListener === "function"
        ? accessibility.addEventListener("reduceMotionChanged", (enabled) => {
            setReducedMotion(Boolean(enabled));
          })
        : null;
    return () => {
      active = false;
      subscription?.remove();
    };
  }, []);

  return useMemo(
    () =>
      mobileHtmlRenderTheme({
        themeId,
        appearance: themeAppearance,
        variables: themeVariables,
        systemColors: systemColorsActive,
        platform: Platform.OS,
        reducedMotion,
        safeAreaInsets,
      }),
    [themeId, themeAppearance, themeVariables, systemColorsActive, reducedMotion, safeAreaInsets],
  );
}

interface LiveVisualWebViewSurfaceProps {
  readonly html: string;
  readonly isFinal: boolean;
  readonly title: string;
  readonly theme: MobileHtmlRenderTheme;
  readonly fullscreen: boolean;
  readonly compact?: boolean | undefined;
  readonly visible?: boolean | undefined;
  readonly onReady?: (height: number) => void;
  readonly onHeightChange?: (height: number, isFinal: boolean) => void;
  readonly onError?: (error: LiveVisualRuntimeError) => void;
  readonly onFollowUp?: (prompt: string, title?: string) => void;
}

function LiveVisualWebViewSurface(props: LiveVisualWebViewSurfaceProps) {
  const { onReady, onHeightChange, onError, onFollowUp } = props;
  const [bridgeSecret] = useState(generateBridgeSecret);
  const [initialTheme] = useState(() => createGoatVizThemePayload(props.theme));
  const [generation, setGeneration] = useState(0);
  const [ready, setReady] = useState(false);
  const [overflow, setOverflow] = useState({ x: false, y: false });
  const webViewRef = useRef<WebView<object>>(null);
  const shellLoadedRef = useRef(false);
  const seqRef = useRef(0);
  const lastInjectedAtRef = useRef(0);
  const lastTouchEndAtRef = useRef(0);
  const throttleTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const latestContentRef = useRef({ html: props.html, isFinal: props.isFinal });
  const latestThemeScriptRef = useRef("");
  const lastInjectedThemeScriptRef = useRef("");
  const callbacksRef = useRef({ onReady, onHeightChange, onError, onFollowUp });
  const crashCountRef = useRef(0);
  const generationRef = useRef(0);
  const runtimeInjectedGenRef = useRef(-1);
  const mountedRef = useRef(true);
  const cancelRevealRef = useRef<(() => void) | null>(null);
  const themeScript = useMemo(() => buildGoatVizThemeInjectScript(props.theme), [props.theme]);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      cancelRevealRef.current?.();
      cancelRevealRef.current = null;
    };
  }, []);

  useEffect(() => {
    latestContentRef.current = { html: props.html, isFinal: props.isFinal };
  }, [props.html, props.isFinal]);

  useEffect(() => {
    latestThemeScriptRef.current = themeScript;
  }, [themeScript]);

  useEffect(() => {
    callbacksRef.current = { onReady, onHeightChange, onError, onFollowUp };
  }, [onReady, onHeightChange, onError, onFollowUp]);

  // 1-time static bootstrap shell per (bridgeSecret, generation); streaming chunks NEVER change `source`.
  // Crash recovery bumps `generation`, which must hand the remounted WebView a fresh `source` object.
  const compact = props.compact === true;
  const surfaceVisible = props.visible !== false;
  const source = useMemo(
    () => {
      void generation;
      return {
        html: buildLiveVisualBootstrapShell(bridgeSecret, initialTheme, props.fullscreen, {
          compact,
        }),
        baseUrl: LIVE_VISUAL_BASE_URL,
      };
    },
    [bridgeSecret, initialTheme, props.fullscreen, compact, generation],
  );

  const injectPatch = useCallback(
    (rawHtml: string, isFinal: boolean, runtimeMod?: VizChartRuntimeModule) => {
      if (!shellLoadedRef.current || !webViewRef.current) return;
      const html = runtimeMod ? runtimeMod.rewriteExternalChartScripts(rawHtml) : rawHtml;
      let runtimeJs: string | undefined;
      if (
        isFinal &&
        runtimeMod &&
        runtimeMod.needsChartRuntime(rawHtml) &&
        runtimeInjectedGenRef.current !== generationRef.current
      ) {
        runtimeJs = runtimeMod.GOAT_VIZ_CHART_RUNTIME_JS;
        runtimeInjectedGenRef.current = generationRef.current;
      }
      seqRef.current += 1;
      lastInjectedAtRef.current = Date.now();
      webViewRef.current.injectJavaScript(
        buildLiveVisualPatchScript({
          html,
          isFinal,
          seq: seqRef.current,
          ...(runtimeJs ? { runtimeJs } : {}),
        }),
      );
    },
    [],
  );

  const flushPatchNow = useCallback(() => {
    if (throttleTimerRef.current !== null) {
      clearTimeout(throttleTimerRef.current);
      throttleTimerRef.current = null;
    }
    if (!shellLoadedRef.current || !webViewRef.current) return;
    const { html, isFinal } = latestContentRef.current;
    if (isFinal && MOBILE_CHART_RUNTIME_PRECHECK_RE.test(html)) {
      if (cachedVizChartRuntimeModule) {
        injectPatch(html, isFinal, cachedVizChartRuntimeModule);
        return;
      }
      const targetGen = generationRef.current;
      void loadVizChartRuntimeModule().then(
        (mod) => {
          if (
            !mountedRef.current ||
            !shellLoadedRef.current ||
            !webViewRef.current ||
            generationRef.current !== targetGen
          ) {
            return;
          }
          const latest = latestContentRef.current;
          injectPatch(latest.html, latest.isFinal, mod);
        },
        () => {
          if (
            !mountedRef.current ||
            !shellLoadedRef.current ||
            !webViewRef.current ||
            generationRef.current !== targetGen
          ) {
            return;
          }
          const latest = latestContentRef.current;
          injectPatch(latest.html, latest.isFinal);
        },
      );
      return;
    }
    injectPatch(html, isFinal);
  }, [injectPatch]);

  useEffect(() => {
    if (!shellLoadedRef.current) return;
    if (props.isFinal) {
      flushPatchNow();
      return;
    }
    const elapsed = Date.now() - lastInjectedAtRef.current;
    if (elapsed >= LIVE_VISUAL_PATCH_THROTTLE_MS) {
      flushPatchNow();
      return;
    }
    if (throttleTimerRef.current === null) {
      throttleTimerRef.current = setTimeout(() => {
        throttleTimerRef.current = null;
        flushPatchNow();
      }, LIVE_VISUAL_PATCH_THROTTLE_MS - elapsed);
    }
  }, [props.html, props.isFinal, flushPatchNow]);

  useEffect(() => {
    return () => {
      if (throttleTimerRef.current !== null) {
        clearTimeout(throttleTimerRef.current);
        throttleTimerRef.current = null;
      }
    };
  }, []);

  useEffect(() => {
    if (!shellLoadedRef.current || !webViewRef.current) return;
    if (lastInjectedThemeScriptRef.current === themeScript) return;
    lastInjectedThemeScriptRef.current = themeScript;
    webViewRef.current.injectJavaScript(themeScript);
  }, [themeScript]);

  useEffect(() => {
    if (!shellLoadedRef.current || !webViewRef.current) return;
    webViewRef.current.injectJavaScript(buildLiveVisualVisibilityScript(surfaceVisible));
  }, [surfaceVisible]);

  const handleLoadEnd = useCallback(() => {
    shellLoadedRef.current = true;
    const nextThemeScript = latestThemeScriptRef.current || themeScript;
    lastInjectedThemeScriptRef.current = nextThemeScript;
    webViewRef.current?.injectJavaScript(nextThemeScript);
    webViewRef.current?.injectJavaScript(buildLiveVisualVisibilityScript(surfaceVisible));
    flushPatchNow();
  }, [flushPatchNow, surfaceVisible, themeScript]);

  const handleProcessTerminated = useCallback(() => {
    crashCountRef.current += 1;
    if (crashCountRef.current > LIVE_VISUAL_MAX_CRASH_RECOVERIES) {
      callbacksRef.current.onError?.({
        kind: "runtime",
        message: "Visual process terminated repeatedly.",
      });
      return;
    }
    shellLoadedRef.current = false;
    lastInjectedThemeScriptRef.current = "";
    cancelRevealRef.current?.();
    cancelRevealRef.current = null;
    setReady(false);
    setOverflow({ x: false, y: false });
    generationRef.current += 1;
    setGeneration(generationRef.current);
  }, []);

  const revealAfterPaint = useCallback(() => {
    if (cancelRevealRef.current !== null) return;
    cancelRevealRef.current = scheduleDoubleRafReveal(() => {
      cancelRevealRef.current = null;
      if (mountedRef.current) setReady(true);
    });
  }, []);

  const handleMessage = useCallback(
    (event: WebViewMessageEvent) => {
      const message = parseLiveVisualBridgeMessage(event.nativeEvent.data, bridgeSecret);
      if (message === null) return;
      const {
        onReady: readyCb,
        onHeightChange: heightChangeCb,
        onError: errorCb,
        onFollowUp: followUpCb,
      } = callbacksRef.current;
      switch (message.type) {
        case "goat/ready":
          revealAfterPaint();
          readyCb?.(message.height);
          break;
        case "goat/size":
          revealAfterPaint();
          heightChangeCb?.(message.height, message.isFinal);
          break;
        case "goat/overflow":
          setOverflow({ x: message.x, y: message.y });
          break;
        case "goat/error":
          errorCb?.({
            kind: message.kind,
            message: message.message,
            line: message.line,
          });
          break;
        case "goat/open-link":
          if (isRecentNativeTouch(lastTouchEndAtRef.current)) {
            void tryOpenWebLink(message.href, "external-link");
          }
          break;
        case "goat/follow-up":
          if (isRecentNativeTouch(lastTouchEndAtRef.current)) {
            followUpCb?.(message.prompt, message.title);
          }
          break;
      }
    },
    [bridgeSecret, revealAfterPaint],
  );

  // Gesture arbitration:
  // Inline disables outer vertical scroll (`scrollEnabled={false}`) so vertical thread swipes
  // stay with LegendList; Android's patched RNCWebView retains horizontal drags (`distanceX > distanceY`)
  // for `.viz-table-wrap`/`.viz-scroll-x`. Fullscreen enables full scrolling (`nestedScrollEnabled`).
  const scrollEnabled = props.fullscreen;
  const nestedScrollEnabled = props.fullscreen || (overflow.x && Platform.OS === "ios");

  return (
    <View
      className="flex-1"
      onTouchEnd={() => {
        lastTouchEndAtRef.current = Date.now();
      }}
    >
      <WebView<object>
        key={generation}
        ref={webViewRef}
        source={source}
        originWhitelist={[...LIVE_VISUAL_ORIGIN_WHITELIST]}
        incognito
        cacheEnabled={false}
        domStorageEnabled={false}
        thirdPartyCookiesEnabled={false}
        sharedCookiesEnabled={false}
        geolocationEnabled={false}
        mediaCapturePermissionGrantType="deny"
        allowsBackForwardNavigationGestures={false}
        javaScriptEnabled
        allowFileAccess={false}
        allowFileAccessFromFileURLs={false}
        allowUniversalAccessFromFileURLs={false}
        mixedContentMode="never"
        javaScriptCanOpenWindowsAutomatically={false}
        setSupportMultipleWindows={true}
        accessibilityLabel={props.title}
        style={{ flex: 1, backgroundColor: "transparent", opacity: ready ? 1 : 0 }}
        allowsInlineMediaPlayback
        contentInsetAdjustmentBehavior={props.fullscreen ? "automatic" : "never"}
        bounces={props.fullscreen}
        showsVerticalScrollIndicator={props.fullscreen}
        showsHorizontalScrollIndicator={props.fullscreen || overflow.x}
        scrollEnabled={scrollEnabled}
        nestedScrollEnabled={nestedScrollEnabled}
        overScrollMode={props.fullscreen ? "always" : "never"}
        onShouldStartLoadWithRequest={shouldAllowLiveVisualNavigation}
        onOpenWindow={(event) => {
          const url = event.nativeEvent.targetUrl;
          if (
            isRecentNativeTouch(lastTouchEndAtRef.current) &&
            typeof url === "string" &&
            /^https?:\/\//i.test(url)
          ) {
            void tryOpenWebLink(url, "external-link");
          }
        }}
        onLoadEnd={handleLoadEnd}
        onMessage={handleMessage}
        onContentProcessDidTerminate={handleProcessTerminated}
        onRenderProcessGone={handleProcessTerminated}
      />
      {ready ? null : (
        <View
          pointerEvents="none"
          className="absolute inset-0 items-center justify-center bg-transparent"
        >
          <AppActivityIndicator />
        </View>
      )}
    </View>
  );
}

export interface LiveVisualWebViewProps {
  readonly id: string;
  readonly html: string;
  readonly isFinal: boolean;
  readonly mode?: LiveVisualMode | undefined;
  readonly compact?: boolean | undefined;
  readonly title?: string | undefined;
  readonly initialHeight?: number | undefined;
  readonly visible?: boolean | undefined;
  readonly safeAreaInsets?: Partial<MobileSafeAreaInsets> | null | undefined;
  readonly pool?: WidgetWebViewLruPool | undefined;
  readonly onRequestFix?: ((errorMessage: string) => void) | undefined;
  readonly onFollowUp?: ((prompt: string, title?: string) => void) | undefined;
}

export const LiveVisualWebView = memo(function LiveVisualWebView(props: LiveVisualWebViewProps) {
  const theme = useLiveVisualTheme(props.safeAreaInsets);
  const feedVisibility = useContext(ThreadWidgetVisibilityContext);
  const pool = props.pool ?? mobileWidgetWebViewLru;
  const effectiveVisible =
    props.visible !== undefined ? props.visible : (feedVisibility?.visible ?? true);
  const sizeVisible = feedVisibility?.sizeVisible;

  const [fullscreenOpen, setFullscreenOpen] = useState(false);
  const [runtimeError, setRuntimeError] = useState<LiveVisualRuntimeError | null>(null);
  const [height, setHeight] = useState<number>(
    () =>
      pool.getCachedHeight(props.id) ??
      getCachedWidgetHeight(props.id) ??
      clampLiveVisualHeight(props.initialHeight ?? LIVE_VISUAL_DEFAULT_HEIGHT),
  );
  const heightRef = useRef(height);
  const isFinalRef = useRef(props.isFinal);
  const prevIdRef = useRef(props.id);
  const heightDebounceRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const pendingHeightRef = useRef<number | null>(null);

  useEffect(() => {
    heightRef.current = height;
  }, [height]);

  useEffect(() => {
    isFinalRef.current = props.isFinal;
  }, [props.isFinal]);

  // Reset recycled cell state whenever LegendList rebinds this component to a different visual id.
  useEffect(() => {
    if (prevIdRef.current === props.id) return;
    prevIdRef.current = props.id;
    if (heightDebounceRef.current !== null) {
      clearTimeout(heightDebounceRef.current);
      heightDebounceRef.current = null;
    }
    pendingHeightRef.current = null;
    const nextHeight =
      pool.getCachedHeight(props.id) ??
      getCachedWidgetHeight(props.id) ??
      clampLiveVisualHeight(props.initialHeight ?? LIVE_VISUAL_DEFAULT_HEIGHT);
    heightRef.current = nextHeight;
    setHeight(nextHeight);
    setRuntimeError(null);
    setFullscreenOpen(false);
  }, [props.id, pool, props.initialHeight]);

  const active = useWidgetWebViewSlot(props.id, {
    visible: effectiveVisible && !fullscreenOpen,
    streaming: !props.isFinal && !fullscreenOpen,
    sizeVisible,
    pool,
  });

  useEffect(() => {
    return () => {
      if (heightDebounceRef.current !== null) {
        clearTimeout(heightDebounceRef.current);
        heightDebounceRef.current = null;
      }
    };
  }, []);

  const commitHeight = useCallback(
    (nextHeight: number) => {
      heightRef.current = nextHeight;
      setHeight(nextHeight);
      pool.setCachedHeight(props.id, nextHeight);
      if (pool !== mobileWidgetWebViewLru) {
        setCachedWidgetHeight(props.id, nextHeight);
      }
    },
    [pool, props.id],
  );

  const handleReady = useCallback(
    (measuredHeight: number) => {
      if (measuredHeight <= 0) return;
      const currentHeight = heightRef.current;
      const next = computeSteppedStreamHeight(currentHeight, measuredHeight, isFinalRef.current);
      if (next !== currentHeight) {
        commitHeight(next);
      }
    },
    [commitHeight],
  );

  const handleHeightChange = useCallback(
    (measuredHeight: number, isFinal: boolean) => {
      const currentHeight = heightRef.current;
      if (isFinal) {
        if (heightDebounceRef.current !== null) {
          clearTimeout(heightDebounceRef.current);
          heightDebounceRef.current = null;
        }
        pendingHeightRef.current = null;
        const exact = computeSteppedStreamHeight(currentHeight, measuredHeight, true);
        commitHeight(exact);
        return;
      }
      const stepped = computeSteppedStreamHeight(currentHeight, measuredHeight, false);
      if (stepped === currentHeight) return;
      pendingHeightRef.current = stepped;
      if (heightDebounceRef.current === null) {
        heightDebounceRef.current = setTimeout(() => {
          heightDebounceRef.current = null;
          if (pendingHeightRef.current !== null) {
            commitHeight(pendingHeightRef.current);
            pendingHeightRef.current = null;
          }
        }, LIVE_VISUAL_HEIGHT_DEBOUNCE_MS);
      }
    },
    [commitHeight],
  );

  const title = props.title?.trim() || "Live Visual";
  const NativeModal = readOptionalRnExport("Modal");

  return (
    <View className="my-2 w-full">
      <View className="mb-1 flex-row items-center justify-between gap-2">
        <View className="min-w-0 flex-1 flex-row items-center gap-1.5">
          <Text className="min-w-0 shrink text-xs text-foreground-muted" numberOfLines={1}>
            {title}
            {props.mode === "wide" ? " (Wide)" : ""}
          </Text>
        </View>
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={`Expand ${title}`}
          hitSlop={8}
          className="min-h-11 min-w-11 items-center justify-center rounded-full border border-border bg-card"
          onPress={() => setFullscreenOpen(true)}
        >
          <SymbolView
            name="arrow.up.left.and.arrow.down.right"
            size={14}
            tintColorClassName="accent-foreground-muted"
            type="monochrome"
          />
        </Pressable>
      </View>

      <View
        style={{ height }}
        className="w-full overflow-hidden rounded-xl border border-border bg-transparent"
      >
        {active ? (
          <LiveVisualWebViewSurface
            key={props.id}
            html={props.html}
            isFinal={props.isFinal}
            title={title}
            theme={theme}
            fullscreen={false}
            compact={props.compact}
            visible={effectiveVisible && active}
            onReady={handleReady}
            onHeightChange={handleHeightChange}
            onError={setRuntimeError}
            onFollowUp={props.onFollowUp}
          />
        ) : (
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={`Restore ${title}`}
            className="flex-1 items-center justify-center gap-1 bg-card px-4"
            onPress={() => pool.touchSlot(props.id)}
          >
            <Text className="font-goat-medium text-sm text-foreground" numberOfLines={1}>
              {title}
            </Text>
            <Text className="text-xs text-foreground-muted">
              Tap or scroll to restore visual
            </Text>
          </Pressable>
        )}
      </View>

      {runtimeError ? (
        <View
          accessibilityRole="alert"
          className="mt-1.5 flex-row items-center justify-between gap-2 rounded-xl border border-danger-border bg-danger px-3 py-2"
        >
          <Text className="min-w-0 flex-1 text-xs text-danger-foreground" numberOfLines={2}>
            Visual error: {runtimeError.message}
          </Text>
          <View className="flex-row items-center gap-1.5">
            {props.onRequestFix ? (
              <Pressable
                accessibilityRole="button"
                accessibilityLabel="Fix visual error"
                className="min-h-11 items-center justify-center rounded-lg bg-primary px-3"
                onPress={() => props.onRequestFix?.(runtimeError.message)}
              >
                <Text className="font-goat-medium text-xs text-primary-foreground">Fix</Text>
              </Pressable>
            ) : null}
            <Pressable
              accessibilityRole="button"
              accessibilityLabel="Dismiss visual error"
              hitSlop={6}
              className="min-h-11 min-w-11 items-center justify-center rounded-lg border border-border bg-card"
              onPress={() => setRuntimeError(null)}
            >
              <Text className="text-xs text-foreground">Dismiss</Text>
            </Pressable>
          </View>
        </View>
      ) : null}

      {fullscreenOpen && NativeModal ? (
        <NativeModal
          visible={fullscreenOpen}
          animationType="slide"
          presentationStyle="pageSheet"
          onRequestClose={() => setFullscreenOpen(false)}
        >
          <View className="flex-1 bg-screen">
            <View className="flex-row items-center justify-between border-b border-border px-4 py-3">
              <Text className="min-w-0 flex-1 font-goat-semibold text-base text-foreground" numberOfLines={1}>
                {title}
              </Text>
              <Pressable
                accessibilityRole="button"
                accessibilityLabel={`Close ${title}`}
                className="min-h-11 min-w-11 items-center justify-center rounded-full border border-border bg-card px-3"
                onPress={() => setFullscreenOpen(false)}
              >
                <Text className="font-goat-medium text-sm text-foreground">Done</Text>
              </Pressable>
            </View>
            <LiveVisualWebViewSurface
              key={props.id}
              html={props.html}
              isFinal={props.isFinal}
              title={title}
              theme={theme}
              fullscreen
              compact={props.compact}
              visible
              onError={setRuntimeError}
              onFollowUp={props.onFollowUp}
            />
          </View>
        </NativeModal>
      ) : null}
    </View>
  );
});
