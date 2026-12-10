import { useWebT } from "~/seam/goat2/sidebar/webI18n";
import { SidebarOrganizeFromContext } from "~/seam/goat2/sidebar/SidebarOrganizePopover";
import { ListChecksIcon } from "~/components/solar";

import { Button } from "../ui/button";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../ui/tooltip";
import { SortableSidebarMarker } from "./SidebarListMarkers";

const CLEAR_READ_LABEL = "Clear read threads";

/** GOAT 2 MUX-2 (Part 7 P1-26): exactly two header buttons, Sort/Filter [⫶] (moved down from the sidebar header, now
 * holding "Mark all as read") and clear-read [≡✓]; v1's … menu is gone. */
export function SidebarPriorityHeader(props: {
  readonly count: number;
  readonly canMarkAllRead: boolean;
  readonly onMarkAllRead: () => void;
  readonly canClearRead: boolean;
  readonly onClearRead: () => void;
}) {
  const t = useWebT();
  return (
    <SortableSidebarMarker
      marker="priority-header"
      data-testid="sidebar-priority-header"
      className="mx-0.5 flex h-8 items-center justify-between px-2"
    >
      <span className="text-xs font-medium text-sidebar-foreground">{t("ux.sidebar.priority", { count: props.count })}</span>
      <div className="flex items-center gap-0.5" data-priority-header-actions="">
        <SidebarOrganizeFromContext compact canMarkAllRead={props.canMarkAllRead} onMarkAllRead={props.onMarkAllRead} />
        {props.canClearRead ? (
          <Tooltip>
            <TooltipTrigger
              render={
                <Button
                  variant="ghost-muted"
                  size="icon-micro"
                  aria-label={CLEAR_READ_LABEL}
                  onClick={props.onClearRead}
                >
                  <ListChecksIcon className="size-3" />
                </Button>
              }
            />
            <TooltipPopup side="bottom">{CLEAR_READ_LABEL}</TooltipPopup>
          </Tooltip>
        ) : null}
      </div>
    </SortableSidebarMarker>
  );
}
