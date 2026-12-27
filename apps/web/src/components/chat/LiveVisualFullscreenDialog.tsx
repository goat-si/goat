import { useLatestRef } from "../../lib/useLatest.ts";
import { useEffect, useEffectEvent, useRef, useState } from "react";
import { HTML_RENDER_COLUMN_WIDTH } from "@goat2/contracts/agentSurface/html";
import { htmlRenderFrameHeight } from "@goat2/client/runtime/shared/htmlRender";
import { ARTIFACT_IFRAME_PERMISSIONS_POLICY, scheduleDoubleRafReveal } from "@goat2/client";
import {
  GOAT_VIZ_HANDSHAKE_TYPE,
  WIDGET_STREAM_MAX_BYTES,
  goatVizPatchMessage,
  goatVizThemeMessage,
  readGoatVizError,
  readGoatVizFollowUp,
  readGoatVizOpenLink,
  readGoatVizReady,
  readGoatVizResize,
  truncateWidgetHtmlToBudget,
  type GoatVizErrorKind,
  type HtmlRenderReference,
  type WidgetDisplayMode,
} from "@goat2/client/html-render";
import { MinusIcon, PlusIcon, TriangleAlertIcon, WrenchIcon, XIcon } from "~/components/solar";
import { Button } from "~/components/ui/button";
import { Dialog, DialogPopup, DialogTitle } from "~/components/ui/dialog";
import { useHtmlRenderTheme } from "~/hooks/useHtmlRenderTheme";
import { observeResize } from "~/lib/observeResize";
import { useWebT } from "../../i18n/index.ts";
import {
  buildLiveVisualShellUrl,
  canLoadLiveVisualShellRoute,
} from "~/lib/liveVisual/liveVisualShell";
import { buildLiveVisualShellHtml } from "~/lib/liveVisual/liveVisualShellDocument";
import {
  confirmLiveVisualFollowUp,
  currentHostOrigin,
  sanitizeConfirmTitleLabel,
} from "~/lib/liveVisual/liveVisualLinkGuard";
import { requestConfirmDialog } from "~/confirmDialog";
import type { LiveVisualFixRequest, LiveVisualFollowUpRequest } from "./LiveVisualFrame";

const FAST_CHART_SIGNAL_HINT_RE = /\bchart\b|chart(?:\.umd)?(?:\.min)?\.js|chart\.js|goatviz/i;
const EXTERNAL_CHART_SCRIPT_STRIP_RE =
  /<script\b[^>]*\bsrc\s*=\s*(?:"[^"]*(?:cdn\.jsdelivr\.net\/npm\/chart\.js|cdnjs\.cloudflare\.com\/ajax\/libs\/Chart\.js|unpkg\.com\/chart\.js|chart(?:\.umd)?(?:\.min)?\.js)[^"]*"|'[^']*(?:cdn\.jsdelivr\.net\/npm\/chart\.js|cdnjs\.cloudflare\.com\/ajax\/libs\/Chart\.js|unpkg\.com\/chart\.js|chart(?:\.umd)?(?:\.min)?\.js)[^']*')[^>]*>\s*<\/script>/gi;

let vizChartRuntimeModulePromise: Promise<typeof import("~/lib/liveVisual/vizChartRuntimeLazy")> | null = null;
function loadVizChartRuntimeModule(): Promise<typeof import("~/lib/liveVisual/vizChartRuntimeLazy")> {
  if (vizChartRuntimeModulePromise === null) {
    vizChartRuntimeModulePromise = import("~/lib/liveVisual/vizChartRuntimeLazy").catch((err: unknown) => {
      vizChartRuntimeModulePromise = null;
      throw err;
    });
  }
  return vizChartRuntimeModulePromise;
}

interface DialogVisualError {
  readonly kind: GoatVizErrorKind;
  readonly message: string;
  readonly line?: number | undefined;
}

