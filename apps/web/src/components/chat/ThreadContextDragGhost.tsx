// Seam (W5-S3): adapts GOAT v1 apps/web/src/components/chat/ThreadContextDragGhost.tsx (@916b5ccc1b2, MIT; docs/PROVENANCE.md).
// Portals into v1PortalRoot() ([data-v1][data-v1-portal]) instead of document.body so v1 Tailwind utilities
// (`fixed`, `pointer-events-none`, `z-overlay`, `bg-popover`, etc.) apply and body `overflow: hidden` never clips the ghost.
import { createPortal } from "react-dom";
import { webT } from "../../i18n/index.ts";
import { ArrowUpFromLineIcon, GitBranchIcon, MessagesSquareIcon } from "../solar";
import { useThreadContextDragGhost } from "./threadContextDrag";
import { v1PortalRoot } from "../../popup/base-ui/portalRoot";

export function ThreadContextDragGhost() {
  const ghost = useThreadContextDragGhost();
  if (ghost === null) return null;
  const Icon = ghost.action === "top" ? ArrowUpFromLineIcon : ghost.action === "nest" ? GitBranchIcon : MessagesSquareIcon;
  const y = ghost.action && ghost.y > window.innerHeight / 2
    ? `calc(${ghost.y - 12}px - 100%)`
    : `${ghost.y + 12}px`;
  return createPortal(
    <div
      aria-hidden="true"
      data-thread-context-drag-ghost="true"
      className="pointer-events-none fixed left-0 top-0 z-overlay flex max-w-72 items-center gap-2 rounded-lg border bg-popover px-3 py-2 text-sm shadow-lg"
      style={{ transform: `translate(${(ghost.labelX ?? ghost.x) + 12}px, ${y})` }}
    >
      <Icon className="size-4 shrink-0 text-secondary-label" />
      {ghost.action ? (
        <div className="min-w-0">
          <div className="text-xs font-medium">{ghost.action === "top" ? webT("sidebar.move.top") : webT("sidebar.move.nest")}</div>
          <div className="truncate text-xs text-secondary-label">{ghost.title}</div>
        </div>
      ) : <span className="truncate">{ghost.title}</span>}
      {ghost.count > 1 ? (
        <span className="shrink-0 rounded-full bg-muted px-1.5 text-xs text-secondary-label">
          +{ghost.count - 1}
        </span>
      ) : null}
    </div>,
    v1PortalRoot(),
  );
}
