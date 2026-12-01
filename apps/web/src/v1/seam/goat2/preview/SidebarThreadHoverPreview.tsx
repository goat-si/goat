// Seam wrapper that adds live Hover Preview (ThreadHoverPreviewCard) to a sidebar thread row
// whenever that thread has an active browser tab or live agent cursor space.
// Always renders a stable wrapper element (never remounting children on space changes) and uses
// per-thread shallow selectors so 60fps cursor coordinate updates never re-render sidebar rows.
import { scopeThreadRef, scopedThreadKey } from "@goat/client-runtime/environment";
import { ThreadId } from "@goat/contracts";
import { useRef, useState, type ReactNode } from "react";
import { useShallow } from "zustand/react/shallow";
import { useRightPanelStore, type RightPanelSurface } from "../../../rightPanelStore";
import { useGoat2BrowserTabsStore } from "../../previewStateStore";
import {
  selectThreadAgentCursorSummary,
  useAgentCursorStore,
} from "../browser/agentCursorStore";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import {
  buildThreadSpacePreviewFromSlice,
  useSpaceThumbnailStore,
  type SpacePreviewCard,
  type ThreadSpacePreview,
} from "./spacePreviewModel";
import { ThreadHoverPreviewCard, type HoverAnchorRect } from "./ThreadHoverPreviewCard";
import { useHoverPreviewIntent } from "./useHoverPreviewIntent";

export interface SidebarThreadHoverPreviewProps {
  readonly threadId: string;
  readonly threadTitle: string;
  readonly card: SpacePreviewCard | undefined;
  readonly isActive: boolean;
  readonly dragging: boolean;
  readonly onOpenThread: (threadId: string) => void;
  readonly children: ReactNode;
}

const EMPTY_SURFACES: ReadonlyArray<RightPanelSurface> = [];

export function SidebarThreadHoverPreview(props: SidebarThreadHoverPreviewProps) {
  const { threadId, threadTitle, card, isActive, dragging, onOpenThread, children } = props;
  const triggerRef = useRef<HTMLDivElement | null>(null);
  const [anchorRect, setAnchorRect] = useState<HoverAnchorRect | null>(null);

  const threadRef = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId));
  const threadKey = scopedThreadKey(threadRef);

  const browserState = useGoat2BrowserTabsStore((state) => state.byThreadKey[threadKey]);
  const panelState = useRightPanelStore((state) => state.byThreadKey[threadKey]);
  const cursor = useAgentCursorStore(
    useShallow((state) => selectThreadAgentCursorSummary(state.byThreadId, threadId)),
  );
  const threadThumbPrefix = `${threadId}\u0000`;
  const thumbnailsByKey = useSpaceThumbnailStore(
    useShallow((state) => {
      const matched: Record<string, string> = {};
      for (const [key, url] of Object.entries(state.byKey)) {
        if (key.startsWith(threadThumbPrefix)) matched[key] = url;
      }
      return matched;
    }),
  );

  const space = buildThreadSpacePreviewFromSlice({
    threadId,
    isActiveThread: isActive,
    browserState,
    surfaces: panelState?.surfaces ?? EMPTY_SURFACES,
    activeSurfaceId: panelState?.activeSurfaceId ?? null,
    cursor,
    thumbnailsByKey,
    card,
    fallbackTitle: threadTitle,
  });

  const enabled = space !== null && !dragging;
  const hover = useHoverPreviewIntent({
    enabled,
    dismissKey: `${isActive}:${dragging}`,
  });

  const measureAnchor = () => {
    const node = triggerRef.current;
    if (!node) return;
    // display: contents generates no layout box, so measure the rendered row element inside it.
    const box = node.firstElementChild instanceof HTMLElement ? node.firstElementChild : node;
    const rect = box.getBoundingClientRect();
    setAnchorRect({
      left: rect.left,
      top: rect.top,
      right: rect.right,
      bottom: rect.bottom,
      width: rect.width,
      height: rect.height,
    });
  };

  const handleJump = (target: ThreadSpacePreview) => {
    hover.closeImmediately();
    onOpenThread(target.threadId);
    if (target.tabId !== null) {
      useRightPanelStore
        .getState()
        .openBrowser(scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(target.threadId)), target.tabId);
    }
  };

  return (
    <div
      ref={triggerRef}
      data-sidebar-hover-preview-trigger={space !== null ? threadId : undefined}
      className="contents"
      onPointerEnter={
        enabled
          ? () => {
              measureAnchor();
              hover.onTriggerEnter();
            }
          : undefined
      }
      onPointerLeave={enabled ? hover.onTriggerLeave : undefined}
      onPointerDown={(event) => {
        if (!hover.open) return;
        // React portals bubble pointer events through the React tree; ignore presses inside the
        // portaled preview card so clicking its jump button completes normally.
        if (!(event.target instanceof Node) || !triggerRef.current?.contains(event.target)) return;
        hover.closeImmediately();
      }}
    >
      {children}
      {hover.open && space !== null ? (
        <ThreadHoverPreviewCard
          spaces={[space]}
          anchorRect={anchorRect}
          side="right"
          onPointerEnter={hover.onCardEnter}
          onPointerLeave={hover.onCardLeave}
          onJump={handleJump}
        />
      ) : null}
    </div>
  );
}
