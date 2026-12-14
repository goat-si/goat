import { useLatestRef } from "../../lib/useLatest.ts";
import { useWebT } from "../../i18n/index.ts";
// Part 12 Visualize: 1-time opaque-origin srcdoc streaming widget frame for Web / Desktop.
// Streams incremental HTML fragments over a prototype-hardened MessageChannel at 120ms throttle,
// reveals on goat/ready (>=32px), grows monotonically in 72px steps (250ms debounce) with final
// exact snap on isFinal, enforces MAX_ACTIVE_WEB_WIDGETS=4 via widgetViewportLru, passes file drags
// through via pointerEvents="none", and isolates runtime errors behind a 1-click "Fix visual" bar.
import type { ScopedThreadRef } from "@goat2/contracts";
import { ARTIFACT_IFRAME_PERMISSIONS_POLICY } from "@goat2/client";
import {
  GOAT_VIZ_HANDSHAKE_TYPE,
  HTML_RENDER_DEFAULT_HEIGHT,
  HTML_RENDER_WIDE_WIDTH,
  LIVE_VISUAL_HEIGHT_DEBOUNCE_MS,
  LIVE_VISUAL_PATCH_THROTTLE_MS,
  LIVE_VISUAL_READY_MIN_HEIGHT_PX,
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
  type WidgetDisplayMode,
} from "@goat2/client/html-render";
import {
  buildLiveVisualShellHtml,
  buildLiveVisualShellUrl,
  canLoadLiveVisualShellRoute,
  goatVizVisibilityMessage,
  stepLiveVisualHeight,
} from "./liveVisualShell";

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
import {
  MaximizeIcon as Maximize2Icon,
  TriangleAlertIcon,
  WrenchIcon,
  XIcon,
} from "~/components/solar";
import { memo, useEffect, useEffectEvent, useRef, useState, useSyncExternalStore } from "react";
import {
  isEnvironmentUrlUnreachableError,
  openEnvironmentUrlExternally,
} from "~/browser/openEnvironmentUrl";
import { useOpenLink } from "~/browser/useOpenLink";
import { useLiveVisualFollowUp } from "./liveVisualFollowUp";
import { useHtmlRenderTheme } from "~/hooks/useHtmlRenderTheme";
import { useOpenChangeRequestLink } from "~/lib/openPullRequestLink";
import { cn } from "~/lib/utils";
import { readLocalApi } from "~/localApi";
import { getSharedWidgetViewportLru } from "../../timeline/widgetViewportLru";
import { Button } from "~/components/ui/button";
import { toastManager } from "~/components/ui/toast";
import { Tooltip, TooltipPopup, TooltipTrigger } from "~/components/ui/tooltip";
import { deferredOverlay } from "../../lib/deferredOverlay.tsx";
import { SaveAsArtifactButton } from "./SaveAsArtifactButton";
import { SavedArtifactChip } from "./TurnArtifactCards";
import { buildLiveVisualArtifactHtml } from "./liveVisualArtifact";

const LiveVisualFullscreenDialog = deferredOverlay(
  () => import("./LiveVisualFullscreenDialog").then((m) => m.LiveVisualFullscreenDialog),
  (props) => props.onClose(),
);

export interface LiveVisualFixRequest {
  readonly id: string;
  readonly title: string;
  readonly kind: GoatVizErrorKind;
  readonly message: string;
  readonly line?: number | undefined;
  readonly html: string;
}

export interface LiveVisualFollowUpRequest {
  readonly prompt: string;
  readonly title?: string | undefined;
}

export interface LiveVisualFrameProps {
  readonly id: string;
  readonly html: string;
  readonly isFinal: boolean;
  readonly mode?: WidgetDisplayMode | undefined;
  readonly compact?: boolean | undefined;
  readonly title?: string | undefined;
  readonly threadRef?: ScopedThreadRef | undefined;
  readonly onFixVisual?: ((request: LiveVisualFixRequest) => void) | undefined;
  readonly onFollowUp?: ((request: LiveVisualFollowUpRequest) => void) | undefined;
  readonly onFullscreenChange?: ((fullscreen: boolean) => void) | undefined;
}

// Shared window file-drag tracker: disables iframe pointer-events while a file
// is dragged across the window so dropping attachments onto the chat composer is never intercepted.
let fileDragDepth = 0;
let fileDragActive = false;
let fileDragBound = false;
const fileDragListeners = new Set<() => void>();

