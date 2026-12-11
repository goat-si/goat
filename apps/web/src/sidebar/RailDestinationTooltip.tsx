import { forwardRef, type HTMLAttributes, type ReactNode } from "react";
import type { El } from "../paper/parts.tsx";
import { V1Boundary } from "../V1Boundary.tsx";
import { Tooltip, TooltipPopup, TooltipProvider, TooltipTrigger } from "../components/ui/tooltip.tsx";
import { Kbd } from "../components/ui/kbd.tsx";

export type RailTriggerProps = El & { ref?: React.Ref<any> };

/** A rail destination's keyboard slot: Cmd+Option+N (Ctrl+Alt+N off macOS) opens slot N-1. */
export interface RailSlot {
  readonly index: number;
  /** Plain name of the destination (the command palette lists it as "Go to <name>"). */
  readonly name: string;
  /** The live rail.jump.N chord, or null when it is unbound or past the ninth slot. */
  readonly shortcut: string | null;
}

const TriggerBridge = forwardRef<HTMLElement, HTMLAttributes<HTMLElement> & { renderRail: (props: RailTriggerProps) => ReactNode; railSlot?: RailSlot | undefined }>(
  function TriggerBridge({ renderRail, railSlot: slot, ...props }, ref) {
    const slotProps = slot ? { "data-rail-slot": String(slot.index), "data-rail-slot-name": slot.name } : {};
    return <>{renderRail({ ...props, ...slotProps, ref, "data-rail-hover-target": "" } as RailTriggerProps)}</>;
  },
);

export function RailDestinationTooltip({ label, slot, children }: { label: ReactNode; slot?: RailSlot | undefined; children: (props: RailTriggerProps) => ReactNode }) {
  return <V1Boundary style={{ display: "contents" }}>
    <TooltipProvider delay={0}><Tooltip>
      <TooltipTrigger render={<TriggerBridge renderRail={children} railSlot={slot} />} />
      <TooltipPopup side="right">
        {slot?.shortcut
          ? <span className="inline-flex items-center gap-2" data-rail-tooltip-shortcut="">{label}<Kbd className="h-4 min-w-4 px-1 text-2xs tabular-nums">{slot.shortcut}</Kbd></span>
          : label}
      </TooltipPopup>
    </Tooltip></TooltipProvider>
  </V1Boundary>;
}
