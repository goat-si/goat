import type { EnvironmentId, ScopedThreadRef } from "@goat2/contracts";
import { HTML_RENDER_COLUMN_WIDTH } from "@goat2/contracts/agentSurface/html";
import {
  HTML_RENDER_WIDE_WIDTH,
  htmlRenderFileName,
  type GoatVizErrorMessage,
  type HtmlRenderReference,
} from "@goat2/client/html-render";
import { htmlRenderFrameHeight } from "@goat2/client/runtime/shared/htmlRender";
import {
  MaximizeIcon as Maximize2Icon,
  TriangleAlertIcon,
  WrenchIcon,
  XIcon,
} from "~/components/solar";
import { memo, useEffect, useState } from "react";

import { useAssetUrlRefresh } from "~/assets/assetUrls";
import { useWebT } from "~/timeline/webI18n";
import { useAssetHostConnectionOpen, useLongLivedAssetUrl } from "~/assets/longLivedAssetUrls";
import { observeResize } from "~/lib/observeResize";

import { deferredOverlay } from "../../deferredDialog.ts";
import { getSharedWidgetViewportLru } from "../../timeline/widgetViewportLru";
import { RenderErrorBoundary } from "../RenderErrorBoundary";
import { HtmlRenderDocument } from "../files/BrowserDocumentFrame";
import { Button } from "../ui/button";
import { toastManager } from "../ui/toast";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../ui/tooltip";

const HtmlRenderDialog = deferredOverlay(
  () => import("./HtmlRenderDialog").then((m) => m.HtmlRenderDialog),
  (props) => props.onClose(),
);

const MIN_URL_LIFE_MS = 5 * 60_000;

/**
 * The URL the frame shows. `stale` marks a URL that may be dead (the host restarted, or it expired while the page was
 * dehydrated): "showing" lets the page already on screen stay until a new URL arrives, "held" mounts no page with it.
 */
interface LoadedUrl {
  readonly src: string;
  readonly expiresAt: number;
  readonly stale: "showing" | "held" | null;
}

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
  const t = useWebT();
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
  const connectionOpen = useAssetHostConnectionOpen();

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
  // The frame keeps the URL it loaded, so later mints do not reload a page that is showing. It mints again only when
  // that URL may be dead: asset tokens live in the host process's memory, so a dropped connection (maybe a restart)
  // ends them, and a page mounting again from the dehydrated state needs a URL that has not expired.
  const [loaded, setLoaded] = useState<LoadedUrl | null>(null);
  const [seen, setSeen] = useState({ open: connectionOpen, active: isActive });
  if (seen.open !== connectionOpen || seen.active !== isActive) {
    setSeen({ open: connectionOpen, active: isActive });
    if (loaded !== null) {
      let stale = loaded.stale;
      if (seen.open && !connectionOpen) stale = isActive && stale !== "held" ? "showing" : "held";
      // A deactivated page unmounts, so a stale URL must not mount it again.
      if (seen.active && !isActive && stale === "showing") stale = "held";
      if (!seen.active && isActive && loaded.expiresAt - Date.now() <= MIN_URL_LIFE_MS) stale = "held";
      if (stale !== loaded.stale) setLoaded({ ...loaded, stale });
    }
  }
  const needsUrl = loaded === null || loaded.stale !== null;
  const assetUrl = useLongLivedAssetUrl(needsUrl ? props.environmentId : null, resource);
  // While re-minting, the hook may still return the URL the frame already has; only a new mint replaces it.
  if (
    needsUrl &&
    assetUrl._tag === "Success" &&
    (loaded === null || assetUrl.url !== loaded.src || assetUrl.expiresAt > loaded.expiresAt)
  ) {
    setLoaded({ src: assetUrl.url, expiresAt: assetUrl.expiresAt, stale: null });
  }
  const src = loaded?.src ?? null;
  const held = loaded?.stale === "held";
  const failed = (loaded === null || held) && assetUrl._tag === "Failure";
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
      {src !== null && isActive && !held ? (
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
                    aria-label={t("chat.visualFullScreen")}
                    size="icon-xs"
                    variant="ghost"
                    className="text-muted-foreground hover:text-foreground"
                    onClick={async () => {
                      const url =
                        loaded !== null &&
                        loaded.stale === null &&
                        loaded.expiresAt - Date.now() > MIN_URL_LIFE_MS
                          ? src
                          : await refresh().catch(() => null);
                      if (url !== null) setExpandedSrc(url);
                      else
                        toastManager.add({
                          type: "error",
                          title: t("chat.visualPageUnavailable"),
                          description: t("chat.visualPageUnavailableHint"),
                        });
                    }}
                  />
                }
              >
                <Maximize2Icon className="size-3.5" />
              </TooltipTrigger>
              <TooltipPopup side="left">{t("chat.visualFullScreen")}</TooltipPopup>
            </Tooltip>
          </div>
        </header>
      ) : null}
      <div className="relative w-full" style={{ height }}>
        {src !== null ? (
          isActive ? (
            held ? (
              failed ? (
                <p className="flex size-full items-center justify-center text-muted-foreground text-xs">
                  {t("chat.visualLoadFailed", { title })}
                </p>
              ) : null
            ) : (
              <>
                <RenderErrorBoundary
                  resetKeys={[attachmentId, src]}
                  fallback={
                    <p className="flex size-full items-center justify-center text-muted-foreground text-xs">
                      {t("chat.visualRenderFailed", { title })}
                    </p>
                  }
                >
                  <HtmlRenderDocument
                    // The document keeps the src it mounted with; a re-minted URL mounts a new one.
                    key={src}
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
            )
          ) : (
            <button
              type="button"
              data-visual-dehydrated="true"
              onClick={() => lru.touch(lruId)}
              className="flex size-full flex-col items-center justify-center gap-1 rounded-lg border-[length:var(--hairline-width,1px)] border-(--border-subtle,var(--border)) bg-(--surface-code-well,var(--muted)) px-4 text-center text-xs text-muted-foreground hover:bg-(--surface-row-hover,var(--muted))"
            >
              <span className="font-medium text-foreground">{title}</span>
              <span>{t("chat.visualRestore")}</span>
            </button>
          )
        ) : failed ? (
          <p className="flex size-full items-center justify-center text-muted-foreground text-xs">
            {t("chat.visualLoadFailed", { title })}
          </p>
        ) : null}
      </div>

      {runtimeError !== null && !errorDismissed ? (
        <div
          role="status"
          data-visual-error-banner="true"
          className="mt-1.5 flex items-center justify-between gap-2 rounded-lg border-[length:var(--hairline-width,1px)] border-(--border-subtle,var(--border)) bg-(--surface-code-well,var(--card)) px-2.5 py-1.5 text-xs text-foreground"
        >
          <div className="flex min-w-0 items-center gap-1.5">
            <TriangleAlertIcon className="size-3.5 shrink-0 text-destructive" />
            <span className="truncate text-muted-foreground">
              {t("chat.visualError", { error: runtimeError.message })}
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
    </div>
  );
});
