import type { OrchestrationV2ThreadHistoryArchive } from "@goat2/contracts";

import { ArchiveIcon } from "~/components/solar";
import { Tooltip, TooltipPopup, TooltipTrigger } from "./ui/tooltip";
import "../i18n/groups/threadView.ts";
import { useWebT } from "../i18n/index.ts";

const LABELS = {
  archived: {
    text: "threadView.historyArchived",
    detail: "threadView.historyArchivedDetail",
  },
  deleted: {
    text: "threadView.historyDeleted",
    detail: "threadView.historyDeletedDetail",
  },
} as const;

/** Title rows fit only the icon, so the tooltip always explains where the tool history lives. */
export function ThreadHistoryArchiveHint(props: {
  readonly state: OrchestrationV2ThreadHistoryArchive | undefined;
  readonly variant: "icon" | "text";
  readonly className?: string;
}) {
  const t = useWebT();
  if (props.state === undefined) return null;
  const label = LABELS[props.state];
  return (
    <Tooltip>
      <TooltipTrigger
        render={
          props.variant === "icon" ? (
            <span role="img" aria-label={t(label.detail)} className={props.className}>
              <ArchiveIcon aria-hidden className="size-3" />
            </span>
          ) : (
            <span className={props.className}>{t(label.text)}</span>
          )
        }
      />
      <TooltipPopup side="top">{label.detail}</TooltipPopup>
    </Tooltip>
  );
}
