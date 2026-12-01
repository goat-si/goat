// Compact neutral Spaces chip anchored at the bottom-left of the right panel.
// Shows favicons/app icons of active browser/agent spaces and a #0169CC blue waiting dot
// whenever another bot or thread needs attention. Hovering (or clicking) opens ThreadHoverPreviewCard
// above the chip with click-to-jump navigation; never placed in the top right-panel tab strip.
import { scopeThreadRef } from "@goat/client-runtime/environment";
import { ThreadId } from "@goat/contracts";
import type { ThreadCard } from "@goat2/contracts-rs";
import { useRef, useState, useSyncExternalStore } from "react";
import { useOptionalHostClient } from "../../../../host/HostProvider";
import { GlobeIcon, LayersIcon } from "../../../components/solar";
import { useRightPanelStore } from "../../../rightPanelStore";
import { FaviconImage } from "../../components/preview/PreviewFaviconIcon";
import { useGoat2BrowserTabsStore } from "../../previewStateStore";
import { useAgentCursorStore } from "../browser/agentCursorStore";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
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
  readonly cards?: Readonly<Record<string, ThreadCard>> | undefined;
  readonly onOpenThread?: ((threadId: string) => void) | undefined;
}

const NO_CARDS: Readonly<Record<string, ThreadCard>> = {};
const NOOP_SUBSCRIBE = () => () => undefined;

export function SpacesChip(props: SpacesChipProps) {
  const { currentThreadId, activeSurfaceKind, onOpenThread } = props;
  const client = useOptionalHostClient();
  const buttonRef = useRef<HTMLButtonElement | null>(null);
  const [anchorRect, setAnchorRect] = useState<HoverAnchorRect | null>(null);

  const liveHostCards = useSyncExternalStore(
    client ? client.subscribe : NOOP_SUBSCRIBE,
    () => client?.getSnapshot().state.cards ?? NO_CARDS,
    () => NO_CARDS,
  );
  const browserByThreadKey = useGoat2BrowserTabsStore((state) => state.byThreadKey);
  const panelByThreadKey = useRightPanelStore((state) => state.byThreadKey);
  const cursorsByThreadId = useAgentCursorStore((state) => state.byThreadId);
  const thumbnailsByKey = useSpaceThumbnailStore((state) => state.byKey);

  const cards = props.cards ?? liveHostCards;
  const spaces = collectActiveSpaces({
    currentThreadId,
    browserByThreadKey,
    panelByThreadKey,
    cursorsByThreadId,
    thumbnailsByKey,
    cards,
  });

  const hover = useHoverPreviewIntent({
    enabled: spaces.length > 0,
    dismissKey: `${currentThreadId ?? ""}:${activeSurfaceKind ?? ""}`,
  });

  if (spaces.length === 0) return null;

  const hasWaitingAttention = spaces.some(
    (space) => space.needsYou && (!space.isActiveThread || activeSurfaceKind !== "preview"),
  );
  const visibleIcons = spaces.slice(0, 3);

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
        .openBrowser(scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(space.threadId)), space.tabId);
    }
  };

  return (
    <div
      data-spaces-chip-anchor=""
      className="pointer-events-none absolute bottom-3 left-3 z-45 flex items-center"
    >
      <button
        ref={buttonRef}
        type="button"
        data-spaces-chip=""
        aria-label={
          hasWaitingAttention
            ? `Spaces (${spaces.length} active, attention needed)`
            : `Spaces (${spaces.length} active)`
        }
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
        className="pointer-events-auto inline-flex h-7 cursor-pointer items-center gap-1.5 rounded-full border border-border/80 bg-background/95 px-2.5 text-xs font-medium text-foreground shadow-sm backdrop-blur-sm transition-colors hover:bg-accent/70 focus-visible:outline-2 focus-visible:outline-ring"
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
          {spaces.length === 1 ? "Spaces" : `Spaces · ${spaces.length}`}
        </span>
        {hasWaitingAttention ? (
          <span
            data-spaces-waiting-dot=""
            aria-hidden="true"
            className="size-1.5 shrink-0 rounded-full"
            style={{ backgroundColor: "#0169CC" }}
          />
        ) : null}
      </button>
      {hover.open ? (
        <ThreadHoverPreviewCard
          spaces={spaces}
          anchorRect={anchorRect}
          side="top"
          onPointerEnter={hover.onCardEnter}
          onPointerLeave={hover.onCardLeave}
          onJump={handleJump}
        />
      ) : null}
    </div>
  );
}
