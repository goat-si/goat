import {
  WIDGET_STREAM_MAX_BYTES,
  goatVizPatchMessage,
  truncateWidgetHtmlToBudget,
  type HtmlRenderTheme,
} from "@goat2/client/html-render";
import {
  buildLiveVisualShellHtml,
  buildLiveVisualShellUrl,
  canLoadLiveVisualShellRoute,
} from "./liveVisualShell";

export interface LiveVisualShellState {
  readonly key: string;
  readonly url: string | null;
  readonly html: string | null;
}

export function createLiveVisualShellState(
  initialTheme: HtmlRenderTheme,
  compact: boolean,
): LiveVisualShellState {
  const key = compact ? "1" : "0";
  return canLoadLiveVisualShellRoute()
    ? { key, url: buildLiveVisualShellUrl(initialTheme, { compact }), html: null }
    : { key, url: null, html: buildLiveVisualShellHtml(initialTheme, { compact }) };
}

export function releaseLiveVisualTimersAndPort(refs: {
  readonly pendingPatchTimerRef: { current: ReturnType<typeof setTimeout> | null };
  readonly heightDebounceTimerRef: { current: ReturnType<typeof setTimeout> | null };
  readonly portRef: { current: MessagePort | null };
}): void {
  if (refs.pendingPatchTimerRef.current !== null) {
    clearTimeout(refs.pendingPatchTimerRef.current);
    refs.pendingPatchTimerRef.current = null;
  }
  if (refs.heightDebounceTimerRef.current !== null) {
    clearTimeout(refs.heightDebounceTimerRef.current);
    refs.heightDebounceTimerRef.current = null;
  }
  refs.portRef.current?.close();
  refs.portRef.current = null;
}

const FAST_CHART_SIGNAL_HINT_RE = /\bchart\b|chart(?:\.umd)?(?:\.min)?\.js|chart\.js|goatviz/i;
const EXTERNAL_CHART_SCRIPT_STRIP_RE =
  /<script\b[^>]*\bsrc\s*=\s*(?:"[^"]*(?:cdn\.jsdelivr\.net\/npm\/chart\.js|cdnjs\.cloudflare\.com\/ajax\/libs\/Chart\.js|unpkg\.com\/chart\.js|chart(?:\.umd)?(?:\.min)?\.js)[^"]*"|'[^']*(?:cdn\.jsdelivr\.net\/npm\/chart\.js|cdnjs\.cloudflare\.com\/ajax\/libs\/Chart\.js|unpkg\.com\/chart\.js|chart(?:\.umd)?(?:\.min)?\.js)[^']*')[^>]*>\s*<\/script>/gi;

let vizChartRuntimeModulePromise: Promise<typeof import("./vizChartRuntimeLazy")> | null = null;

function loadVizChartRuntimeModule(): Promise<typeof import("./vizChartRuntimeLazy")> {
  if (vizChartRuntimeModulePromise === null) {
    vizChartRuntimeModulePromise = import("./vizChartRuntimeLazy").catch((err: unknown) => {
      vizChartRuntimeModulePromise = null;
      throw err;
    });
  }
  return vizChartRuntimeModulePromise;
}

export function stripExternalChartScripts(html: string): string {
  return html.replace(EXTERNAL_CHART_SCRIPT_STRIP_RE, "");
}

export interface LiveVisualPatchDispatchContext {
  readonly port: MessagePort;
  readonly isCurrentPort: (port: MessagePort) => boolean;
  readonly getLatest: () => { readonly html: string; readonly isFinal: boolean };
  readonly getChartRuntimeSent: () => boolean;
  readonly setChartRuntimeSent: (sent: boolean) => void;
  readonly getChartRuntimeLoadingPort: () => MessagePort | null;
  readonly setChartRuntimeLoadingPort: (port: MessagePort | null) => void;
  readonly nextSeq: () => number;
  readonly markPatchedNow: () => void;
}

export function dispatchLiveVisualPatch(ctx: LiveVisualPatchDispatchContext): void {
  const { port } = ctx;
  const latest = ctx.getLatest();
  const clipped = truncateWidgetHtmlToBudget(
    stripExternalChartScripts(latest.html),
    WIDGET_STREAM_MAX_BYTES,
  );
  const maybeNeedsChartRuntime =
    latest.isFinal &&
    !ctx.getChartRuntimeSent() &&
    FAST_CHART_SIGNAL_HINT_RE.test(latest.html);

  if (maybeNeedsChartRuntime) {
    if (ctx.getChartRuntimeLoadingPort() === port) return;
    ctx.setChartRuntimeLoadingPort(port);
    void loadVizChartRuntimeModule().then(
      (mod) => {
        if (!ctx.isCurrentPort(port)) return;
        ctx.setChartRuntimeLoadingPort(null);
        const current = ctx.getLatest();
        const rewritten = mod.rewriteExternalChartScripts(current.html);
        const currentClipped = truncateWidgetHtmlToBudget(rewritten, WIDGET_STREAM_MAX_BYTES);
        const runtimeJs =
          current.isFinal && mod.needsChartRuntime(current.html)
            ? mod.loadVizChartRuntime()
            : undefined;
        if (runtimeJs !== undefined) {
          ctx.setChartRuntimeSent(true);
        }
        const seq = ctx.nextSeq();
        ctx.markPatchedNow();
        port.postMessage(goatVizPatchMessage(currentClipped.html, current.isFinal, seq, runtimeJs));
      },
      () => {
        if (!ctx.isCurrentPort(port)) return;
        ctx.setChartRuntimeLoadingPort(null);
        const current = ctx.getLatest();
        const currentClipped = truncateWidgetHtmlToBudget(
          stripExternalChartScripts(current.html),
          WIDGET_STREAM_MAX_BYTES,
        );
        const seq = ctx.nextSeq();
        ctx.markPatchedNow();
        port.postMessage(goatVizPatchMessage(currentClipped.html, current.isFinal, seq));
      },
    );
    return;
  }

  const seq = ctx.nextSeq();
  ctx.markPatchedNow();
  port.postMessage(goatVizPatchMessage(clipped.html, latest.isFinal, seq));
}
