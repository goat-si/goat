import type { HtmlRenderReference } from "@goat2/client/html-render";
import { HTML_RENDER_COLUMN_WIDTH } from "@goat2/contracts/agentSurface/html";
import { htmlRenderFrameHeight } from "@goat2/client/runtime/shared/htmlRender";
import { useRef, useState, type ReactNode } from "react";
import { MinusIcon, PlusIcon, XIcon } from "~/components/solar";
import { Button } from "~/components/ui/button";
import { Dialog, DialogPopup, DialogTitle } from "~/components/ui/dialog";
import { useWebT } from "~/i18n/index.ts";
import { observeResize } from "~/lib/observeResize";

export function VisualDialogLayout(props: {
  readonly htmlRender: HtmlRenderReference;
  readonly dialogTitle: string;
  readonly contentHeight: number | undefined;
  readonly onClose: () => void;
  readonly children: ReactNode;
  readonly banner?: ReactNode;
  readonly actions?: ReactNode;
}) {
  const t = useWebT();
  const [zoom, setZoom] = useState(1);
  const closeButtonRef = useRef<HTMLButtonElement>(null);
  const [width, setWidth] = useState(HTML_RENDER_COLUMN_WIDTH);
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
  const height = htmlRenderFrameHeight(props.htmlRender, width / zoom, props.contentHeight);
  return (
    <Dialog open onOpenChange={(open) => !open && props.onClose()}>
      <DialogPopup
        variant="media"
        showCloseButton={false}
        bottomStickOnMobile={false}
        className="row-start-1"
        initialFocus={closeButtonRef}
      >
        <DialogTitle className="sr-only">{props.dialogTitle}</DialogTitle>
        <div className="relative" style={{ width: "92vw" }}>
          <Button
            ref={closeButtonRef}
            aria-label={t("previewSessions.close")}
            size="icon-xs"
            variant="media-close"
            className="absolute right-0 z-20"
            style={{ top: "calc(var(--spacing) * -10)" }}
            onClick={props.onClose}
          >
            <XIcon aria-hidden="true" />
          </Button>
          <div
            className="overflow-y-auto overscroll-contain rounded-(--radius-menu) border border-[var(--goat2-overlay-border-dialog)] bg-[var(--goat2-overlay-dialog-surface)] p-4 shadow-[var(--goat2-overlay-shadow-dialog)]"
            style={{ maxHeight: "min(86vh, calc(100vh - 160px))" }}
          >
            <div ref={measureBox}>
              <div style={{ zoom, height }}>{props.children}</div>
            </div>
            {props.banner}
          </div>
          <div className="mt-2 flex min-w-0 items-center justify-center">
            <div
              className="inline-flex min-w-0 max-w-full items-center gap-3 rounded-lg border border-[var(--goat2-overlay-border)] px-3 py-1 text-xs text-popover-foreground shadow-[var(--goat2-overlay-shadow)]"
              style={{ backgroundColor: "var(--goat2-overlay-surface-solid)" }}
            >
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
                {props.actions}
              </div>
            </div>
          </div>
        </div>
      </DialogPopup>
    </Dialog>
  );
}