export interface LiveVisualFullscreenDialogProps {
  readonly id: string;
  readonly html: string;
  readonly isFinal: boolean;
  readonly mode?: WidgetDisplayMode | undefined;
  readonly compact?: boolean | undefined;
  readonly htmlRender: HtmlRenderReference;
  readonly onOpenLink: (href: string, modifiers: { metaKey: boolean; ctrlKey: boolean }) => void;
  readonly onFixVisual?: ((request: LiveVisualFixRequest) => void) | undefined;
  readonly onFollowUp?: ((request: LiveVisualFollowUpRequest) => void) | undefined;
  readonly onClose: () => void;
}

export function LiveVisualFullscreenDialog(props: LiveVisualFullscreenDialogProps) {
  const t = useWebT();
  const theme = useHtmlRenderTheme();
  const compact = props.compact === true;
  const [zoom, setZoom] = useState(1);
  const closeButtonRef = useRef<HTMLButtonElement>(null);
  const [width, setWidth] = useState(HTML_RENDER_COLUMN_WIDTH);
  const [contentHeight, setContentHeight] = useState<number>();
  const [frameRevealed, setFrameRevealed] = useState(false);
  const [runtimeError, setRuntimeError] = useState<DialogVisualError | null>(null);
  const [errorDismissed, setErrorDismissed] = useState(false);
  const cancelRevealRef = useRef<(() => void) | null>(null);

  const [initialTheme] = useState(theme);
  const useShellRoute = canLoadLiveVisualShellRoute();
  const shellKey = compact ? "1" : "0";
  const [shell, setShell] = useState<{ key: string; url: string | null; html: string | null } | null>(null);
  if (shell === null || shell.key !== shellKey) {
    setShell(useShellRoute
      ? {
          key: shellKey,
          url: buildLiveVisualShellUrl(initialTheme, { compact }),
          html: null,
        }
      : {
          key: shellKey,
          url: null,
          html: buildLiveVisualShellHtml(initialTheme, { compact }),
        });
  }
  const shellUrl = shell?.url ?? null;
  const shellHtml = shell?.html ?? null;

  const frameRef = useRef<HTMLIFrameElement>(null);
  const portRef = useRef<MessagePort | null>(null);
  const loadCountRef = useRef(0);
  const seqRef = useRef(0);
  const chartRuntimeSentRef = useRef(false);
  const chartRuntimeLoadingPortRef = useRef<MessagePort | null>(null);
  const confirmingFollowUpRef = useRef(false);
  const mountedRef = useRef(true);
  const latestPropsRef = useLatestRef({ id: props.id, html: props.html, isFinal: props.isFinal });

  const flushPatch = useEffectEvent(() => {
    const port = portRef.current;
    if (port === null) return;
    const latest = latestPropsRef.current;
    const stripped = latest.html.replace(EXTERNAL_CHART_SCRIPT_STRIP_RE, "");
    const clipped = truncateWidgetHtmlToBudget(stripped, WIDGET_STREAM_MAX_BYTES);
    const maybeNeedsChartRuntime =
      latest.isFinal &&
      !chartRuntimeSentRef.current &&
      FAST_CHART_SIGNAL_HINT_RE.test(latest.html);
    if (maybeNeedsChartRuntime) {
      if (chartRuntimeLoadingPortRef.current === port) return;
      chartRuntimeLoadingPortRef.current = port;
      void loadVizChartRuntimeModule().then(
        (mod) => {
          if (portRef.current !== port) return;
          chartRuntimeLoadingPortRef.current = null;
          const current = latestPropsRef.current;
          const rewritten = mod.rewriteExternalChartScripts(current.html);
          const currentClipped = truncateWidgetHtmlToBudget(rewritten, WIDGET_STREAM_MAX_BYTES);
          const runtimeJs =
            current.isFinal && mod.needsChartRuntime(current.html)
              ? mod.loadVizChartRuntime()
              : undefined;
          if (runtimeJs !== undefined) {
            chartRuntimeSentRef.current = true;
          }
          seqRef.current += 1;
          port.postMessage(
            goatVizPatchMessage(currentClipped.html, current.isFinal, seqRef.current, runtimeJs),
          );
        },
        () => {
          if (portRef.current !== port) return;
          chartRuntimeLoadingPortRef.current = null;
          const current = latestPropsRef.current;
          const currentStripped = current.html.replace(EXTERNAL_CHART_SCRIPT_STRIP_RE, "");
          const currentClipped = truncateWidgetHtmlToBudget(currentStripped, WIDGET_STREAM_MAX_BYTES);
          seqRef.current += 1;
          port.postMessage(
            goatVizPatchMessage(currentClipped.html, current.isFinal, seqRef.current),
          );
        },
      );
      return;
    }
    seqRef.current += 1;
    port.postMessage(goatVizPatchMessage(clipped.html, latest.isFinal, seqRef.current));
  });

  const requestFollowUp = useEffectEvent((request: LiveVisualFollowUpRequest) => {
    const trimmedPrompt = request.prompt.trim();
    if (!props.onFollowUp || trimmedPrompt.length === 0 || confirmingFollowUpRef.current) return;
    const requestVisualId = latestPropsRef.current.id;
    confirmingFollowUpRef.current = true;
    const safeTitle = sanitizeConfirmTitleLabel(props.htmlRender.title) || t("chat.liveVisual");
    void confirmLiveVisualFollowUp(
      trimmedPrompt,
      t("mcpApp.confirmSendMessage", { server: safeTitle }),
      requestConfirmDialog,
    )
      .then((confirmed) => {
        if (!confirmed || !mountedRef.current || latestPropsRef.current.id !== requestVisualId) {
          return;
        }
        props.onFollowUp?.({ prompt: trimmedPrompt, title: request.title });
      })
      .finally(() => {
        confirmingFollowUpRef.current = false;
      });
  });

  const onPortMessage = useEffectEvent((event: MessageEvent) => {
    const readyMsg = readGoatVizReady(event.data);
    if (readyMsg !== undefined) {
      if (readyMsg.height > 0) setContentHeight(Math.ceil(readyMsg.height));
      if (!frameRevealed) {
        cancelRevealRef.current?.();
        cancelRevealRef.current = scheduleDoubleRafReveal(() => setFrameRevealed(true));
      }
      return;
    }
    const resize = readGoatVizResize(event.data);
    if (resize !== undefined) {
      setContentHeight(resize.height);
      if (!frameRevealed) {
        cancelRevealRef.current?.();
        cancelRevealRef.current = scheduleDoubleRafReveal(() => setFrameRevealed(true));
      }
      return;
    }
    const errMsg = readGoatVizError(event.data);
    if (errMsg !== undefined) {
      setRuntimeError({ kind: errMsg.kind, message: errMsg.message, line: errMsg.line });
      setErrorDismissed(false);
      return;
    }

    const frame = frameRef.current;
    const userActive =
      frame !== null &&
      document.activeElement === frame &&
      typeof navigator !== "undefined" &&
      navigator.userActivation?.isActive === true;
    if (!userActive) return;

    const linkMsg = readGoatVizOpenLink(event.data, {
      currentOrigin: currentHostOrigin() ?? null,
    });
    if (linkMsg !== undefined) {
      props.onOpenLink(linkMsg.href, { metaKey: linkMsg.metaKey, ctrlKey: linkMsg.ctrlKey });
      return;
    }
    const followUpMsg = readGoatVizFollowUp(event.data);
    if (followUpMsg !== undefined) {
      requestFollowUp({ prompt: followUpMsg.prompt, title: followUpMsg.title });
    }
  });

  // oxlint-disable-next-line goat/react-effect-budget -- Syncs live HTML fragment updates into fullscreen dialog MessagePort.
  useEffect(() => {
    if (portRef.current === null) return;
    flushPatch();
  }, [props.html, props.isFinal]);

  // oxlint-disable-next-line goat/react-effect-budget -- Syncs live theme updates into fullscreen dialog MessagePort.
  useEffect(() => {
    portRef.current?.postMessage(goatVizThemeMessage(theme, { fullscreen: true }));
  }, [theme]);

  // oxlint-disable-next-line goat/react-effect-budget -- Resets fullscreen iframe bridge counter and closes previous MessagePort on id/density change or unmount.
  useEffect(() => {
    mountedRef.current = true;
    loadCountRef.current = 0;
    seqRef.current = 0;
    chartRuntimeSentRef.current = false;
    chartRuntimeLoadingPortRef.current = null;
    setRuntimeError(null);
    setErrorDismissed(false);
    setContentHeight(undefined);
    setFrameRevealed(false);
    return () => {
      mountedRef.current = false;
      cancelRevealRef.current?.();
      cancelRevealRef.current = null;
      portRef.current?.close();
      portRef.current = null;
      chartRuntimeLoadingPortRef.current = null;
    };
  }, [props.id, compact]);

  const measureBox = (box: HTMLDivElement) => {
    setWidth(box.clientWidth);
    return observeResize(box, ([entry]) => {
      if (entry) setWidth(Math.round(entry.contentRect.width));
    });
  };

  const height = htmlRenderFrameHeight(props.htmlRender, width / zoom, contentHeight);

  const triggerFixVisual = () => {
    if (!runtimeError) return;
    const stripped = props.html.replace(EXTERNAL_CHART_SCRIPT_STRIP_RE, "");
    const clipped = truncateWidgetHtmlToBudget(stripped, WIDGET_STREAM_MAX_BYTES);
    props.onFixVisual?.({
      id: props.id,
      title: props.htmlRender.title,
      kind: runtimeError.kind,
      message: runtimeError.message,
      ...(runtimeError.line !== undefined ? { line: runtimeError.line } : {}),
      html: clipped.html,
    });
  };

  return (
    <Dialog open onOpenChange={(open) => !open && props.onClose()}>
      <DialogPopup
        variant="media"
        showCloseButton={false}
        bottomStickOnMobile={false}
        className="row-start-1"
        initialFocus={closeButtonRef}
      >
        <DialogTitle className="sr-only">{props.htmlRender.title}</DialogTitle>
        <div className="relative w-[92vw]">
          <Button
            ref={closeButtonRef}
            aria-label={t("previewSessions.close")}
            size="icon-xs"
            variant="media-close"
            className="absolute right-0 -top-10 z-20"
            onClick={props.onClose}
          >
            <XIcon aria-hidden="true" />
          </Button>
          <div className="max-h-[min(86vh,calc(100vh-160px))] overflow-y-auto overscroll-contain rounded-(--radius-menu) border border-[var(--goat2-overlay-border-dialog)] bg-[var(--goat2-overlay-dialog-surface)] p-4 shadow-[var(--goat2-overlay-shadow-dialog)]">
            <div ref={measureBox}>
              <div style={{ zoom, height }}>
                <iframe
                  key={`${props.id}:${compact ? "compact" : "default"}`}
                  ref={frameRef}
                  {...(shellUrl !== null ? { src: shellUrl } : { srcDoc: shellHtml ?? undefined })}
                  title={props.htmlRender.title}
                  // Strictly opaque origin: never grant allow-same-origin.
                  sandbox="allow-scripts allow-forms"
                  allow={ARTIFACT_IFRAME_PERMISSIONS_POLICY}
                  referrerPolicy="no-referrer"
                  scrolling="no"
                  className={
                    frameRevealed
                      ? "block size-full border-0 bg-transparent opacity-100 transition-opacity duration-150"
                      : "block size-full border-0 bg-transparent opacity-0"
                  }
                  style={{ colorScheme: theme.appearance }}
                  onLoad={() => {
                    const frame = frameRef.current;
                    if (!frame || typeof MessageChannel === "undefined") return;
                    if (loadCountRef.current >= 1) {
                      portRef.current?.close();
                      portRef.current = null;
                      setRuntimeError({
                        kind: "runtime",
                        message: t("chat.visualNavigationBlocked"),
                      });
                      setErrorDismissed(false);
                      return;
                    }
                    loadCountRef.current = 1;
                    chartRuntimeSentRef.current = false;
                    chartRuntimeLoadingPortRef.current = null;
                    portRef.current?.close();
                    const channel = new MessageChannel();
                    channel.port1.addEventListener("message", onPortMessage);
                    channel.port1.start();
                    portRef.current = channel.port1;
                    try {
                      frame.contentWindow?.postMessage({ type: GOAT_VIZ_HANDSHAKE_TYPE }, "*", [
                        channel.port2,
                      ]);
                    } catch {
                      frame.contentWindow?.postMessage({ type: GOAT_VIZ_HANDSHAKE_TYPE }, "*");
                    }
                    channel.port1.postMessage(goatVizThemeMessage(theme, { fullscreen: true }));
                    flushPatch();
                  }}
                />
              </div>
            </div>
            {runtimeError !== null && !errorDismissed ? (
              <div
                role="alert"
                data-visual-error-banner="true"
                className="mt-2 flex items-center justify-between gap-2 rounded-lg border border-[var(--goat2-overlay-divider)] bg-[var(--surface-code-well)] px-2.5 py-1.5 text-xs text-foreground"
              >
                <div className="flex min-w-0 items-center gap-1.5">
                  <TriangleAlertIcon aria-hidden="true" className="size-3.5 shrink-0 text-[var(--goat2-danger-text)]" />
                  <span className="truncate text-muted-foreground">
                    {t("chat.visualError", { error: runtimeError.message })}
                  </span>
                </div>
                <div className="flex shrink-0 items-center gap-1">
                  {props.onFixVisual ? (
                    <Button type="button" size="xs" variant="outline" onClick={triggerFixVisual}>
                      <WrenchIcon aria-hidden="true" className="size-3" />
                      <span>{t("chat.visualFix")}</span>
                    </Button>
                  ) : null}
                  <Button
                    type="button"
                    size="icon-xs"
                    variant="ghost"
                    aria-label={t("chat.visualDismiss")}
                    onClick={() => setErrorDismissed(true)}
                  >
                    <XIcon aria-hidden="true" className="size-3" />
                  </Button>
                </div>
              </div>
            ) : null}
          </div>
          <div className="mt-2 flex min-w-0 items-center justify-center">
            <div className="inline-flex min-w-0 max-w-full items-center gap-3 rounded-lg border border-[var(--goat2-overlay-border)] bg-[var(--goat2-overlay-surface-solid)] px-3 py-1 text-xs text-popover-foreground shadow-[var(--goat2-overlay-shadow)]">
              <span className="truncate">{props.htmlRender.title}</span>
              <div className="flex shrink-0 items-center gap-1">
                <Button
                  aria-label={t("browser.preview.zoomOut")}
                  size="icon-sm"
                  variant="ghost"
                  disabled={zoom === 0.5}
                  onClick={() => setZoom((value) => value - 0.25)}
                >
                  <MinusIcon aria-hidden="true" />
                </Button>
                <Button
                  aria-label={t("browser.preview.resetZoom")}
                  size="sm"
                  variant="ghost"
                  className="tabular-nums"
                  onClick={() => setZoom(1)}
                >
                  {Math.round(zoom * 100)}%
                </Button>
                <Button
                  aria-label={t("browser.preview.zoomIn")}
                  size="icon-sm"
                  variant="ghost"
                  disabled={zoom === 2}
                  onClick={() => setZoom((value) => value + 0.25)}
                >
                  <PlusIcon aria-hidden="true" />
                </Button>
              </div>
            </div>
          </div>
        </div>
      </DialogPopup>
    </Dialog>
  );
}
