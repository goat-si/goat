import type { ScopedThreadRef } from "@goat2/contracts";
import { ARTIFACT_IFRAME_PERMISSIONS_POLICY, scheduleDoubleRafReveal } from "@goat2/client";
import {
  GOAT_VIZ_HANDSHAKE_TYPE,
  goatVizPatchMessage,
  goatVizThemeMessage,
  readGoatVizResize,
  type HtmlRenderReference,
  type WidgetDisplayMode,
} from "@goat2/client/html-render";
import { HTML_RENDER_COLUMN_WIDTH } from "@goat2/contracts/agentSurface/html";
import { htmlRenderFrameHeight } from "@goat2/client/runtime/shared/htmlRender";
import {
  buildLiveVisualShellUrl,
  canLoadLiveVisualShellRoute,
} from "~/lib/liveVisual/liveVisualShell";
import { buildLiveVisualShellHtml } from "~/lib/liveVisual/liveVisualShellDocument";
import { MinusIcon, PlusIcon, XIcon } from "~/components/solar";
import { useEffect, useEffectEvent, useRef, useState } from "react";
import { useHtmlRenderTheme } from "~/hooks/useHtmlRenderTheme";
import { observeResize } from "~/lib/observeResize";

import { HtmlRenderDocument } from "../files/BrowserDocumentFrame";
import { SaveAsArtifactButton } from "./SaveAsArtifactButton";
import { buildLiveVisualArtifactHtml } from "./liveVisualArtifact";
import { useWebT } from "~/timeline/webI18n";

/** GOAT 2 (Artifacts P1-D): the page's own HTML for "Save as artifact" (a minted asset URL or a data: URL). */
async function fetchHtmlRenderPage(src: string | undefined): Promise<string> {
  if (!src) throw new Error("The page is not available.");
  const response = await fetch(src, { credentials: "omit", cache: "no-store" });
  if (!response.ok) throw new Error("The page could not be read.");
  return response.text();
}
import { Button } from "../ui/button";
import { Dialog, DialogPopup, DialogTitle } from "../ui/dialog";

export interface HtmlRenderDialogLiveHtml {
  readonly html: string;
  readonly isFinal: boolean;
  readonly mode?: WidgetDisplayMode | undefined;
  readonly compact?: boolean | undefined;
}

function LiveDialogDocument(props: {
  readonly title: string;
  readonly liveHtml: HtmlRenderDialogLiveHtml;
  readonly onContentHeight: (height: number) => void;
}) {
  const theme = useHtmlRenderTheme();
  const [shellSource] = useState<{ readonly url: string | null; readonly html: string | null }>(() =>
    canLoadLiveVisualShellRoute()
      ? {
          url: buildLiveVisualShellUrl(theme, {
            compact: props.liveHtml.compact === true,
          }),
          html: null,
        }
      : {
          url: null,
          html: buildLiveVisualShellHtml(theme, {
            compact: props.liveHtml.compact === true,
          }),
        },
  );
  const frameRef = useRef<HTMLIFrameElement>(null);
  const portRef = useRef<MessagePort | null>(null);
  const loadCountRef = useRef(0);
  const seqRef = useRef(0);
  const cancelRevealRef = useRef<(() => void) | null>(null);
  const [revealed, setRevealed] = useState(false);

  const onPortMessage = useEffectEvent((event: MessageEvent) => {
    const resize = readGoatVizResize(event.data);
    if (resize !== undefined) {
      props.onContentHeight(resize.height);
      if (!revealed) {
        cancelRevealRef.current?.();
        cancelRevealRef.current = scheduleDoubleRafReveal(() => setRevealed(true));
      }
    }
  });

  // oxlint-disable-next-line goat/react-effect-budget -- Syncs live HTML fragment updates into fullscreen dialog port.
  useEffect(() => {
    const port = portRef.current;
    if (!port) return;
    seqRef.current += 1;
    port.postMessage(goatVizPatchMessage(props.liveHtml.html, props.liveHtml.isFinal, seqRef.current));
  }, [props.liveHtml.html, props.liveHtml.isFinal]);

  // oxlint-disable-next-line goat/react-effect-budget -- Syncs live theme updates into fullscreen dialog port.
  useEffect(() => {
    portRef.current?.postMessage(goatVizThemeMessage(theme, { fullscreen: true }));
  }, [theme]);

  // oxlint-disable-next-line goat/react-effect-budget -- Closes fullscreen MessagePort when dialog unmounts.
  useEffect(() => {
    return () => {
      cancelRevealRef.current?.();
      cancelRevealRef.current = null;
      portRef.current?.close();
      portRef.current = null;
    };
  }, []);

  return (
    <iframe
      ref={frameRef}
      {...(shellSource.url !== null ? { src: shellSource.url } : { srcDoc: shellSource.html ?? undefined })}
      title={props.title}
      // Strictly opaque origin: never grant allow-same-origin.
      sandbox="allow-scripts allow-forms"
      allow={ARTIFACT_IFRAME_PERMISSIONS_POLICY}
      referrerPolicy="no-referrer"
      scrolling="no"
      className={
        revealed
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
          return;
        }
        loadCountRef.current = 1;
        portRef.current?.close();
        const channel = new MessageChannel();
        channel.port1.addEventListener("message", onPortMessage);
        channel.port1.start();
        portRef.current = channel.port1;
        try {
          frame.contentWindow?.postMessage({ type: GOAT_VIZ_HANDSHAKE_TYPE }, "*", [channel.port2]);
        } catch {
          frame.contentWindow?.postMessage({ type: GOAT_VIZ_HANDSHAKE_TYPE }, "*");
        }
        channel.port1.postMessage(goatVizThemeMessage(theme, { fullscreen: true }));
        seqRef.current += 1;
        channel.port1.postMessage(
          goatVizPatchMessage(props.liveHtml.html, props.liveHtml.isFinal, seqRef.current),
        );
      }}
    />
  );
}