function setFileDragActive(next: boolean): void {
  if (fileDragActive === next) return;
  fileDragActive = next;
  for (const listener of fileDragListeners) listener();
}

function onWindowDragEnter(): void {
  fileDragDepth += 1;
  setFileDragActive(true);
}

function onWindowDragLeave(): void {
  fileDragDepth = Math.max(0, fileDragDepth - 1);
  if (fileDragDepth === 0) setFileDragActive(false);
}

function onWindowDragEndOrDrop(): void {
  fileDragDepth = 0;
  setFileDragActive(false);
}

function subscribeFileDrag(listener: () => void): () => void {
  fileDragListeners.add(listener);
  if (!fileDragBound && typeof window !== "undefined") {
    window.addEventListener("dragenter", onWindowDragEnter, true);
    window.addEventListener("dragleave", onWindowDragLeave, true);
    window.addEventListener("drop", onWindowDragEndOrDrop, true);
    window.addEventListener("dragend", onWindowDragEndOrDrop, true);
    fileDragBound = true;
  }
  return () => {
    fileDragListeners.delete(listener);
    if (fileDragListeners.size === 0 && fileDragBound && typeof window !== "undefined") {
      window.removeEventListener("dragenter", onWindowDragEnter, true);
      window.removeEventListener("dragleave", onWindowDragLeave, true);
      window.removeEventListener("drop", onWindowDragEndOrDrop, true);
      window.removeEventListener("dragend", onWindowDragEndOrDrop, true);
      fileDragBound = false;
      fileDragDepth = 0;
      fileDragActive = false;
    }
  };
}

export function useWindowFileDragActive(): boolean {
  return useSyncExternalStore(
    subscribeFileDrag,
    () => fileDragActive,
    () => false,
  );
}

interface VisualRuntimeError {
  readonly kind: GoatVizErrorKind;
  readonly message: string;
  readonly line?: number | undefined;
}

