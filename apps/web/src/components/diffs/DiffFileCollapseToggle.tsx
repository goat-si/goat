import { ChevronDownIcon, ChevronRightIcon } from "~/components/solar";
import { cn } from "~/lib/utils";
import { Button } from "../ui/button";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../ui/tooltip";
import "../../i18n/groups/fileView.ts";
import { useWebT } from "../../i18n/index.ts";

export function DiffFileCollapseToggle({
  filePath,
  fileKey,
  collapsed,
  unavailable,
  iconClassName,
  onToggle,
}: {
  filePath: string;
  fileKey: string;
  collapsed: boolean;
  unavailable: boolean;
  iconClassName: string;
  onToggle: (fileKey: string) => void;
}) {
  const t = useWebT();
  return (
    <Tooltip>
      <TooltipTrigger
        render={
          <Button
            size="icon-micro"
            variant="ghost"
            className="-ms-0.5"
            aria-label={collapsed ? t("fileView.diff.expandFile", { path: filePath }) : t("fileView.diff.collapseFile", { path: filePath })}
            aria-expanded={!collapsed}
            disabled={unavailable}
            onClick={(event) => {
              event.stopPropagation();
              onToggle(fileKey);
            }}
          />
        }
      >
        {collapsed ? (
          <ChevronRightIcon className={cn("size-4", iconClassName)} />
        ) : (
          <ChevronDownIcon className={cn("size-4", iconClassName)} />
        )}
      </TooltipTrigger>
      <TooltipPopup side="top">{collapsed ? t("fileView.diff.expand") : t("fileView.diff.collapse")}</TooltipPopup>
    </Tooltip>
  );
}
