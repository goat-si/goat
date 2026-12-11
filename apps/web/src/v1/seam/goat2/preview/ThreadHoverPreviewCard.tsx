// Interactive Hover Preview card built atop ThreadHoverCard styling.
// Displays a redacted preview thumbnail (with muted age badge when > 60s old) or a plain
// favicon + title + domain + last-activity metadata fallback (zero fake browser chrome),
// live localized status pill (with #0169CC waiting dot when waiting for user), and click-to-jump
// directly into the thread and its browser tab.
import { useState, type CSSProperties, type FocusEvent as ReactFocusEvent, type RefObject } from "react";
import { createPortal } from "react-dom";
import { useWebLocale, useWebT, type WebLocale, type WebTranslationKey, type WebTranslationVars } from "../../../../i18n";
import { GlobeIcon } from "../../../components/solar";
import { ThreadHoverCard } from "../../../components/ThreadHoverCard";
import { v1PortalRoot } from "../../base-ui/portalRoot";
import { FaviconImage } from "../../components/preview/PreviewFaviconIcon";
import { getCuaCopy } from "../cua/cuaCopy";
import { spaceThreadKey, type ThreadSpacePreview } from "./spacePreviewModel";
// The card's enter motion (opacity + a 3 px grow out of its row, off under reduced motion) lives with the shared motion.
import "../../../../motion/microMotion.css";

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
  readonly zIndex?: number | undefined;
  readonly cardRef?: RefObject<HTMLDivElement | null> | undefined;
  readonly onPointerEnter: () => void;
  readonly onPointerLeave: () => void;
  readonly onFocus?: ((event: ReactFocusEvent<HTMLDivElement>) => void) | undefined;
  readonly onBlur?: ((event: ReactFocusEvent<HTMLDivElement>) => void) | undefined;
  readonly onJump: (space: ThreadSpacePreview) => void;
  readonly closeIdleCount?: number;
  readonly closeResult?: { readonly closed: number; readonly skipped: number } | null;
  readonly onCloseIdle?: () => void;
}

const CARD_WIDTH = 288;
const VIEWPORT_MARGIN = 12;
const SIDE_OFFSET = 8;
const DEFAULT_CARD_Z_INDEX = 70;
const AGE_THRESHOLD_MS = 60_000;

type TranslateFn = (key: WebTranslationKey, vars?: WebTranslationVars) => string;

/** Formats a muted age label only when elapsed time exceeds 60 seconds. */
export function formatSpacePreviewAge(
  timestampMs: number | null,
  nowMs: number,
  t: TranslateFn,
): string | null {
  if (timestampMs === null) return null;
  const elapsedMs = nowMs - timestampMs;
  if (elapsedMs <= AGE_THRESHOLD_MS) return null;
  const minutes = Math.floor(elapsedMs / 60_000);
  if (minutes < 60) {
    return t("browser.preview.ageMinutes", { count: minutes });
  }
  const hours = Math.floor(minutes / 60);
  return t("browser.preview.ageHours", { count: hours });
}

function localizedSpaceStatusLabel(
  space: ThreadSpacePreview,
  t: TranslateFn,
  locale: WebLocale,
): string {
  switch (space.statusKind) {
    case "waiting":
      return t("browser.preview.statusWaiting");
    case "controlling":
      return getCuaCopy(locale).statusPills.labels.agent_controlling;
    case "human":
      return getCuaCopy(locale).statusPills.labels.user_controlling;
    case "running":
      return t("browser.preview.statusRunning");
    case "idle":
      return t("browser.preview.statusIdle");
  }
}

function resolveCardPosition(
  anchor: HoverAnchorRect,
  side: "right" | "top",
  zIndex: number,
): CSSProperties {
  const viewportWidth = typeof window !== "undefined" ? window.innerWidth : 1280;
  const viewportHeight = typeof window !== "undefined" ? window.innerHeight : 800;
  const width = Math.min(CARD_WIDTH, Math.max(0, viewportWidth - 2 * VIEWPORT_MARGIN));

  if (side === "top") {
    const left = Math.max(
      VIEWPORT_MARGIN,
      Math.min(anchor.left, viewportWidth - width - VIEWPORT_MARGIN),
    );
    const bottom = Math.max(VIEWPORT_MARGIN, viewportHeight - anchor.top + SIDE_OFFSET);
    return {
      position: "fixed",
      left,
      bottom,
      width,
      zIndex,
    };
  }

  const fitsRight = anchor.right + SIDE_OFFSET + width + VIEWPORT_MARGIN <= viewportWidth;
  const left = fitsRight
    ? anchor.right + SIDE_OFFSET
    : Math.max(VIEWPORT_MARGIN, anchor.left - SIDE_OFFSET - width);
  const top = Math.max(
    VIEWPORT_MARGIN,
    Math.min(anchor.top, viewportHeight - 240 - VIEWPORT_MARGIN),
  );
  return {
    position: "fixed",
    left,
    top,
    width,
    zIndex,
  };
}