export const LiveVisualFrame = memo(function LiveVisualFrame(props: LiveVisualFrameProps) {
  const t = useWebT();
  const onFollowUp = useLiveVisualFollowUp(props.onFollowUp);
  const mode: WidgetDisplayMode = props.mode === "wide" ? "wide" : "inline";
  const compact = props.compact === true;
  const displayTitle = props.title?.trim() || t("chat.liveVisual");
  const theme = useHtmlRenderTheme();
  const isDraggingFiles = useWindowFileDragActive();

  // 1-time opaque-origin shell per density: MUST NEVER change across streaming chunks.
  // Uses `/live-visual-shell.html` over HTTP/custom-scheme so Chromium/Electron gives the sandboxed
  // iframe its own zero-egress CSP instead of inheriting the parent's `script-src 'self'`.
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
  const [containerEl, setContainerEl] = useState<HTMLDivElement | null>(null);
  const frameRef = useRef<HTMLIFrameElement>(null);
  const portRef = useRef<MessagePort | null>(null);
  const loadCountRef = useRef(0);
  const patchSeqRef = useRef(0);
  const lastPatchAtRef = useRef(0);
  const chartRuntimeSentRef = useRef(false);
  const chartRuntimeLoadingPortRef = useRef<MessagePort | null>(null);
  const inViewportRef = useRef(true);
  const pendingPatchTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const heightDebounceTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const latestPropsRef = useLatestRef({ html: props.html, isFinal: props.isFinal });

  const lru = getSharedWidgetViewportLru();
  const cachedHeight = lru.getCachedHeight(props.id);
  const [isActive, setIsActive] = useState<boolean>(() => !props.isFinal || lru.isActive(props.id));
  const [ready, setReady] = useState<boolean>(() => cachedHeight !== undefined);
  const [height, setHeight] = useState<number>(() => cachedHeight ?? HTML_RENDER_DEFAULT_HEIGHT);
  const heightRef = useLatestRef(height);
  const [runtimeError, setRuntimeError] = useState<VisualRuntimeError | null>(null);
  const [errorDismissed, setErrorDismissed] = useState(false);
  const [expanded, setExpanded] = useState(false);
  const [lastId, setLastId] = useState(props.id);
  if (lastId !== props.id) {
    setLastId(props.id);
    const nextHeight = cachedHeight ?? HTML_RENDER_DEFAULT_HEIGHT;
    setHeight(nextHeight);
    setReady(cachedHeight !== undefined);
    setRuntimeError(null);
    setErrorDismissed(false);
    setExpanded(false);
  }

  const bounded = truncateWidgetHtmlToBudget(
    props.html.replace(EXTERNAL_CHART_SCRIPT_STRIP_RE, ""),
    WIDGET_STREAM_MAX_BYTES,
  );

  const postVisibility = useEffectEvent((inViewport: boolean) => {
    inViewportRef.current = inViewport;
    const visible =
      inViewport && (typeof document === "undefined" || document.visibilityState !== "hidden");
    portRef.current?.postMessage(goatVizVisibilityMessage(visible));
  });

  // Register with shared Viewport LRU (MAX_ACTIVE_WEB_WIDGETS = 4). Streaming widgets stay pinned.
  // Wait for `containerEl` when IntersectionObserver is present so we never register a transient
  // null-element slot that immediately unregisters and desyncs `isActive` on mount.
  // oxlint-disable-next-line goat/react-effect-budget -- Subscribes DOM node to shared IntersectionObserver LRU pool and visibility pause/resume.
  useEffect(() => {
    if (containerEl === null && typeof IntersectionObserver !== "undefined") {
      return;
    }
    const unsubscribe = lru.register({
      id: props.id,
      element: containerEl,
      pinned: !props.isFinal,
      onActiveChange: (nextActive) => {
        setIsActive(nextActive);
      },
      onInViewportChange: (nextInViewport) => {
        postVisibility(nextInViewport);
      },
    });
    setIsActive(lru.isActive(props.id));
    const onDocVisibility = () => {
      postVisibility(inViewportRef.current);
    };
    if (typeof document !== "undefined") {
      document.addEventListener("visibilitychange", onDocVisibility);
    }
    return () => {
      if (typeof document !== "undefined") {
        document.removeEventListener("visibilitychange", onDocVisibility);
      }
      unsubscribe();
    };
  }, [lru, props.id, containerEl]);

  // oxlint-disable-next-line goat/react-effect-budget -- Syncs streaming pin priority with shared Viewport LRU.
  useEffect(() => {
    lru.setPinned(props.id, !props.isFinal);
  }, [lru, props.id, props.isFinal]);

  const commitHeight = useEffectEvent((nextHeight: number) => {
    heightRef.current = nextHeight;
    setHeight(nextHeight);
    lru.setCachedHeight(props.id, nextHeight);
  });

  const scheduleHeightUpdate = useEffectEvent((reportedHeight: number, finalSnap: boolean) => {
    const isFinalNow = finalSnap || latestPropsRef.current.isFinal;
    const next = stepLiveVisualHeight(heightRef.current, reportedHeight, isFinalNow);
    if (isFinalNow) {
      if (heightDebounceTimerRef.current !== null) {
        clearTimeout(heightDebounceTimerRef.current);
        heightDebounceTimerRef.current = null;
      }
      if (next !== heightRef.current) commitHeight(next);
      return;
    }
    if (next <= heightRef.current) return;
    if (heightDebounceTimerRef.current !== null) {
      clearTimeout(heightDebounceTimerRef.current);
    }
    heightDebounceTimerRef.current = setTimeout(() => {
      heightDebounceTimerRef.current = null;
      commitHeight(next);
    }, LIVE_VISUAL_HEIGHT_DEBOUNCE_MS);
  });

  const openChangeRequestLink = useOpenChangeRequestLink(props.threadRef);
  const openLink = useOpenLink(props.threadRef);
  const openExternal = useEffectEvent(
    (href: string, modifiers: { metaKey: boolean; ctrlKey: boolean }) => {
      const reportFailure = (cause: unknown) => {
        if (isEnvironmentUrlUnreachableError(cause)) {
          toastManager.add({
            type: "error",
            title: t("chat.visualOpenFailed"),
            description: cause.message,
          });
        } else {
          console.error(cause);
        }
      };
      if (modifiers.metaKey || modifiers.ctrlKey) {
        void (
          props.threadRef
            ? openEnvironmentUrlExternally(props.threadRef.environmentId, href)
            : readLocalApi()?.shell.openExternal(href)
        )?.catch(reportFailure);
        return;
      }
      if (
        props.threadRef !== undefined &&
        openChangeRequestLink(
          { ...modifiers, preventDefault: () => undefined, stopPropagation: () => undefined },
          href,
          undefined,
          props.threadRef.environmentId,
        )
      ) {
        return;
      }
      void openLink(href, { event: modifiers }).catch(reportFailure);
    },
  );

  const handlePortMessage = useEffectEvent((event: MessageEvent) => {
    const readyMsg = readGoatVizReady(event.data);
    if (readyMsg !== undefined) {
      setReady(true);
      const initialH = Math.max(LIVE_VISUAL_READY_MIN_HEIGHT_PX, Math.ceil(readyMsg.height));
      if (initialH > heightRef.current || heightRef.current === HTML_RENDER_DEFAULT_HEIGHT) {
        scheduleHeightUpdate(initialH, latestPropsRef.current.isFinal);
      }
      return;
    }
    const resizeMsg = readGoatVizResize(event.data);
    if (resizeMsg !== undefined) {
      setReady(true);
      scheduleHeightUpdate(resizeMsg.height, resizeMsg.isFinal);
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
      navigator.userActivation?.isActive !== false;
    if (!userActive) return;

    const linkMsg = readGoatVizOpenLink(event.data);
    if (linkMsg !== undefined) {
      openExternal(linkMsg.href, linkMsg);
      return;
    }
    const followUpMsg = readGoatVizFollowUp(event.data);
    if (followUpMsg !== undefined) {
      onFollowUp?.({ prompt: followUpMsg.prompt, title: followUpMsg.title });
    }
  });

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
          patchSeqRef.current += 1;
          lastPatchAtRef.current = Date.now();
          port.postMessage(
            goatVizPatchMessage(currentClipped.html, current.isFinal, patchSeqRef.current, runtimeJs),
          );
        },
        () => {
          if (portRef.current !== port) return;
          chartRuntimeLoadingPortRef.current = null;
          const current = latestPropsRef.current;
          const currentStripped = current.html.replace(EXTERNAL_CHART_SCRIPT_STRIP_RE, "");
          const currentClipped = truncateWidgetHtmlToBudget(currentStripped, WIDGET_STREAM_MAX_BYTES);
          patchSeqRef.current += 1;
          lastPatchAtRef.current = Date.now();
          port.postMessage(
            goatVizPatchMessage(currentClipped.html, current.isFinal, patchSeqRef.current),
          );
        },
      );
      return;
    }
    patchSeqRef.current += 1;
    lastPatchAtRef.current = Date.now();
    port.postMessage(goatVizPatchMessage(clipped.html, latest.isFinal, patchSeqRef.current));
  });

  // Throttled 120ms goat/patch delivery during streaming; immediate flush on isFinal.
  // oxlint-disable-next-line goat/react-effect-budget -- Throttles MessageChannel goat/patch updates to 100-150ms.
  useEffect(() => {
    if (!isActive || portRef.current === null) return;
    if (props.isFinal) {
      if (pendingPatchTimerRef.current !== null) {
        clearTimeout(pendingPatchTimerRef.current);
        pendingPatchTimerRef.current = null;
      }
      flushPatch();
      return;
    }
    const elapsed = Date.now() - lastPatchAtRef.current;
    if (elapsed >= LIVE_VISUAL_PATCH_THROTTLE_MS) {
      if (pendingPatchTimerRef.current !== null) {
        clearTimeout(pendingPatchTimerRef.current);
        pendingPatchTimerRef.current = null;
      }
      flushPatch();
      return;
    }
    if (pendingPatchTimerRef.current === null) {
      pendingPatchTimerRef.current = setTimeout(() => {
        pendingPatchTimerRef.current = null;
        flushPatch();
      }, LIVE_VISUAL_PATCH_THROTTLE_MS - elapsed);
    }
  }, [isActive, props.html, props.isFinal]);

  // Live theme sync over MessageChannel whenever appearance, palette, high-contrast, or motion changes.
  // oxlint-disable-next-line goat/react-effect-budget -- Pushes live goat/theme updates into active iframe port.
  useEffect(() => {
    if (!isActive || portRef.current === null) return;
    portRef.current.postMessage(goatVizThemeMessage(theme));
  }, [isActive, theme]);

  // Clean up MessagePort and timers on dehydration or unmount.
  // oxlint-disable-next-line goat/react-effect-budget -- Releases MessagePort and debounce timers on dehydration/unmount.
  useEffect(() => {
    if (isActive) return;
    if (pendingPatchTimerRef.current !== null) {
      clearTimeout(pendingPatchTimerRef.current);
      pendingPatchTimerRef.current = null;
    }
    if (heightDebounceTimerRef.current !== null) {
      clearTimeout(heightDebounceTimerRef.current);
      heightDebounceTimerRef.current = null;
    }
    if (portRef.current !== null) {
      portRef.current.close();
      portRef.current = null;
    }
    chartRuntimeSentRef.current = false;
    chartRuntimeLoadingPortRef.current = null;
    loadCountRef.current = 0;
  }, [isActive]);

  // oxlint-disable-next-line goat/react-effect-budget -- Releases MessagePort and timers when LiveVisualFrame unmounts.
  useEffect(() => {
    return () => {
      if (pendingPatchTimerRef.current !== null) clearTimeout(pendingPatchTimerRef.current);
      if (heightDebounceTimerRef.current !== null) clearTimeout(heightDebounceTimerRef.current);
      portRef.current?.close();
      portRef.current = null;
    };
  }, []);

  const { onFullscreenChange } = props;
  // oxlint-disable-next-line goat/react-effect-budget -- Notifies virtualized timeline when fullscreen dialog opens/closes.
  useEffect(() => {
    if (!expanded) return;
    onFullscreenChange?.(true);
    return () => onFullscreenChange?.(false);
  }, [expanded, onFullscreenChange]);

  const handleFrameLoad = () => {
    const frame = frameRef.current;
    if (!frame || typeof MessageChannel === "undefined") return;
    // Security (#81 Item 3): revoke MessagePort on any 2nd+ load event (self-navigation attempt).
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
    const port1 = channel.port1;
    port1.addEventListener("message", handlePortMessage);
    port1.start();
    portRef.current = port1;
    try {
      frame.contentWindow?.postMessage({ type: GOAT_VIZ_HANDSHAKE_TYPE }, "*", [channel.port2]);
    } catch {
      // Fallback in jsdom environments where transferable MessagePort is stubbed.
      frame.contentWindow?.postMessage({ type: GOAT_VIZ_HANDSHAKE_TYPE }, "*");
    }
    port1.postMessage(goatVizThemeMessage(theme));
    postVisibility(inViewportRef.current);
    flushPatch();
  };

  // Reset iframe bridge counter cleanly whenever visual id or shell density switches.
  // oxlint-disable-next-line goat/react-effect-budget -- Releases previous MessagePort and timers when iframe key remounts on id or density change.
  useEffect(() => {
    loadCountRef.current = 0;
    patchSeqRef.current = 0;
    lastPatchAtRef.current = 0;
    chartRuntimeSentRef.current = false;
    chartRuntimeLoadingPortRef.current = null;
    return () => {
      if (pendingPatchTimerRef.current !== null) {
        clearTimeout(pendingPatchTimerRef.current);
        pendingPatchTimerRef.current = null;
      }
      if (heightDebounceTimerRef.current !== null) {
        clearTimeout(heightDebounceTimerRef.current);
        heightDebounceTimerRef.current = null;
      }
      portRef.current?.close();
      portRef.current = null;
      chartRuntimeLoadingPortRef.current = null;
    };
  }, [props.id, compact]);

  const dispatchFixVisual = (payload: LiveVisualFixRequest) => {
    if (props.onFixVisual) {
      props.onFixVisual(payload);
      return;
    }
    containerEl?.dispatchEvent(
      new CustomEvent("goat:fix-visual", { bubbles: true, detail: payload }),
    );
  };

  const triggerFixVisual = () => {
    if (!runtimeError) return;
    dispatchFixVisual({
      id: props.id,
      title: displayTitle,
      kind: runtimeError.kind,
      message: runtimeError.message,
      ...(runtimeError.line !== undefined ? { line: runtimeError.line } : {}),
      html: bounded.html,
    });
  };

  const containerStyle =
    mode === "wide"
      ? { contain: "layout style paint" as const, maxWidth: `${HTML_RENDER_WIDE_WIDTH}px` }
      : { contain: "layout style paint" as const };

  const explicitTitle = props.title?.trim() ?? "";

  return (
    <div
      ref={setContainerEl}
      data-live-visual="true"
      data-visual-id={props.id}
      data-visual-mode={mode}
      data-visual-density={compact ? "compact" : "default"}
      data-visual-active={isActive ? "true" : "false"}
      className={cn("group/live-visual relative my-2 w-full min-w-0")}
      style={containerStyle}
    >
      {isActive ? (
        <>
          <header
            data-visual-toolbar="true"
            className="mb-1 flex min-h-6 items-center justify-between gap-2"
          >
            <span className="min-w-0 truncate text-xs font-medium text-muted-foreground">
              {explicitTitle}
            </span>
            <div className="flex shrink-0 items-center gap-1 opacity-70 transition-opacity duration-90 hover:opacity-100 focus-within:opacity-100 group-hover/live-visual:opacity-100 pointer-coarse:opacity-100">
              {props.isFinal ? (
                <SaveAsArtifactButton
                  threadRef={props.threadRef}
                  sourceKey={props.id}
                  title={displayTitle}
                  load={() => buildLiveVisualArtifactHtml(props.html, displayTitle, theme)}
                />
              ) : null}
              <Tooltip>
                <TooltipTrigger
                  render={
                    <Button
                      type="button"
                      aria-label={t("chat.visualFullScreen")}
                      size="icon-xs"
                      variant="ghost"
                      className="text-muted-foreground hover:text-foreground"
                      onClick={() => setExpanded(true)}
                    />
                  }
                >
                  <Maximize2Icon className="size-3.5" />
                </TooltipTrigger>
                <TooltipPopup side="left">{t("chat.visualFullScreen")}</TooltipPopup>
              </Tooltip>
            </div>
          </header>
          <div
            className="relative w-full overflow-hidden rounded-[var(--radius)]"
            style={{ height }}
          >
            {!ready ? (
              <div
                data-visual-skeleton="true"
                className="absolute inset-0 flex items-center justify-center rounded-[var(--radius)] border border-border bg-muted/40 text-xs text-muted-foreground"
              >
                {t("chat.visualRenderingTitle", { title: displayTitle })}
              </div>
            ) : null}
            <iframe
              key={`${props.id}:${compact ? "compact" : "default"}`}
              ref={frameRef}
              {...(shellUrl !== null ? { src: shellUrl } : { srcDoc: shellHtml ?? undefined })}
              title={displayTitle}
              // Opaque-origin sandbox: strictly NO allow-same-origin.
              sandbox="allow-scripts allow-forms"
              allow={ARTIFACT_IFRAME_PERMISSIONS_POLICY}
              referrerPolicy="no-referrer"
              scrolling="no"
              onLoad={handleFrameLoad}
              className={cn(
                "block size-full border-0 bg-transparent",
                ready ? "opacity-100" : "opacity-0",
              )}
              style={{
                colorScheme: theme.appearance,
                pointerEvents: isDraggingFiles ? "none" : "auto",
              }}
            />
          </div>
        </>
      ) : (
        <button
          type="button"
          data-visual-dehydrated="true"
          onClick={() => lru.touch(props.id)}
          className="flex w-full flex-col items-center justify-center gap-1 rounded-[var(--radius)] border border-border bg-muted/30 px-4 text-center text-xs text-muted-foreground hover:bg-muted/50"
          style={{ height }}
        >
          <span className="font-medium text-foreground">{displayTitle}</span>
          <span>{t("chat.visualRestore")}</span>
        </button>
      )}

      {bounded.truncated ? (
        <div className="mt-1 text-[11px] text-muted-foreground">
          {t("chat.visualTruncated")}
        </div>
      ) : null}

      {runtimeError !== null && !errorDismissed ? (
        <div
          role="status"
          data-visual-error-banner="true"
          className="mt-1.5 flex items-center justify-between gap-2 rounded-[var(--radius)] border border-border bg-card px-2.5 py-1.5 text-xs text-foreground"
        >
          <div className="flex min-w-0 items-center gap-1.5">
            <TriangleAlertIcon className="size-3.5 shrink-0 text-destructive" />
            <span className="truncate text-muted-foreground">
              {t("chat.visualError", { error: runtimeError.message })}
            </span>
          </div>
          <div className="flex shrink-0 items-center gap-1">
            <Button type="button" size="xs" variant="outline" onClick={triggerFixVisual}>
              <WrenchIcon className="size-3" />
              <span>{t("chat.visualFix")}</span>
            </Button>
            <Button
              type="button"
              size="icon-xs"
              variant="ghost"
              aria-label={t("chat.visualDismiss")}
              onClick={() => setErrorDismissed(true)}
            >
              <XIcon className="size-3" />
            </Button>
          </div>
        </div>
      ) : null}

      {expanded ? (
        <LiveVisualFullscreenDialog
          id={props.id}
          html={props.html}
          isFinal={props.isFinal}
          mode={mode}
          compact={compact}
          htmlRender={{ attachmentId: props.id, title: displayTitle, height, mode }}
          onOpenLink={openExternal}
          onFixVisual={dispatchFixVisual}
          onFollowUp={onFollowUp}
          onClose={() => setExpanded(false)}
        />
      ) : null}
      {props.isFinal ? <SavedArtifactChip threadId={props.threadRef ? String(props.threadRef.threadId) : null} sourceKey={props.id} /> : null}
    </div>
  );
});
