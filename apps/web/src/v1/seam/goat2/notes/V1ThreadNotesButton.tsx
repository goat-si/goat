// P3-W: the thread header's notes button (PRD part3/sidebar.md R0: notes · side chat · ≡ · terminal · panel). v1's markup
// (notes/ThreadNotesButton.tsx:116-140: a ghost Toggle with FileTextIcon, tooltip "Notes for this thread") drawn as a
// Planned shell (structure/60_planned.md): GOAT 2's host has no notes service, and the PRD moves notes into memory files
// (part3/sidebar.md 7 #5). Disabled, with the Planned tooltip; no notes are read or linked.
import { FileTextIcon } from "../../../components/solar";
import { Toggle } from "../../../components/ui/toggle";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../../../components/ui/tooltip";
import { V1Boundary } from "../../V1Boundary";
import { plannedTooltip } from "../../../../planned/registry.ts";

export function V1ThreadNotesButton() {
  const tip = plannedTooltip("thread-notes");
  return (
    <V1Boundary style={{ display: "contents" }}>
      <Tooltip>
        <TooltipTrigger render={<span className="flex shrink-0" data-planned="thread-notes" />}>
          <Toggle
            className="shrink-0 [-webkit-app-region:no-drag]"
            pressed={false}
            disabled
            aria-label={tip}
            variant="ghost"
            size="sm"
          >
            <FileTextIcon className="size-4" />
          </Toggle>
        </TooltipTrigger>
        <TooltipPopup side="bottom">{tip}</TooltipPopup>
      </Tooltip>
    </V1Boundary>
  );
}
