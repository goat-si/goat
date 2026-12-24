// Compact neutral Spaces indicator for the right panel.
// On browser tabs, renders a bottom-left floating chip (lifted above the webview in sheet mode)
// when 2+ spaces exist or another thread's space is active. Tool tabs dock attention and idle
// management in a 24px status bar. Side Chat keeps the full height for its composer.
import { scopeThreadRef, scopedThreadKey } from "@goat2/client/scoped-refs";
import { ThreadId } from "@goat2/contracts";
import type { ThreadCard } from "@goat2/contracts-rs";
import { useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore } from "react";
import { createPortal } from "react-dom";
import { useShallow } from "zustand/react/shallow";
import { useOptionalHostClient } from "../host/HostProvider";
import { useWebT } from "../i18n/index.ts";
import { GlobeIcon, LayersIcon } from "../components/solar";
import { observeResize } from "../lib/observeResize";
import { selectThreadRightPanelState, useRightPanelStore } from "../rightPanelStore";
import { FaviconImage } from "../components/preview/PreviewFaviconIcon";
import { removeGoat2BrowserTabs, useGoat2BrowserTabsStore } from "../previewStateStore";
import { useAgentCursorStore, useAgentCursorSummaries } from "../browser/agentCursorStore";
import {
  collectActiveSpaces,
  collectManageableSpaces,
  DEFAULT_SPACE_IDLE_TTL_MS,
  isIdleSpaceCloseEligible,
  spaceThreadKey,
  useSpaceThumbnailStore,
  type ThreadSpacePreview,
} from "./spacePreviewModel";
import { ThreadHoverPreviewCard, type HoverAnchorRect } from "./ThreadHoverPreviewCard";
import { useHoverPreviewIntent } from "./useHoverPreviewIntent";

export interface SpacesChipProps {
  /** The open thread's store key (threadKey), as ThreadMode's ui.threadId. */
  readonly currentThreadId: string | null;
  readonly activeSurfaceKind: string | null;
  readonly mode?: "inline" | "sheet" | undefined;
  readonly cards?: Readonly<Record<string, ThreadCard>> | undefined;
  /** Opens the space's thread by its store key (spaceThreadKey), which the caller opens as it is. */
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
const CLOSE_RESULT_TTL_MS = 5_000;

export function SpacesChip(props: SpacesChipProps) {
  const { currentThreadId, activeSurfaceKind, mode = "inline", onOpenThread } = props;
  const isSideChatTab = activeSurfaceKind === "side-chat";
  const t = useWebT();
  const client = useOptionalHostClient();
  const anchorSlotRef = useRef<HTMLDivElement | null>(null);
  const buttonRef = useRef<HTMLButtonElement | null>(null);
  const cardRef = useRef<HTMLDivElement | null>(null);
  const [anchorRect, setAnchorRect] = useState<HoverAnchorRect | null>(null);
  const [lifted, setLifted] = useState<LiftedSheetAnchor | null>(null);
  const [clockTick, setClockTick] = useState(0);
  const clock = Date.now();
  const [closeResultState, setCloseResultState] = useState<{
    readonly closed: number;
    readonly skipped: number;
    readonly expiresAt: number;
  } | null>(null);
  const closeResult =
    closeResultState !== null && closeResultState.expiresAt > clock ? closeResultState : null;

  const liveHostCards = useSyncExternalStore(
    client ? client.subscribe : NOOP_SUBSCRIBE,
    () => client?.getSnapshot().state.cards ?? NO_CARDS,
    () => NO_CARDS,
  );
  // The chip lists the spaces of every thread, so it depends on every thread's tabs and panels.
  const browserByThreadKey = useGoat2BrowserTabsStore(useShallow((state) => state.byThreadKey));
  const panelByThreadKey = useRightPanelStore(useShallow((state) => state.byThreadKey));
  const cursorSummariesByThreadId = useAgentCursorSummaries();
  const { thumbnailsByKey, privateByKey } = useSpaceThumbnailStore(
    useShallow((state) => ({
      thumbnailsByKey: state.byKey,
      privateByKey: state.privateByKey,
    })),
  );

  const cards = props.cards ?? liveHostCards;
  const selection = {
    currentThreadId,
    browserByThreadKey,
    panelByThreadKey,
    cursorSummariesByThreadId,
    thumbnailsByKey,
    privateByKey,
    cards,
    nowMs: clock,
    untitledThread: t("composer.thread"),
  };
  const spaces = collectActiveSpaces(selection);
  const manageable = collectManageableSpaces(selection);
  const candidates = manageable.filter((space) => isIdleSpaceCloseEligible(space, clock));
  const nextSpaceDeadline = manageable.reduce<number | null>((earliest, space) => {
    if (space.isActiveThread || space.statusKind !== "idle" || space.lastActivityAt === null) return earliest;
    const deadline = space.lastActivityAt + DEFAULT_SPACE_IDLE_TTL_MS;
    return deadline > clock && (earliest === null || deadline < earliest) ? deadline : earliest;
  }, null);
  const nextDeadline =
    closeResult !== null && (nextSpaceDeadline === null || closeResult.expiresAt < nextSpaceDeadline)
      ? closeResult.expiresAt
      : nextSpaceDeadline;
  // ratchet-allow react-effect-hooks -- schedules a window timer to expire idle spaces and close-result banners at their wall-clock deadlines
  useEffect(() => {
    if (nextDeadline === null || isSideChatTab) return;
    const timer = window.setTimeout(
      () => setClockTick((value) => value + 1),
      Math.min(2_147_483_647, Math.max(0, nextDeadline - Date.now())),
    );
    return () => window.clearTimeout(timer);
  }, [isSideChatTab, nextDeadline, clockTick]);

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
  const shouldShowFloating = isBrowserTab && ((spaces.length > 0 && !onlyActiveBrowserSpace) || candidates.length > 0 || closeResult !== null);
  const shouldShowDockedBar = !isBrowserTab && (waitingCount > 0 || candidates.length > 0 || closeResult !== null);
  const visible = !isSideChatTab && (shouldShowFloating || shouldShowDockedBar);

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
    // Open the space's own machine thread: a remote space never opens the local thread with its raw id, and a local
    // one sharing the current remote thread's raw id still navigates.
    const key = spaceThreadKey(space);
    if (key !== currentThreadId) {
      onOpenThread?.(key);
    }
    if (space.tabId !== null) {
      useRightPanelStore
        .getState()
        .openBrowser(scopeThreadRef(space.environmentId, ThreadId.make(space.threadId)), space.tabId);
    }
  };

