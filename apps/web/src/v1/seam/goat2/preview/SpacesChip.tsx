// Compact neutral Spaces indicator for the right panel.
// On browser tabs, renders a bottom-left floating chip (lifted above the webview in sheet mode)
// when 2+ spaces exist or another thread's space is active. On non-browser tabs (Terminal, Diff,
// Files, etc.), never floats over content: docks in a 24px bottom status bar strictly when another
// space needs attention, pairing the #0169CC dot with a localized count label.
import { scopeThreadRef } from "@goat/client-runtime/environment";
import { ThreadId } from "@goat/contracts";
import type { ThreadCard } from "@goat2/contracts-rs";
import { useLayoutEffect, useRef, useState, useSyncExternalStore } from "react";
import { createPortal } from "react-dom";
import { useShallow } from "zustand/react/shallow";
import { useOptionalHostClient } from "../../../../host/HostProvider";
import { useWebT } from "../../../../i18n";
import { GlobeIcon, LayersIcon } from "../../../components/solar";
import { observeResize } from "../../../lib/observeResize";
import { useRightPanelStore } from "../../../rightPanelStore";
import { FaviconImage } from "../../components/preview/PreviewFaviconIcon";
import { useGoat2BrowserTabsStore } from "../../previewStateStore";
import { useAgentCursorSummaries } from "../browser/agentCursorStore";
import {
  collectActiveSpaces,
  useSpaceThumbnailStore,
  type ThreadSpacePreview,
} from "./spacePreviewModel";
import { ThreadHoverPreviewCard, type HoverAnchorRect } from "./ThreadHoverPreviewCard";
import { useHoverPreviewIntent } from "./useHoverPreviewIntent";

export interface SpacesChipProps {
  readonly currentThreadId: string | null;
  readonly activeSurfaceKind: string | null;
  readonly mode?: "inline" | "sheet" | undefined;
  readonly cards?: Readonly<Record<string, ThreadCard>> | undefined;
  readonly onOpenThread?: ((threadId: string) => void) | undefined;
}

interface LiftedSheetAnchor {
  readonly container: Element;
  readonly zIndex: number;
  readonly rect: { readonly left: number; readonly bottom: number; readonly width: number; readonly height: number };
}

const NO_CARDS: Readonly<Record<string, ThreadCard>> = {};
const NOOP_SUBSCRIBE = () => () => undefined;
const FLOATING_OFFSET_PX = 12;
const CHIP_HEIGHT_PX = 28;
const INLINE_CHIP_Z_INDEX = 45;

