import { useWebT } from "~/sidebar/webI18n";
import { SidebarOrganizeFromContext } from "~/sidebar/SidebarOrganizePopover";
import { ListChecksIcon } from "~/components/solar";

import { Button } from "../ui/button";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../ui/tooltip";
import { SortableSidebarMarker } from "./SidebarListMarkers";
import "../../i18n/groups/threadView.ts";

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
      <span className="text-xs font-medium text-sidebar-muted-foreground">{t("ux.sidebar.priority", { count: props.count })}</span>
      <div className="flex items-center gap-0.5" data-priority-header-actions="">
        <SidebarOrganizeFromContext compact canMarkAllRead={props.canMarkAllRead} onMarkAllRead={props.onMarkAllRead} />
        {props.canClearRead ? (
          <Tooltip>
            <TooltipTrigger
              render={
                <Button
                  variant="ghost-muted"
                  size="icon-micro"
                  aria-label={t("threadView.clearRead")}
                  onClick={props.onClearRead}
                >
                  <ListChecksIcon className="size-3" />
                </Button>
              }
            />
            <TooltipPopup side="bottom">{t("threadView.clearRead")}</TooltipPopup>
          </Tooltip>
        ) : null}
      </div>
    </SortableSidebarMarker>
  );
}
