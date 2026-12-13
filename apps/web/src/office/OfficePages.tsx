/* oxlint-disable react/no-array-index-key -- A page keeps its ordinal throughout incremental layout. */
import "~/i18n/groups/office";
import { useSyncExternalStore, type ReactNode } from "react";
import { useWebT } from "~/timeline/webI18n";
import type { OfficePagesController, OfficePagesSnapshot, PageSize } from "./officePagesController";

export function OfficePages(props: {
  readonly controller: OfficePagesController;
  readonly pages: readonly PageSize[];
  readonly kind: "slide" | "page";
  readonly overlay?: (index: number) => ReactNode;
  readonly footer?: (index: number) => ReactNode;
}) {
  const { controller, pages, kind, overlay, footer } = props;
  const snapshot = useSyncExternalStore(controller.subscribe, controller.snapshot);
  return (
    <OfficePagesSurface
      attachRoot={controller.attachRoot}
      attachRow={controller.attachRow}
      attachCanvas={controller.attachCanvas}
      cancelPendingScroll={controller.cancelPendingScroll}
      handleScroll={controller.handleScroll}
      snapshot={snapshot}
      pages={pages}
      kind={kind}
      overlay={overlay}
      footer={footer}
    />
  );
}

function OfficePagesSurface(props: {
  readonly attachRoot: OfficePagesController["attachRoot"];
  readonly attachRow: OfficePagesController["attachRow"];
  readonly attachCanvas: OfficePagesController["attachCanvas"];
  readonly cancelPendingScroll: OfficePagesController["cancelPendingScroll"];
  readonly handleScroll: OfficePagesController["handleScroll"];
  readonly snapshot: OfficePagesSnapshot;
  readonly pages: readonly PageSize[];
  readonly kind: "slide" | "page";
  readonly overlay?: ((index: number) => ReactNode) | undefined;
  readonly footer?: ((index: number) => ReactNode) | undefined;
}) {
  const {
    attachRoot,
    attachRow,
    attachCanvas,
    cancelPendingScroll,
    handleScroll,
    snapshot,
    pages,
    kind,
    overlay,
    footer,
  } = props;
  const t = useWebT();

  return (
    <div
      ref={attachRoot}
      tabIndex={0}
      aria-keyshortcuts="Space Shift+Space"
      className="goat-office-pages relative min-h-0 flex-1 overflow-auto outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"
      data-office-pages
      onWheel={cancelPendingScroll}
      onPointerDown={cancelPendingScroll}
      onKeyDown={cancelPendingScroll}
      onScroll={handleScroll}
    >
      <div className="flex flex-col items-center gap-4 py-6">
        {pages.slice(0, snapshot.mounted).map((page, index) => {
          const scale = Math.min(1, Math.max(0, snapshot.width - 48) / page.width);
          const isNear = snapshot.near[index] === true;
          return (
            <div
              key={index}
              className="flex shrink-0 flex-col gap-3"
              style={{ width: page.width * scale }}
            >
              <div
                ref={attachRow(index)}
                role="group"
                aria-label={t(kind === "slide" ? "office.slide.label" : "office.word.pageLabel", {
                  number: String(index + 1),
                })}
                className="goat-office-page-sheet relative shrink-0"
                style={{
                  width: page.width * scale,
                  height: page.height * scale,
                  background: page.background ?? "#fff",
                }}
              >
                <canvas
                  ref={attachCanvas(index)}
                  aria-hidden="true"
                  className="absolute inset-0 block size-full"
                />
                {isNear ? overlay?.(index) : null}
              </div>
              {footer?.(index)}
            </div>
          );
        })}
      </div>
    </div>
  );
}
