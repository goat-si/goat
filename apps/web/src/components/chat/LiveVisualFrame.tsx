import { useWindowFileDragActive } from "../../hooks/useWindowFileDragActive";
import { useLatestRef } from "../../lib/useLatest.ts";
import { useWebT } from "../../i18n/index.ts";
// Part 12 Visualize: 1-time opaque-origin streaming widget frame (shell loaded by URL) for Web / Desktop.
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
import { goatVizVisibilityMessage } from "~/lib/liveVisual/liveVisualShell";
import { stepLiveVisualHeight } from "@goat2/client/runtime/shared/htmlRender";
import {
  confirmLiveVisualExternalLink,
  confirmLiveVisualFollowUp,
  currentHostOrigin,
  reportLiveVisualOpenLinkFailure,
  resolveSafeLiveVisualLink,
  sanitizeConfirmTitleLabel,
} from "~/lib/liveVisual/liveVisualLinkGuard";
import { requestConfirmDialog } from "~/confirmDialog";
import {
  createLiveVisualShellState,
  dispatchLiveVisualPatch,
  releaseLiveVisualTimersAndPort,
  stripExternalChartScripts,
  type LiveVisualShellState,
} from "~/lib/liveVisual/liveVisualPatch";
import { memo, useEffect, useEffectEvent, useRef, useState } from "react";
import {
  isEnvironmentUrlUnreachableError,
  openEnvironmentUrlExternally,
} from "~/browser/openEnvironmentUrl";
import { useOpenLink } from "~/browser/useOpenLink";
import { useLiveVisualFollowUp } from "./liveVisualFollowUp";
import { useHtmlRenderTheme } from "~/hooks/useHtmlRenderTheme";
import { useOpenChangeRequestLink } from "~/forge/openPullRequestLink";
import { cn } from "~/lib/utils";
import { readLocalApi } from "~/localApi";
import { getSharedWidgetViewportLru } from "../../timeline/widgetViewportLru";
import { deferredOverlay } from "../../deferredDialog.ts";
import { SaveAsArtifactButton } from "./SaveAsArtifactButton";
import { SavedArtifactChip } from "./TurnArtifactCards";
import {
  LiveVisualDehydratedCard,
  LiveVisualErrorBanner,
  LiveVisualExpandButton,
  LiveVisualSkeleton,
} from "./LiveVisualChrome";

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

interface VisualRuntimeError {
  readonly kind: GoatVizErrorKind;
  readonly message: string;
  readonly line?: number | undefined;
}

