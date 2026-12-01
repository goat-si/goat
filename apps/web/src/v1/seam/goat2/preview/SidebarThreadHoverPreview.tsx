// Seam wrapper that adds live Hover Preview (ThreadHoverPreviewCard) to a sidebar thread row
// whenever that thread has an active browser tab or live agent cursor space.
// Leaves threads without an active space completely untouched so drag, rename, and large lists
// pay zero overhead.
import { scopeThreadRef } from "@goat/client-runtime/environment";
import { ThreadId } from "@goat/contracts";
import { useRef, useState, type ReactNode } from "react";
import { useRightPanelStore } from "../../../rightPanelStore";
import { useGoat2BrowserTabsStore } from "../../previewStateStore";
import { useAgentCursorStore } from "../browser/agentCursorStore";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import {
  collectThreadSpacePreview,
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

export function SidebarThreadHoverPreview(props: SidebarThreadHoverPreviewProps) {
  const { threadId, threadTitle, card, isActive, dragging, onOpenThread, children } = props;
  const triggerRef = useRef<HTMLDivElement | null>(null);
  const [anchorRect, setAnchorRect] = useState<HoverAnchorRect | null>(null);

  const browserByThreadKey = useGoat2BrowserTabsStore((state) => state.byThreadKey);
  const panelByThreadKey = useRightPanelStore((state) => state.byThreadKey);
  const cursorsByThreadId = useAgentCursorStore((state) => state.byThreadId);
  const thumbnailsByKey = useSpaceThumbnailStore((state) => state.byKey);

  const space = collectThreadSpacePreview(
    threadId,
    {
      currentThreadId: isActive ? threadId : null,
      browserByThreadKey,
      panelByThreadKey,
      cursorsByThreadId,
      thumbnailsByKey,
      cards: card ? { [threadId]: card } : {},
    },
    threadTitle,
  );

  const enabled = space !== null && !dragging;
  const hover = useHoverPreviewIntent({
    enabled,
    dismissKey: `${isActive}:${dragging}`,
  });

  if (space === null) {
    return <>{children}</>;
  }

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
      data-sidebar-hover-preview-trigger={threadId}
      className="contents"
      onPointerEnter={() => {
        measureAnchor();
        hover.onTriggerEnter();
      }}
      onPointerLeave={hover.onTriggerLeave}
      onPointerDown={hover.closeImmediately}
    >
      {children}
      {hover.open ? (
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
