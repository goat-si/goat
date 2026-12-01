// Interactive Hover Preview card built atop ThreadHoverCard styling.
// Displays a crisp preview thumbnail (or clean structured fallback), favicon/app icon,
// page/window title, live bot status pill (with #0169CC waiting dot when waiting for user),
// and click-to-jump directly into the thread and its browser tab.
import { useState, type CSSProperties } from "react";
import { createPortal } from "react-dom";
import { GlobeIcon } from "../../../components/solar";
import { ThreadHoverCard } from "../../../components/ThreadHoverCard";
import { FaviconImage } from "../../components/preview/PreviewFaviconIcon";
import type { ThreadSpacePreview } from "./spacePreviewModel";

export interface HoverAnchorRect {
  readonly left: number;
  readonly top: number;
  readonly right: number;
  readonly bottom: number;
  readonly width: number;
  readonly height: number;
}

export interface ThreadHoverPreviewCardProps {
  readonly spaces: ReadonlyArray<ThreadSpacePreview>;
  readonly anchorRect: HoverAnchorRect | null;
  readonly side: "right" | "top";
  readonly onPointerEnter: () => void;
  readonly onPointerLeave: () => void;
  readonly onJump: (space: ThreadSpacePreview) => void;
}

const CARD_WIDTH = 288;
const VIEWPORT_MARGIN = 12;
const SIDE_OFFSET = 8;

function resolveCardPosition(anchor: HoverAnchorRect, side: "right" | "top"): CSSProperties {
  const viewportWidth = typeof window !== "undefined" ? window.innerWidth : 1280;
  const viewportHeight = typeof window !== "undefined" ? window.innerHeight : 800;

  if (side === "top") {
    const left = Math.max(
      VIEWPORT_MARGIN,
      Math.min(anchor.left, viewportWidth - CARD_WIDTH - VIEWPORT_MARGIN),
    );
    const bottom = Math.max(VIEWPORT_MARGIN, viewportHeight - anchor.top + SIDE_OFFSET);
    return {
      position: "fixed",
      left,
      bottom,
      width: CARD_WIDTH,
      zIndex: 60,
    };
  }

  const fitsRight = anchor.right + SIDE_OFFSET + CARD_WIDTH + VIEWPORT_MARGIN <= viewportWidth;
  const left = fitsRight
    ? anchor.right + SIDE_OFFSET
    : Math.max(VIEWPORT_MARGIN, anchor.left - SIDE_OFFSET - CARD_WIDTH);
  const top = Math.max(
    VIEWPORT_MARGIN,
    Math.min(anchor.top, viewportHeight - 240 - VIEWPORT_MARGIN),
  );
  return {
    position: "fixed",
    left,
    top,
    width: CARD_WIDTH,
    zIndex: 60,
  };
}

function SpaceFavicon({ faviconUrl, className = "size-4 shrink-0" }: { readonly faviconUrl: string | null; readonly className?: string }) {
  return (
    <FaviconImage
      sources={[faviconUrl]}
      fallback={<GlobeIcon aria-hidden="true" className={`${className} text-muted-foreground`} />}
      className={`${className} rounded-sm object-contain`}
    />
  );
}

function SpaceStatusPill({ space }: { readonly space: ThreadSpacePreview }) {
  return (
    <span
      data-hover-preview-status={space.statusKind}
      className="inline-flex shrink-0 items-center gap-1.5 rounded-full border border-border/70 bg-muted/60 px-2 py-0.5 text-[11px] font-medium text-foreground/90"
    >
      {space.needsYou ? (
        <span
          data-waiting-dot=""
          aria-hidden="true"
          className="size-1.5 shrink-0 rounded-full"
          style={{ backgroundColor: "#0169CC" }}
        />
      ) : null}
      <span>{space.statusLabel}</span>
    </span>
  );
}

function PreviewThumbnailFrame({ space }: { readonly space: ThreadSpacePreview }) {
  const [imageError, setImageError] = useState(false);
  const showImage = space.thumbnailUrl !== null && !imageError;

  return (
    <div
      data-hover-preview-thumbnail=""
      className="relative aspect-[16/10] w-full overflow-hidden rounded-lg border border-border/70 bg-muted/40"
    >
      {showImage ? (
        <img
          src={space.thumbnailUrl ?? undefined}
          alt={space.pageTitle}
          draggable={false}
          onError={() => setImageError(true)}
          className="h-full w-full object-cover object-top"
        />
      ) : (
        <div className="flex h-full w-full flex-col justify-between p-2.5">
          <div className="flex items-center gap-1.5">
            <span className="size-1.5 rounded-full bg-border" />
            <span className="size-1.5 rounded-full bg-border" />
            <span className="size-1.5 rounded-full bg-border" />
            {space.hostname ? (
              <span className="ml-1 min-w-0 truncate rounded bg-background/80 px-1.5 py-0.5 text-[10px] text-muted-foreground">
                {space.hostname}
              </span>
            ) : null}
          </div>
          <div className="flex items-center gap-2 rounded-md border border-border/50 bg-background/85 px-2.5 py-2">
            <SpaceFavicon faviconUrl={space.faviconUrl} className="size-4 shrink-0" />
            <div className="min-w-0 flex-1">
              <div className="truncate text-xs font-medium text-foreground">{space.pageTitle}</div>
              {space.url ? (
                <div className="truncate text-[10px] text-muted-foreground">{space.url}</div>
              ) : null}
            </div>
          </div>
        </div>
      )}
    </div>
  );
}