export function SpacesChip(props: SpacesChipProps) {
  const { currentThreadId, activeSurfaceKind, mode = "inline", onOpenThread } = props;
  const t = useWebT();
  const client = useOptionalHostClient();
  const anchorSlotRef = useRef<HTMLDivElement | null>(null);
  const buttonRef = useRef<HTMLButtonElement | null>(null);
  const cardRef = useRef<HTMLDivElement | null>(null);
  const [anchorRect, setAnchorRect] = useState<HoverAnchorRect | null>(null);
  const [lifted, setLifted] = useState<LiftedSheetAnchor | null>(null);

  const liveHostCards = useSyncExternalStore(
    client ? client.subscribe : NOOP_SUBSCRIBE,
    () => client?.getSnapshot().state.cards ?? NO_CARDS,
    () => NO_CARDS,
  );
  const browserByThreadKey = useGoat2BrowserTabsStore((state) => state.byThreadKey);
  const panelByThreadKey = useRightPanelStore((state) => state.byThreadKey);
  const cursorSummariesByThreadId = useAgentCursorSummaries();
  const { thumbnailsByKey, privateByKey } = useSpaceThumbnailStore(
    useShallow((state) => ({
      thumbnailsByKey: state.byKey,
      privateByKey: state.privateByKey,
    })),
  );

  const cards = props.cards ?? liveHostCards;
  const spaces = collectActiveSpaces({
    currentThreadId,
    browserByThreadKey,
    panelByThreadKey,
    cursorSummariesByThreadId,
    thumbnailsByKey,
    privateByKey,
    cards,
  });

  const isBrowserTab = activeSurfaceKind === "preview";
  const waitingSpaces = spaces.filter(
    (space) => space.needsYou && (!space.isActiveThread || !isBrowserTab),
  );
  const waitingCount = waitingSpaces.length;
  const runningOtherCount = spaces.filter(
    (space) =>
      !space.isActiveThread &&
      !space.needsYou &&
      (space.statusKind === "controlling" || space.statusKind === "running"),
  ).length;

  const onlyActiveBrowserSpace =
    isBrowserTab && spaces.length === 1 && spaces[0]?.isActiveThread === true;
  const shouldShowFloating = isBrowserTab && spaces.length > 0 && !onlyActiveBrowserSpace;
  const shouldShowDockedBar = !isBrowserTab && waitingCount > 0;
  const visible = shouldShowFloating || shouldShowDockedBar;

  const hover = useHoverPreviewIntent({
    enabled: visible,
    dismissKey: `${currentThreadId ?? ""}:${activeSurfaceKind ?? ""}`,
  });

  // ratchet-allow react-effect-hooks -- lifts the floating browser-tab chip out of a sheet stacking context so it never hides behind HostedBrowserWebview
  useLayoutEffect(() => {
    const slot = anchorSlotRef.current;
    if (!shouldShowFloating || mode !== "sheet" || !slot) {
      setLifted(null);
      return;
    }
    const sheet = slot.closest('[data-slot="sheet-viewport"]');
    const surfaceContent = slot.closest("[data-right-panel-surface-content]");
    const sheetParent = sheet?.parentElement ?? null;
    if (!sheet || !sheetParent || !surfaceContent) {
      setLifted(null);
      return;
    }
    const sheetZ = Number(getComputedStyle(sheet).zIndex) || 50;
    const chipZIndex = Math.max(30, sheetZ + 1) + 2;
    const sync = () => {
      const rect = surfaceContent.getBoundingClientRect();
      if (rect.width <= 0 || rect.height <= 0) {
        setLifted(null);
        return;
      }
      setLifted((prev) => {
        const nextRect = {
          left: Math.round(rect.left),
          bottom: Math.round(rect.bottom),
          width: Math.round(rect.width),
          height: Math.round(rect.height),
        };
        if (
          prev !== null &&
          prev.container === sheetParent &&
          prev.zIndex === chipZIndex &&
          prev.rect.left === nextRect.left &&
          prev.rect.bottom === nextRect.bottom &&
          prev.rect.width === nextRect.width &&
          prev.rect.height === nextRect.height
        ) {
          return prev;
        }
        return { container: sheetParent, zIndex: chipZIndex, rect: nextRect };
      });
    };
    sync();
    const stopResize = observeResize(surfaceContent, sync);
    window.addEventListener("resize", sync);
    window.addEventListener("scroll", sync, true);
    return () => {
      stopResize();
      window.removeEventListener("resize", sync);
      window.removeEventListener("scroll", sync, true);
    };
  }, [shouldShowFloating, mode]);

  if (!visible) return null;

  const visibleIcons = spaces.slice(0, 3);
  const spacesLabel = t("browser.spaces.label");
  const ariaLabel =
    waitingCount > 0
      ? t("browser.spaces.ariaAttention", { count: spaces.length, waiting: waitingCount })
      : t("browser.spaces.ariaActive", { count: spaces.length });
  const badgeText =
    waitingCount > 0
      ? t("browser.spaces.waitingBadge", { count: waitingCount })
      : runningOtherCount > 0
        ? t("browser.spaces.runningBadge", { count: runningOtherCount })
        : null;

  const measureAnchor = () => {
    const node = buttonRef.current;
    if (!node) return;
    const rect = node.getBoundingClientRect();
    setAnchorRect({
      left: rect.left,
      top: rect.top,
      right: rect.right,
      bottom: rect.bottom,
      width: rect.width,
      height: rect.height,
    });
  };

  const handleJump = (space: ThreadSpacePreview) => {
    hover.closeImmediately();
    if (space.threadId !== currentThreadId) {
      onOpenThread?.(space.threadId);
    }
    if (space.tabId !== null) {
      useRightPanelStore
        .getState()
        .openBrowser(scopeThreadRef(space.environmentId, ThreadId.make(space.threadId)), space.tabId);
    }
  };

  const cardZIndex = lifted ? Math.max(70, lifted.zIndex + 5) : 70;

  const hoverCard = hover.open ? (
    <ThreadHoverPreviewCard
      spaces={spaces}
      anchorRect={anchorRect}
      side="top"
      zIndex={cardZIndex}
      cardRef={cardRef}
      onPointerEnter={hover.onCardEnter}
      onPointerLeave={hover.onCardLeave}
      onJump={handleJump}
    />
  ) : null;

  if (shouldShowDockedBar) {
    return (
      <div
        data-spaces-status-bar=""
        className="flex h-6 shrink-0 items-center border-t border-border/70 bg-background px-2.5"
      >
        <button
          ref={buttonRef}
          type="button"
          data-spaces-chip=""
          data-spaces-presentation="docked"
          aria-label={ariaLabel}
          aria-expanded={hover.open}
          onPointerEnter={() => {
            measureAnchor();
            hover.onTriggerEnter();
          }}
          onPointerLeave={hover.onTriggerLeave}
          onClick={() => {
            measureAnchor();
            if (hover.open) hover.closeImmediately();
            else hover.openImmediately();
          }}
          className="inline-flex h-5 cursor-pointer items-center gap-1.5 rounded px-1.5 text-[11px] font-medium text-foreground transition-colors hover:bg-accent/70 focus-visible:outline-2 focus-visible:outline-ring"
        >
          <span
            data-spaces-waiting-dot=""
            aria-hidden="true"
            className="size-1.5 shrink-0 rounded-full"
            style={{ backgroundColor: "var(--goat2-accent-blue, #0169CC)" }}
          />
          <span className="tabular-nums">{spacesLabel}</span>
          <span aria-hidden="true" className="text-muted-foreground">
            ·
          </span>
          <span data-spaces-waiting-label="" className="tabular-nums text-muted-foreground">
            {t("browser.spaces.waitingBadge", { count: waitingCount })}
          </span>
        </button>
        {hoverCard}
      </div>
    );
  }

  const chipButton = (
    <button
      ref={buttonRef}
      type="button"
      data-spaces-chip=""
      data-spaces-presentation="floating"
      aria-label={ariaLabel}
      aria-expanded={hover.open}
      onPointerEnter={() => {
        measureAnchor();
        hover.onTriggerEnter();
      }}
      onPointerLeave={hover.onTriggerLeave}
      onClick={() => {
        measureAnchor();
        if (hover.open) hover.closeImmediately();
        else hover.openImmediately();
      }}
      className="pointer-events-auto inline-flex h-7 cursor-pointer items-center gap-1.5 rounded-full bg-background/95 px-2.5 text-xs font-medium text-foreground shadow-md backdrop-blur-sm transition-colors hover:bg-accent/80 focus-visible:outline-2 focus-visible:outline-ring"
    >
      <span className="flex items-center -space-x-1">
        {visibleIcons.length > 0 ? (
          visibleIcons.map((space) => (
            <span
              key={`${space.threadId}:${space.tabId ?? ""}`}
              className="inline-flex size-4 items-center justify-center rounded-full border border-border/70 bg-background"
            >
              <FaviconImage
                sources={[space.faviconUrl]}
                fallback={<GlobeIcon aria-hidden="true" className="size-2.5 text-muted-foreground" />}
                className="size-3 rounded-full object-contain"
              />
            </span>
          ))
        ) : (
          <LayersIcon aria-hidden="true" className="size-3.5 text-muted-foreground" />
        )}
      </span>
      <span className="tabular-nums">
        {spaces.length === 1 ? spacesLabel : `${spacesLabel} · ${spaces.length}`}
      </span>
      {waitingCount > 0 ? (
        <span
          data-spaces-waiting-dot=""
          aria-hidden="true"
          className="size-1.5 shrink-0 rounded-full"
          style={{ backgroundColor: "var(--goat2-accent-blue, #0169CC)" }}
        />
      ) : null}
      {badgeText !== null ? (
        <span data-spaces-status-badge="" className="tabular-nums text-[11px] text-muted-foreground">
          {badgeText}
        </span>
      ) : null}
    </button>
  );

  if (lifted !== null) {
    return (
      <>
        <div ref={anchorSlotRef} data-spaces-chip-anchor="" className="hidden" />
        {createPortal(
          <div
            data-spaces-chip-lifted=""
            data-base-ui-portal=""
            className="pointer-events-none fixed flex items-center"
            style={{
              left: lifted.rect.left + FLOATING_OFFSET_PX,
              top: lifted.rect.bottom - FLOATING_OFFSET_PX - CHIP_HEIGHT_PX,
              zIndex: lifted.zIndex,
            }}
          >
            {chipButton}
            {hoverCard}
          </div>,
          lifted.container,
        )}
      </>
    );
  }

  return (
    <div
      ref={anchorSlotRef}
      data-spaces-chip-anchor=""
      style={{ zIndex: INLINE_CHIP_Z_INDEX }}
      className="pointer-events-none absolute bottom-3 left-3 flex items-center"
    >
      {chipButton}
      {hoverCard}
    </div>
  );
}
