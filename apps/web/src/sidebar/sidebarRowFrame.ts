// The frame every two-line sidebar row shares: thread rows (SidebarThreadRow.tsx) and external job rows (external-jobs/).
export const ROW_FRAME =
  "group/sidebar-row @container/sidebar-row relative w-full cursor-pointer overflow-hidden text-left outline-none select-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring";
export const ROW_CARD_RADIUS = "rounded-(--radius-row)";
export const ROW_SLIM_RADIUS = "rounded-(--radius-control)";
export const ROW_ACTIVE = "bg-sidebar-row-active text-sidebar-foreground";
export const ROW_IDLE = "bg-transparent text-sidebar-foreground hover:bg-sidebar-row-hover";
export const ROW_CARD_BODY = "relative z-10 px-(--sidebar-row-content-inset) py-(--sidebar-content-inset)";
export const ROW_LINE_1 = "flex h-5 min-w-0 items-center gap-1.5";
export const ROW_LINE_2 = "mt-0.5 flex h-4 min-w-0 items-center gap-1.5 text-xs text-secondary-label";
export const ROW_DETAIL_LINE = "mt-0.5 flex h-4 min-w-0 items-center gap-1.5 text-xs text-secondary-label";
export const rowCardHeight = (detailLine: boolean | undefined) => (detailLine ? "h-[4.625rem]" : "h-[3.375rem]");
/** The one-line form of a row. */
export const ROW_SLIM = "flex h-9 items-center gap-2.5 px-2.5";