  const cardZIndex = lifted ? Math.max(70, lifted.zIndex + 5) : 70;

  const closeIdleTabs = () => {
    let closed = 0;
    let skipped = 0;
    for (const candidate of candidates) {
      const now = Date.now();
      const panels = useRightPanelStore.getState().byThreadKey;
      const latest = collectManageableSpaces({
        ...selection,
        nowMs: now,
        browserByThreadKey: useGoat2BrowserTabsStore.getState().byThreadKey,
        panelByThreadKey: panels,
        cursorSummariesByThreadId: useAgentCursorStore.getState().summariesByThreadId,
        thumbnailsByKey: useSpaceThumbnailStore.getState().byKey,
        privateByKey: useSpaceThumbnailStore.getState().privateByKey,
        cards: props.cards ?? client?.getSnapshot().state.cards ?? NO_CARDS,
      }).find((space) => space.environmentId === candidate.environmentId && space.threadId === candidate.threadId && space.tabId === candidate.tabId);
      if (!latest || !isIdleSpaceCloseEligible(latest, now) || !latest.tabId) { skipped += 1; continue; }
      const ref = scopeThreadRef(latest.environmentId, ThreadId.make(latest.threadId));
      const surfaceOpen = selectThreadRightPanelState(panels, ref).surfaces.some(
        (surface) => surface.kind === "preview" && surface.resourceId === latest.tabId,
      );
      if (surfaceOpen) useRightPanelStore.getState().closeSurface(ref, `browser:${latest.tabId}`);
      else removeGoat2BrowserTabs(scopedThreadKey(ref), [latest.tabId]);
      closed += 1;
    }
    setCloseResultState({ closed, skipped, expiresAt: Date.now() + CLOSE_RESULT_TTL_MS });
  };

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
      closeIdleCount={candidates.length}
      closeResult={closeResult}
      onCloseIdle={closeIdleTabs}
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
          className="inline-flex h-6 cursor-pointer items-center gap-1.5 rounded-sm px-1.5 text-xs font-medium text-foreground transition-colors hover:bg-accent/70 focus-visible:outline-2 focus-visible:outline-ring"
        >
          {waitingCount > 0 ? <span
            data-spaces-waiting-dot=""
            aria-hidden="true"
            className="size-1.5 shrink-0 rounded-full"
            style={{ backgroundColor: "var(--signal-needs)" }}
          /> : null}
          <span className="tabular-nums">{spacesLabel}</span>
          {waitingCount > 0 ? <><span aria-hidden="true" className="text-muted-foreground">
            ·
          </span>
          <span data-spaces-waiting-label="" className="tabular-nums text-muted-foreground">
            {t("browser.spaces.waitingBadge", { count: waitingCount })}
          </span></> : null}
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
      className="pointer-events-auto inline-flex h-7 cursor-pointer items-center gap-1.5 rounded-full border border-border bg-popover px-2.5 text-xs font-medium text-foreground shadow-md transition-colors hover:bg-accent focus-visible:outline-2 focus-visible:outline-ring"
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
          style={{ backgroundColor: "var(--signal-needs)" }}
        />
      ) : null}
      {badgeText !== null ? (
        <span data-spaces-status-badge="" className="tabular-nums text-xs text-muted-foreground">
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