export function ThreadHoverPreviewCard(props: ThreadHoverPreviewCardProps) {
  const { spaces, anchorRect, side, onPointerEnter, onPointerLeave, onJump } = props;
  const [hoveredKey, setHoveredKey] = useState<string | null>(null);

  if (spaces.length === 0 || anchorRect === null || typeof document === "undefined") return null;

  const featured =
    spaces.find((space) => `${space.threadId}:${space.tabId ?? ""}` === hoveredKey) ?? spaces[0];
  if (!featured) return null;

  const cardStyle = resolveCardPosition(anchorRect, side);
  const multiple = spaces.length > 1;

  return createPortal(
    <div
      role="dialog"
      aria-label={multiple ? "Active spaces preview" : `Preview of ${featured.threadTitle}`}
      data-thread-hover-preview-card=""
      data-hover-preview-side={side}
      style={cardStyle}
      onPointerDown={(event) => event.stopPropagation()}
      onPointerEnter={onPointerEnter}
      onPointerLeave={onPointerLeave}
      className="pointer-events-auto rounded-xl border border-border/80 bg-popover/95 p-2 text-popover-foreground shadow-lg backdrop-blur-md"
    >
      <ThreadHoverCard
        title={multiple ? `${spaces.length} active spaces` : featured.threadTitle}
        footer={
          <div className="flex items-center justify-between border-t border-border/60 pt-1.5 text-[11px] text-muted-foreground">
            <span className="truncate">
              {featured.agentLabel ? featured.agentLabel : featured.hostname ?? "Browser space"}
            </span>
            <span className="shrink-0 font-medium text-foreground/80">Click to open</span>
          </div>
        }
      >
        <button
          type="button"
          data-hover-preview-jump={featured.threadId}
          onClick={() => onJump(featured)}
          className="group flex w-full cursor-pointer flex-col gap-2 rounded-lg text-left transition-opacity focus-visible:outline-2 focus-visible:outline-ring"
        >
          <PreviewThumbnailFrame
            key={featured.thumbnailUrl ?? `${featured.threadId}:${featured.tabId ?? ""}`}
            space={featured}
          />
          <div className="flex min-w-0 items-center justify-between gap-2">
            <div className="flex min-w-0 items-center gap-1.5">
              <SpaceFavicon faviconUrl={featured.faviconUrl} className="size-3.5 shrink-0" />
              <span className="min-w-0 truncate text-xs font-medium text-foreground group-hover:underline">
                {featured.pageTitle}
              </span>
            </div>
            <SpaceStatusPill space={featured} />
          </div>
        </button>

        {multiple ? (
          <div className="mt-1 flex max-h-36 flex-col gap-0.5 overflow-y-auto border-t border-border/60 pt-1.5">
            {spaces.map((space) => {
              const key = `${space.threadId}:${space.tabId ?? ""}`;
              const isSelected = key === `${featured.threadId}:${featured.tabId ?? ""}`;
              return (
                <button
                  key={key}
                  type="button"
                  data-hover-preview-space-row={space.threadId}
                  onPointerEnter={() => setHoveredKey(key)}
                  onFocus={() => setHoveredKey(key)}
                  onClick={() => onJump(space)}
                  className={`flex w-full cursor-pointer items-center gap-2 rounded-md px-1.5 py-1 text-left text-xs transition-colors ${
                    isSelected ? "bg-accent/70 text-foreground" : "text-muted-foreground hover:bg-accent/50 hover:text-foreground"
                  }`}
                >
                  <SpaceFavicon faviconUrl={space.faviconUrl} className="size-3.5 shrink-0" />
                  <span className="min-w-0 flex-1 truncate font-medium text-foreground">
                    {space.threadTitle}
                  </span>
                  {space.needsYou ? (
                    <span
                      data-waiting-dot=""
                      aria-hidden="true"
                      className="size-1.5 shrink-0 rounded-full"
                      style={{ backgroundColor: "#0169CC" }}
                    />
                  ) : null}
                  <span className="shrink-0 text-[10px] text-muted-foreground">{space.statusLabel}</span>
                </button>
              );
            })}
          </div>
        ) : null}
      </ThreadHoverCard>
    </div>,
    document.body,
  );
}
