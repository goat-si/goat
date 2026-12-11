// Maximize/restore and close for the Pulls screen's detail pane, shown at the end of the detail header row.
import { MaximizeIcon, MinimizeIcon, XIcon } from "../components/solar";
import { Button } from "../components/ui/button";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../components/ui/tooltip";
import { useWebT } from "../i18n/index.ts";

export function PullsDetailPaneControls({
  maximized,
  onToggleMaximized,
  onClose,
}: {
  readonly maximized: boolean;
  readonly onToggleMaximized: () => void;
  readonly onClose: () => void;
}) {
  const webT = useWebT();
  const sizeLabel = maximized ? webT("pulls.restoreDetail") : webT("pulls.maximizeDetail");
  return (
    <>
      <Tooltip>
        <TooltipTrigger render={<Button size="icon-xs" variant="ghost" aria-label={sizeLabel} onClick={onToggleMaximized} />}>
          {maximized ? <MinimizeIcon aria-hidden className="size-3.5" /> : <MaximizeIcon aria-hidden className="size-3.5" />}
        </TooltipTrigger>
        <TooltipPopup side="bottom">{sizeLabel}</TooltipPopup>
      </Tooltip>
      <Tooltip>
        <TooltipTrigger render={<Button size="icon-xs" variant="ghost" aria-label={webT("pulls.closeDetail")} onClick={onClose} />}>
          <XIcon aria-hidden className="size-3.5" />
        </TooltipTrigger>
        <TooltipPopup side="bottom">{webT("pulls.closeDetail")}</TooltipPopup>
      </Tooltip>
    </>
  );
}
