// The card over a URL in the terminal: where it leads and how to open it. It asks the network for nothing and lets every
// pointer event through to the terminal below.
import "../i18n/groups/drawerView.ts";
import { createPortal } from "react-dom";
import { useWebT } from "../i18n/index.ts";
import { v1PortalRoot } from "../popup/base-ui/portalRoot.ts";
import { terminalUrlCard } from "./terminalUrlCard.ts";

export interface TerminalUrlHoverCardProps {
  readonly text: string;
  /** Where the link is drawn, in the window. */
  readonly at: { readonly left: number; readonly top: number; readonly right: number; readonly bottom: number };
}

const GAP = 6;
const EDGE = 8;
const MAX_WIDTH = 448;

export function TerminalUrlHoverCard({ text, at }: TerminalUrlHoverCardProps) {
  const t = useWebT();
  const card = terminalUrlCard(text);
  if (card === null) return null;
  // On the side of the link with more room.
  const above = at.top > window.innerHeight - at.bottom;
  return createPortal(
    <div
      role="tooltip"
      data-terminal-url-card=""
      className="pointer-events-none fixed z-60 flex w-max flex-col gap-0.5 rounded-lg border border-border bg-popover px-3 py-2 text-xs text-popover-foreground"
      style={{
        maxWidth: `min(${MAX_WIDTH}px, calc(100vw - ${2 * EDGE}px))`,
        left: Math.max(EDGE, Math.min(at.left, window.innerWidth - MAX_WIDTH - EDGE)),
        ...(above ? { bottom: window.innerHeight - at.top + GAP } : { top: at.bottom + GAP }),
      }}
    >
      <bdi dir="ltr" className="text-[13px] font-semibold break-all">{card.host}</bdi>
      <bdi dir="ltr" className="line-clamp-8 break-all text-muted-foreground">{card.url}</bdi>
      <span className="text-muted-foreground">{t("drawerView.linkOpenHint")}</span>
    </div>,
    v1PortalRoot(),
  );
}
