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

/**
 * Says that a thread's tool history is outside the database before anyone opens it. Title rows
 * have room for an icon only; the detail lives in the tooltip either way.
 */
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