function SpaceFavicon({
  faviconUrl,
  className = "size-4 shrink-0",
}: {
  readonly faviconUrl: string | null;
  readonly className?: string;
}) {
  return (
    <FaviconImage
      sources={[faviconUrl]}
      fallback={<GlobeIcon aria-hidden="true" className={`${className} text-muted-foreground`} />}
      className={`${className} rounded-sm object-contain`}
    />
  );
}

function SpaceStatusPill({
  space,
  label,
}: {
  readonly space: ThreadSpacePreview;
  readonly label: string;
}) {
  return (
    <span
      data-hover-preview-status={space.statusKind}
      className="inline-flex shrink-0 items-center gap-1.5 rounded-full bg-muted/70 px-2 py-0.5 text-xs font-medium text-foreground/90"
    >
      {space.needsYou ? (
        <span
          data-waiting-dot=""
          aria-hidden="true"
          className="size-1.5 shrink-0 rounded-full"
          style={{ backgroundColor: "var(--goat2-accent-blue, #0169CC)" }}
        />
      ) : null}
      <span>{label}</span>
    </span>
  );
}

function PreviewThumbnailFrame({
  space,
  nowMs,
  t,
}: {
  readonly space: ThreadSpacePreview;
  readonly nowMs: number;
  readonly t: TranslateFn;
}) {
  const [imageError, setImageError] = useState(false);
  const showImage = !space.isPrivatePage && space.thumbnailUrl !== null && !imageError;
  const thumbnailAgeLabel = showImage
    ? formatSpacePreviewAge(space.thumbnailCapturedAt, nowMs, t)
    : null;
  const lastActivityAge = formatSpacePreviewAge(space.lastActivityAt, nowMs, t);

  if (showImage) {
    return (
      <div
        data-hover-preview-thumbnail=""
        className="relative aspect-[16/10] w-full overflow-hidden rounded-lg bg-muted/40"
      >
        <img
          src={space.thumbnailUrl ?? undefined}
          alt={space.pageTitle}
          draggable={false}
          onError={() => setImageError(true)}
          className="h-full w-full object-cover object-top"
        />
        {thumbnailAgeLabel !== null ? (
          <span
            data-hover-preview-age=""
            className="pointer-events-none absolute right-1.5 bottom-1.5 rounded bg-background/85 px-1.5 py-0.5 text-xs font-medium tabular-nums text-muted-foreground"
          >
            {thumbnailAgeLabel}
          </span>
        ) : null}
      </div>
    );
  }

  return (
    <div
      data-hover-preview-fallback=""
      className="flex w-full min-w-0 items-start gap-2.5 rounded-lg bg-muted/45 px-3 py-2.5"
    >
      <SpaceFavicon faviconUrl={space.faviconUrl} className="mt-0.5 size-4 shrink-0" />
      <div className="min-w-0 flex-1 space-y-0.5">
        <div className="truncate text-xs font-medium text-foreground">{space.pageTitle}</div>
        {space.hostname ? (
          <div data-hover-preview-domain="" className="truncate text-xs text-muted-foreground">
            {space.hostname}
          </div>
        ) : null}
        {space.isPrivatePage ? (
          <div data-hover-preview-private="" className="text-xs text-muted-foreground">
            {t("browser.preview.privatePage")}
          </div>
        ) : null}
        {lastActivityAge !== null ? (
          <div data-hover-preview-activity="" className="text-xs tabular-nums text-muted-foreground">
            {t("browser.preview.lastActivity", { age: lastActivityAge })}
          </div>
        ) : null}
      </div>
    </div>
  );
}

/** A space row's identity: its thread on its own machine (a local and a remote space may share a raw thread id) and tab. */
const spaceRowKey = (space: ThreadSpacePreview): string => `${spaceThreadKey(space)}\u0000${space.tabId ?? ""}`;

