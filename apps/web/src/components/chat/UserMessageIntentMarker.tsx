import { RedoIcon as Redo2Icon } from "~/components/solar";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../ui/tooltip";
import "../../i18n/groups/threadView.ts";
import { useWebT } from "../../i18n/index.ts";

export function UserMessageIntentMarker({
  intent,
  unread,
}: {
  readonly intent: "steer" | "promoted_queued_to_steer";
  readonly unread: boolean;
}) {
  const t = useWebT();
  return (
    <Tooltip>
      <TooltipTrigger
        render={
          <div
            className="me-1 flex items-center justify-end gap-1 text-xs leading-none text-muted-foreground"
            data-user-message-intent={intent}
          />
        }
      >
        <Redo2Icon aria-hidden="true" className="size-3" />
        {unread ? t("threadView.steerWaiting") : t("composer.queued.steer")}
      </TooltipTrigger>
      <TooltipPopup side="top">
        {unread
          ? t("threadView.steerWaitingDetail")
          : intent === "promoted_queued_to_steer"
            ? t("threadView.steerPromoted")
            : t("threadView.steerActive")}
      </TooltipPopup>
    </Tooltip>
  );
}
