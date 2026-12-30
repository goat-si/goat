import { useWebT } from "../../i18n/index.ts";
// Legacy <review_comment> blocks reach these chips as review-comment records.
import type { KnownComposerContextRecord } from "@goat2/contracts";

import {
  BrowserUseIcon,
  ComputerUseIcon,
  PhoneUseIcon,
} from "../icons/SurfaceUseIcons.tsx";
import { ContextChip, ContextChipLabel } from "../ContextChip";
import { reviewCommentContextLabel } from "../../lib/composerContextRecords";
import { MessageCircleIcon } from "../solar";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../ui/tooltip";

export function UserMessageContextReferenceChip(props: {
  readonly record?: KnownComposerContextRecord | undefined;
  readonly reference?: { readonly kind?: string; readonly contextId?: string; readonly label?: string } | undefined;
  readonly onExpandImage: (image: { readonly id: string }) => void;
  readonly onExpandVideo: (file: never) => void;
  readonly onOpenFile: (file: never) => void;
} & Record<string, unknown>) {
  const t = useWebT();
  const record = props.record;
  if (record?.kind === "capability") {
    const isBrowser = record.capability === "browser";
    const label = record.label === "Browser" ? t("settings.skillsMcp.builtin.browser.label") : record.label === "Computer" ? t("composer.computer") : record.label;
    return (
      <ContextChip
        kind="capability"
        dir="ltr"
        data-capability-reference={record.contextId}
        aria-label={t("chat.capabilityLabel", { label })}
      >
        {isBrowser ? (
          <BrowserUseIcon aria-hidden="true" />
        ) : (
          <ComputerUseIcon aria-hidden="true" />
        )}
        {/* Icon + label without '@', as v1's CapabilityContextChip draws it in sent messages (CapabilityContextChip.tsx:27-57). */}
        <ContextChipLabel>{label}</ContextChipLabel>
      </ContextChip>
    );
  }
  if (
    props.reference?.kind === "phone-capability" ||
    props.reference?.contextId === "capability_phone"
  ) {
    const label = t("composer.phone");
    return (
      <ContextChip
        kind="capability"
        dir="ltr"
        data-capability-reference="capability_phone"
        aria-label={t("chat.capabilityLabel", { label })}
      >
        <PhoneUseIcon aria-hidden="true" />
        <ContextChipLabel>{label}</ContextChipLabel>
      </ContextChip>
    );
  }
  if (record?.kind !== "review-comment") return null;
  const label = reviewCommentContextLabel(record);
  return (
    <Tooltip>
      <TooltipTrigger
        render={
          <span
            data-review-comment-reference={record.contextId}
            aria-label={t("chat.reviewComment", { label })}
            className="inline-flex max-w-64 items-center gap-1 rounded-md border border-border bg-muted/40 px-1.5 py-0.5 align-middle text-xs text-foreground"
          />
        }
      >
        <MessageCircleIcon className="size-3.5 shrink-0 text-muted-foreground" />
        <span className="truncate">{label}</span>
      </TooltipTrigger>
      <TooltipPopup side="top" className="max-w-80 whitespace-pre-wrap">
        {`${record.filePath} ${record.rangeLabel}\n${record.text}`}
      </TooltipPopup>
    </Tooltip>
  );
}