export function HtmlRenderDialog(props: {
  readonly src?: string | undefined;
  readonly liveHtml?: HtmlRenderDialogLiveHtml | undefined;
  readonly htmlRender: HtmlRenderReference;
  readonly threadRef?: ScopedThreadRef | undefined;
  readonly onClose: () => void;
}) {
  const t = useWebT();
  const [zoom, setZoom] = useState(1);
  const closeButtonRef = useRef<HTMLButtonElement>(null);
  const [width, setWidth] = useState(HTML_RENDER_COLUMN_WIDTH);
  const [contentHeight, setContentHeight] = useState<number>();
  // A callback ref, since the popup can mount after this component's first commit.
  const measureBox = (box: HTMLDivElement) => {
    setWidth(box.clientWidth);
    return observeResize(box, ([entry]) => {
      // Rounded like clientWidth, so the two writes agree at fractional widths.
      if (entry) setWidth(Math.round(entry.contentRect.width));
    });
  };
  // Zoom divides the page's layout width, so the page reflows to fill the card
  // at every level, and the frame is as tall as the page so only the card scrolls.
  const height = htmlRenderFrameHeight(props.htmlRender, width / zoom, contentHeight);
  return (
    <Dialog open onOpenChange={(open) => !open && props.onClose()}>
      <DialogPopup
        variant="media"
        showCloseButton={false}
        bottomStickOnMobile={false}
        className="row-start-1"
        initialFocus={closeButtonRef}
      >
        <DialogTitle className="sr-only">
          {t("chat.visualExpandedTitle", { title: props.htmlRender.title })}
        </DialogTitle>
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
                {props.liveHtml !== undefined ? (
                  <LiveDialogDocument
                    title={props.htmlRender.title}
                    liveHtml={props.liveHtml}
                    onContentHeight={setContentHeight}
                  />
                ) : props.src !== undefined ? (
                  <HtmlRenderDocument
                    src={props.src}
                    title={props.htmlRender.title}
                    threadRef={props.threadRef}
                    className="block size-full"
                    onContentHeight={setContentHeight}
                  />
                ) : null}
              </div>
            </div>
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
                <SaveAsArtifactButton
                  threadRef={props.threadRef}
                  sourceKey={props.htmlRender.attachmentId}
                  title={props.htmlRender.title}
                  size="icon-sm"
                  load={() => (props.liveHtml !== undefined
                    ? buildLiveVisualArtifactHtml(props.liveHtml.html, props.htmlRender.title, undefined)
                    : fetchHtmlRenderPage(props.src))}
                />
              </div>
            </div>
          </div>
        </div>
      </DialogPopup>
    </Dialog>
  );
}
