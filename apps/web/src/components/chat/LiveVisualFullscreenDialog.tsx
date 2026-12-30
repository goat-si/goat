import { useLatestRef } from "../../lib/useLatest.ts";
import { useEffect, useEffectEvent, useRef, useState } from "react";
import { VisualDialogLayout } from "~/VisualDialogLayout";
import { dispatchLiveVisualPatch, stripExternalChartScripts } from "~/lib/liveVisual/liveVisualPatch";
import { ARTIFACT_IFRAME_PERMISSIONS_POLICY, scheduleDoubleRafReveal } from "@goat2/client";
import {
  GOAT_VIZ_HANDSHAKE_TYPE,
  WIDGET_STREAM_MAX_BYTES,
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
import { TriangleAlertIcon, WrenchIcon, XIcon } from "~/components/solar";
import { Button } from "~/components/ui/button";
import { useHtmlRenderTheme } from "~/hooks/useHtmlRenderTheme";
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

function dialogShell(theme: ReturnType<typeof useHtmlRenderTheme>, compact: boolean) {
  const source = canLoadLiveVisualShellRoute()
    ? { src: buildLiveVisualShellUrl(theme, { compact }) }
    : { srcDoc: buildLiveVisualShellHtml(theme, { compact }) };
  return { compact, source };
}

export function LiveVisualFullscreenDialog(props: LiveVisualFullscreenDialogProps) {
  const t = useWebT();
  const theme = useHtmlRenderTheme();
  const compact = props.compact === true;
  const [contentHeight, setContentHeight] = useState<number>();
  const [frameRevealed, setFrameRevealed] = useState(false);
  const [runtimeError, setRuntimeError] = useState<DialogVisualError | null>(null);
  const [errorDismissed, setErrorDismissed] = useState(false);
  const cancelRevealRef = useRef<(() => void) | null>(null);

  const [initialTheme] = useState(theme);
  const [shell, setShell] = useState(() => dialogShell(initialTheme, compact));
  if (shell.compact !== compact) setShell(dialogShell(initialTheme, compact));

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
    dispatchLiveVisualPatch({
      port,
      isCurrentPort: (candidate) => portRef.current === candidate,
      getLatest: () => latestPropsRef.current,
      getChartRuntimeSent: () => chartRuntimeSentRef.current,
      setChartRuntimeSent: (sent) => { chartRuntimeSentRef.current = sent; },
      getChartRuntimeLoadingPort: () => chartRuntimeLoadingPortRef.current,
      setChartRuntimeLoadingPort: (loading) => { chartRuntimeLoadingPortRef.current = loading; },
      nextSeq: () => ++seqRef.current,
    });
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
    const resize = readGoatVizResize(event.data);
    if (readyMsg || resize) {
      if (readyMsg && readyMsg.height > 0) setContentHeight(Math.ceil(readyMsg.height));
      else if (resize) setContentHeight(resize.height);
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

  const triggerFixVisual = () => {
    if (!runtimeError) return;
    const stripped = stripExternalChartScripts(props.html);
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
    <VisualDialogLayout
      htmlRender={props.htmlRender}
      dialogTitle={props.htmlRender.title}
      contentHeight={contentHeight}
      onClose={props.onClose}
      banner={runtimeError !== null && !errorDismissed ? (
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
    >
      <iframe
        key={`${props.id}:${compact ? "compact" : "default"}`}
        ref={frameRef}
        {...shell.source}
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
    </VisualDialogLayout>
  );
}
