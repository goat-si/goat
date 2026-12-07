import type { EnvironmentId, ScopedThreadRef } from "@goat/contracts";
import {
  HTML_RENDER_COLUMN_WIDTH,
  HTML_RENDER_WIDE_WIDTH,
  htmlRenderFileName,
  htmlRenderFrameHeight,
  type GoatVizErrorMessage,
  type HtmlRenderReference,
} from "@goat/shared/htmlRender";
import {
  MaximizeIcon as Maximize2Icon,
  TriangleAlertIcon,
  WrenchIcon,
  XIcon,
} from "~/components/solar";
import { memo, useEffect, useState } from "react";

import { useAssetUrlRefresh } from "~/assets/assetUrls";
import { useLongLivedAssetUrl } from "~/assets/longLivedAssetUrls";
import { observeResize } from "~/lib/observeResize";

import { getSharedWidgetViewportLru } from "../../seam/goat2/timeline/widgetViewportLru";
import { RenderErrorBoundary } from "../RenderErrorBoundary";
import { HtmlRenderDocument } from "../files/BrowserDocumentFrame";
import { Button } from "../ui/button";
import { toastManager } from "../ui/toast";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../ui/tooltip";
import { HtmlRenderDialog } from "./HtmlRenderDialog";

const MIN_URL_LIFE_MS = 5 * 60_000;