/** "Save as artifact": the document builder loads on demand. Outside the component, where React Compiler accepts import(). */
async function loadLiveVisualArtifactHtml(html: string, title: string, theme: ReturnType<typeof useHtmlRenderTheme>): Promise<string> {
  const { buildLiveVisualArtifactHtml } = await import("./liveVisualArtifact");
  return buildLiveVisualArtifactHtml(html, title, theme);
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
  const shellKey = compact ? "1" : "0";
  const [shell, setShell] = useState<LiveVisualShellState | null>(null);
  if (shell === null || shell.key !== shellKey) {
    setShell(createLiveVisualShellState(initialTheme, compact));
  }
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
  const confirmingLinkRef = useRef(false);
  const confirmingFollowUpRef = useRef(false);
  const mountedRef = useRef(true);
  const latestPropsRef = useLatestRef({ id: props.id, html: props.html, isFinal: props.isFinal });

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
    stripExternalChartScripts(props.html),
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
      const safeHref = resolveSafeLiveVisualLink(href);
      if (safeHref === undefined || confirmingLinkRef.current) return;
      const requestVisualId = latestPropsRef.current.id;
      confirmingLinkRef.current = true;
      const localApi = readLocalApi();
      void confirmLiveVisualExternalLink(
        safeHref,
        t("browser.permissions.openExternal"),
        localApi ? (message, options) => localApi.dialogs.confirm(message, options) : undefined,
      )
        .then((confirmed) => {
          if (!confirmed || !mountedRef.current || latestPropsRef.current.id !== requestVisualId) {
            return;
          }
          const reportFailure = (cause: unknown) =>
            reportLiveVisualOpenLinkFailure(
              cause,
              t("chat.visualOpenFailed"),
              isEnvironmentUrlUnreachableError,
            );
          if (modifiers.metaKey || modifiers.ctrlKey) {
            void (
              props.threadRef
                ? openEnvironmentUrlExternally(props.threadRef.environmentId, safeHref)
                : readLocalApi()?.shell.openExternal(safeHref)
            )?.catch(reportFailure);
            return;
          }
          if (
            props.threadRef !== undefined &&
            openChangeRequestLink(
              { ...modifiers, preventDefault: () => undefined, stopPropagation: () => undefined },
              safeHref,
              undefined,
              props.threadRef.environmentId,
            )
          ) {
            return;
          }
          void openLink(safeHref, { event: modifiers }).catch(reportFailure);
        })
        .finally(() => {
          confirmingLinkRef.current = false;
        });
    },
  );

  const requestFollowUp = useEffectEvent((request: LiveVisualFollowUpRequest) => {
    const trimmedPrompt = request.prompt.trim();
    if (!onFollowUp || trimmedPrompt.length === 0 || confirmingFollowUpRef.current) return;
    const requestVisualId = latestPropsRef.current.id;
    confirmingFollowUpRef.current = true;
    const safeTitle = sanitizeConfirmTitleLabel(displayTitle) || t("chat.liveVisual");
    void confirmLiveVisualFollowUp(
      trimmedPrompt,
      t("mcpApp.confirmSendMessage", { server: safeTitle }),
      requestConfirmDialog,
    )
      .then((confirmed) => {
        if (!confirmed || !mountedRef.current || latestPropsRef.current.id !== requestVisualId) {
          return;
        }
        onFollowUp({ prompt: trimmedPrompt, title: request.title });
      })
      .finally(() => {
        confirmingFollowUpRef.current = false;
      });
  });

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
      typeof navigator !== "undefined" &&
      navigator.userActivation?.isActive === true;
    if (!userActive) return;

    const linkMsg = readGoatVizOpenLink(event.data, {
      currentOrigin: currentHostOrigin() ?? null,
    });
    if (linkMsg !== undefined) {
      openExternal(linkMsg.href, linkMsg);
      return;
    }
    const followUpMsg = readGoatVizFollowUp(event.data);
    if (followUpMsg !== undefined) {
      requestFollowUp({ prompt: followUpMsg.prompt, title: followUpMsg.title });
    }
  });

  const flushPatch = useEffectEvent(() => {
    const port = portRef.current;
    if (port === null) return;
    dispatchLiveVisualPatch({
      port,
      isCurrentPort: (candidate) => portRef.current === candidate,
      getLatest: () => latestPropsRef.current,
      getChartRuntimeSent: () => chartRuntimeSentRef.current,
      setChartRuntimeSent: (sent) => {
        chartRuntimeSentRef.current = sent;
      },
      getChartRuntimeLoadingPort: () => chartRuntimeLoadingPortRef.current,
      setChartRuntimeLoadingPort: (loadingPort) => {
        chartRuntimeLoadingPortRef.current = loadingPort;
      },
      nextSeq: () => {
        patchSeqRef.current += 1;
        return patchSeqRef.current;
      },
      markPatchedNow: () => {
        lastPatchAtRef.current = Date.now();
      },
    });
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
    releaseLiveVisualTimersAndPort({ pendingPatchTimerRef, heightDebounceTimerRef, portRef });
    chartRuntimeSentRef.current = false;
    chartRuntimeLoadingPortRef.current = null;
    loadCountRef.current = 0;
  }, [isActive]);

  // oxlint-disable-next-line goat/react-effect-budget -- Releases MessagePort and timers when LiveVisualFrame unmounts.
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      releaseLiveVisualTimersAndPort({ pendingPatchTimerRef, heightDebounceTimerRef, portRef });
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
      releaseLiveVisualTimersAndPort({ pendingPatchTimerRef, heightDebounceTimerRef, portRef });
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
                  load={() => loadLiveVisualArtifactHtml(props.html, displayTitle, theme)}
                />
              ) : null}
              <LiveVisualExpandButton onExpand={() => setExpanded(true)} />
            </div>
          </header>
          <div
            className="relative w-full overflow-hidden rounded-[var(--radius)]"
            style={{ height }}
          >
            {!ready ? <LiveVisualSkeleton displayTitle={displayTitle} /> : null}
            <iframe
              key={`${props.id}:${compact ? "compact" : "default"}`}
              ref={frameRef}
              src={shell?.url}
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
        <LiveVisualDehydratedCard
          displayTitle={displayTitle}
          height={height}
          onRestore={() => lru.touch(props.id)}
        />
      )}

      {bounded.truncated ? (
        <div className="mt-1 text-xs text-muted-foreground">
          {t("chat.visualTruncated")}
        </div>
      ) : null}

      {runtimeError !== null && !errorDismissed ? (
        <LiveVisualErrorBanner
          message={runtimeError.message}
          onFixVisual={triggerFixVisual}
          onDismiss={() => setErrorDismissed(true)}
        />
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