export function ThreadHoverPreviewCard(props: ThreadHoverPreviewCardProps) {
  const {
    spaces,
    anchorRect,
    side,
    zIndex = DEFAULT_CARD_Z_INDEX,
    cardRef,
    onPointerEnter,
    onPointerLeave,
    onFocus,
    onBlur,
    onJump,
    closeIdleCount = 0,
    closeResult,
    onCloseIdle,
  } = props;
  const t = useWebT();
  const locale = useWebLocale();
  const [hoveredKey, setHoveredKey] = useState<string | null>(null);

  if ((spaces.length === 0 && closeIdleCount === 0 && !closeResult) || anchorRect === null || typeof document === "undefined") return null;

  const featured =
    spaces.find((space) => spaceRowKey(space) === hoveredKey) ?? spaces[0];
  const nowMs = Date.now();
  const cardStyle = resolveCardPosition(anchorRect, side, zIndex);
  const multiple = spaces.length > 1;
  const featuredStatusLabel = featured ? localizedSpaceStatusLabel(featured, t, locale) : "";

  return createPortal(
    <div
      ref={cardRef}
      role="dialog"
      aria-label={
        multiple
          ? t("browser.spaces.ariaActive", { count: spaces.length })
          : featured
            ? t("browser.preview.openSpace", { title: featured.threadTitle })
            : closeIdleCount > 0
              ? t("browser.spaces.closeIdle", { count: closeIdleCount })
              : t("browser.spaces.label")
      }
      data-thread-hover-preview-card=""
      data-hover-preview-side={side}
      data-base-ui-portal=""
      style={cardStyle}
      onPointerDown={(event) => event.stopPropagation()}
      onPointerEnter={onPointerEnter}
      onPointerLeave={onPointerLeave}
      onFocus={onFocus}
      onBlur={onBlur}
      className="pointer-events-auto overflow-hidden rounded-xl border border-(--v1-overlay-border) bg-(--v1-overlay-surface-solid) p-2 text-popover-foreground shadow-(--v1-overlay-shadow)"
    >
      {featured ? <ThreadHoverCard
        title={multiple ? `${t("browser.spaces.label")} · ${spaces.length}` : featured.threadTitle}
        footer={
          <div className="flex min-w-0 items-center justify-between gap-3 border-t border-border/60 pt-1.5 text-xs text-muted-foreground">
            <span className="min-w-0 flex-1 truncate">
              {featured.agentLabel
                ? featured.agentLabel
                : featured.hostname ?? t("browser.spaces.label")}
            </span>
            <span className="min-w-0 max-w-[60%] truncate text-right font-medium text-foreground/80">
              {t("browser.preview.openSpace", { title: featured.threadTitle })}
            </span>
          </div>
        }
      >
        {/* min-w-0: ThreadHoverCard lays its children out in an auto grid column, which a nowrap title would
            otherwise widen past the card. */}
        <button
          type="button"
          data-hover-preview-jump={featured.threadId}
          onClick={() => onJump(featured)}
          className="group flex w-full min-w-0 cursor-pointer flex-col gap-2 rounded-lg text-left transition-opacity focus-visible:outline-2 focus-visible:outline-ring"
        >
          <PreviewThumbnailFrame
            key={featured.thumbnailUrl ?? spaceRowKey(featured)}
            space={featured}
            nowMs={nowMs}
            t={t}
          />
          <div className="flex min-w-0 items-center justify-between gap-2">
            <div className="flex min-w-0 flex-1 items-center gap-1.5">
              <SpaceFavicon faviconUrl={featured.faviconUrl} className="size-3.5 shrink-0" />
              <span className="min-w-0 truncate text-xs font-medium text-foreground group-hover:underline">
                {featured.pageTitle}
              </span>
            </div>
            <SpaceStatusPill space={featured} label={featuredStatusLabel} />
          </div>
        </button>

        {multiple ? (
          <div className="mt-1 flex max-h-36 min-w-0 flex-col gap-0.5 overflow-y-auto border-t border-border/60 pt-1.5">
            {spaces.map((space) => {
              const key = spaceRowKey(space);
              const isSelected = key === spaceRowKey(featured);
              const rowStatusLabel = localizedSpaceStatusLabel(space, t, locale);
              return (
                <button
                  key={key}
                  type="button"
                  data-hover-preview-space-row={space.threadId}
                  onPointerEnter={() => setHoveredKey(key)}
                  onFocus={() => setHoveredKey(key)}
                  onClick={() => onJump(space)}
                  className={`flex w-full cursor-pointer items-center gap-2 rounded-md px-1.5 py-1 text-left text-xs transition-colors focus-visible:outline-2 focus-visible:outline-ring ${
                    isSelected
                      ? "bg-accent/70 text-foreground"
                      : "text-muted-foreground hover:bg-accent/50 hover:text-foreground"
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
                      style={{ backgroundColor: "var(--goat2-accent-blue, #0169CC)" }}
                    />
                  ) : null}
                  <span className="shrink-0 text-xs text-muted-foreground">{rowStatusLabel}</span>
                </button>
              );
            })}
          </div>
        ) : null}
      </ThreadHoverCard> : null}
      {closeIdleCount > 0 || closeResult ? (
        <div className="flex flex-col gap-2 border-t border-border/60 px-1 pt-2 text-xs">
          {closeIdleCount > 0 ? <>
            <button type="button" data-close-idle-tabs="" onClick={onCloseIdle} className="self-start rounded px-2 py-1 font-medium text-foreground hover:bg-accent focus-visible:outline-2 focus-visible:outline-ring">
              {t("browser.spaces.closeIdle", { count: closeIdleCount })}
            </button>
            <p className="text-muted-foreground">{t("browser.spaces.closeIdleWarning")}</p>
          </> : null}
          {closeResult ? <p role="status" className="text-muted-foreground">{t("browser.spaces.closeIdleResult", closeResult)}</p> : null}
        </div>
      ) : null}
    </div>,
    v1PortalRoot(),
  );
}
