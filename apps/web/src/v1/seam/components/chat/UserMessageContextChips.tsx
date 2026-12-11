import { useWebT } from "../../../../i18n/index.ts";
// Seam (lane F, wp7 / message markdown): replaces v1 apps/web/src/components/chat/UserMessageContextChips.tsx @916b5cc. GOAT 2 user messages carry no composer context references yet,
// except P3-D's line comments: a message the composer sent with Changes tab comments carries them as v1's legacy
// <review_comment> blocks, which the lifted TimelineUserMessageRow upgrades to review-comment references; those show
// as a chip (v1's review-comment registry entry, UserMessageContextChips.tsx:503-545: icon, reviewCommentContextLabel,
// "Review comment, <label>"), with the file, range and comment on hover. Other kinds still render nothing.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { KnownComposerContextRecord } from "@goat2/contracts";

import {
  BrowserUseIcon,
  ComputerUseIcon,
  PhoneUseIcon,
} from "../../../../components/icons/SurfaceUseIcons.tsx";
import { ContextChip, ContextChipLabel } from "../../../components/ContextChip";
import { reviewCommentContextLabel } from "../../../lib/composerContextRecords";
import { MessageCircleIcon } from "../../../components/solar";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../../../components/ui/tooltip";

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