export const HtmlRenderFrame = memo(function HtmlRenderFrame(props: {
  readonly environmentId: EnvironmentId;
  readonly htmlRender: HtmlRenderReference;
  readonly threadRef: ScopedThreadRef | undefined;
  readonly onFullscreenChange?: (fullscreen: boolean) => void;
  readonly onFixVisual?: (detail: {
    readonly attachmentId: string;
    readonly title: string;
    readonly message: string;
  }) => void;
}) {
  const { attachmentId, title, mode } = props.htmlRender;
  const lru = getSharedWidgetViewportLru();
  const lruId = `html-render:${attachmentId}`;
  const [boxEl, setBoxEl] = useState<HTMLDivElement | null>(null);
  const [width, setWidth] = useState(HTML_RENDER_COLUMN_WIDTH);
  const observeBox = (box: HTMLDivElement | null) => {
    setBoxEl(box);
    if (!box) return;
    setWidth(box.clientWidth);
    return observeResize(box, ([entry]) => {
      if (entry) setWidth(entry.contentRect.width);
    });
  };
  const [isActive, setIsActive] = useState<boolean>(() => lru.isActive(lruId));
  // Client fonts can exceed the initial height hint and cause nested scrolling.
  const [contentHeight, setContentHeight] = useState<number | undefined>(() =>
    lru.getCachedHeight(lruId),
  );
  const [runtimeError, setRuntimeError] = useState<GoatVizErrorMessage | null>(null);
  const [errorDismissed, setErrorDismissed] = useState(false);

  // oxlint-disable-next-line goat/react-effect-budget -- Subscribes saved HTML frame to shared MAX_ACTIVE_WEB_WIDGETS=4 Viewport LRU.
  useEffect(() => {
    const unsubscribe = lru.register({
      id: lruId,
      element: boxEl,
      pinned: false,
      onActiveChange: (nextActive) => setIsActive(nextActive),
    });
    return () => unsubscribe();
  }, [lru, lruId, boxEl]);

  const height = htmlRenderFrameHeight(props.htmlRender, width, contentHeight);
  const handleContentHeight = (nextHeight: number) => {
    setContentHeight(nextHeight);
    lru.setCachedHeight(lruId, nextHeight);
  };

  const fileName = htmlRenderFileName(title);
  const resource = {
    _tag: "attachment" as const,
    attachmentId,
    fileName,
    mimeType: "text/html",
    disposition: "inline" as const,
  };
  // The frame keeps the first URL it loads, so later mints do not reload the page.
  const [loaded, setLoaded] = useState<{ src: string; expiresAt: number } | null>(null);
  const assetUrl = useLongLivedAssetUrl(loaded === null ? props.environmentId : null, resource);
  if (loaded === null && assetUrl._tag === "Success") {
    setLoaded({ src: assetUrl.url, expiresAt: assetUrl.expiresAt });
  }
  const src = loaded?.src ?? null;
  const failed = loaded === null && assetUrl._tag === "Failure";
  const refresh = useAssetUrlRefresh(props.environmentId, resource);
  const [expandedSrc, setExpandedSrc] = useState<string | null>(null);
  const { onFullscreenChange } = props;
  // Tied to the viewer's lifetime: unmounting while expanded must still release
  // the timeline's follow pin, which a close handler alone never reaches.
  const expanded = expandedSrc !== null;
  // oxlint-disable-next-line goat/react-effect-budget -- Releases virtualized timeline pin when expanded dialog closes/unmounts.
  useEffect(() => {
    if (!expanded) return;
    onFullscreenChange?.(true);
    return () => onFullscreenChange?.(false);
  }, [expanded, onFullscreenChange]);

  const isWide = mode === "wide";
  const wrapperStyle = isWide
    ? { contain: "layout style" as const, maxWidth: `${HTML_RENDER_WIDE_WIDTH}px` }
    : { contain: "layout style" as const };

  return (
    <div
      ref={observeBox}
      data-visual-mode={isWide ? "wide" : "inline"}
      className="group/html-render relative w-full min-w-0"
      style={wrapperStyle}
    >
      {src !== null && isActive ? (
        <header
          data-visual-toolbar="true"
          className="mb-1 flex min-h-6 items-center justify-between gap-2"
        >
          <span className="min-w-0 truncate text-xs font-medium text-muted-foreground">
            {title}
          </span>
          <div className="flex shrink-0 items-center gap-1 opacity-70 transition-opacity duration-90 hover:opacity-100 focus-within:opacity-100 group-hover/html-render:opacity-100 pointer-coarse:opacity-100">
            <Tooltip>
              <TooltipTrigger
                render={
                  <Button
                    type="button"
                    aria-label="Open full screen"
                    size="icon-xs"
                    variant="ghost"
                    className="text-muted-foreground hover:text-foreground"
                    onClick={async () => {
                      const url =
                        loaded !== null && loaded.expiresAt - Date.now() > MIN_URL_LIFE_MS
                          ? src
                          : await refresh().catch(() => null);
                      if (url !== null) setExpandedSrc(url);
                      else
                        toastManager.add({
                          type: "error",
                          title: "Page unavailable",
                          description: "Reconnect to the environment and try again.",
                        });
                    }}
                  />
                }
              >
                <Maximize2Icon className="size-3.5" />
              </TooltipTrigger>
              <TooltipPopup side="left">Open full screen</TooltipPopup>
            </Tooltip>
          </div>
        </header>
      ) : null}
      <div className="relative w-full" style={{ height }}>
        {src !== null ? (
          isActive ? (
            <>
              <RenderErrorBoundary
                resetKeys={[attachmentId, src]}
                fallback={
                  <p className="flex size-full items-center justify-center text-muted-foreground text-xs">
                    Unable to render {title}
                  </p>
                }
              >
                <HtmlRenderDocument
                  src={src}
                  title={title}
                  threadRef={props.threadRef}
                  className="block size-full"
                  onContentHeight={handleContentHeight}
                  onRuntimeError={(err) => {
                    setRuntimeError(err);
                    setErrorDismissed(false);
                  }}
                  onFullscreenChange={onFullscreenChange}
                />
              </RenderErrorBoundary>
              {expandedSrc !== null ? (
                <HtmlRenderDialog
                  src={expandedSrc}
                  htmlRender={props.htmlRender}
                  threadRef={props.threadRef}
                  onClose={() => setExpandedSrc(null)}
                />
              ) : null}
            </>
          ) : (
            <button
              type="button"
              data-visual-dehydrated="true"
              onClick={() => lru.touch(lruId)}
              className="flex size-full flex-col items-center justify-center gap-1 rounded-[var(--radius)] border border-border bg-muted/30 px-4 text-center text-xs text-muted-foreground hover:bg-muted/50"
            >
              <span className="font-medium text-foreground">{title}</span>
              <span>Click or scroll back to restore visual</span>
            </button>
          )
        ) : failed ? (
          <p className="flex size-full items-center justify-center text-muted-foreground text-xs">
            Unable to load {title}
          </p>
        ) : null}
      </div>

      {runtimeError !== null && !errorDismissed ? (
        <div
          role="status"
          data-visual-error-banner="true"
          className="mt-1.5 flex items-center justify-between gap-2 rounded-[var(--radius)] border border-border bg-card px-2.5 py-1.5 text-xs text-foreground"
        >
          <div className="flex min-w-0 items-center gap-1.5">
            <TriangleAlertIcon className="size-3.5 shrink-0 text-destructive" />
            <span className="truncate text-muted-foreground">
              Visual error: {runtimeError.message}
            </span>
          </div>
          <div className="flex shrink-0 items-center gap-1">
            <Button
              type="button"
              size="xs"
              variant="outline"
              onClick={() => {
                const detail = { attachmentId, title, message: runtimeError.message };
                if (props.onFixVisual) {
                  props.onFixVisual(detail);
                } else {
                  boxEl?.dispatchEvent(
                    new CustomEvent("goat:fix-visual", { bubbles: true, detail }),
                  );
                }
              }}
            >
              <WrenchIcon className="size-3" />
              <span>Fix visual</span>
            </Button>
            <Button
              type="button"
              size="icon-xs"
              variant="ghost"
              aria-label="Dismiss visual error"
              onClick={() => setErrorDismissed(true)}
            >
              <XIcon className="size-3" />
            </Button>
          </div>
        </div>
      ) : null}
    </div>
  );
});
