import { forwardRef, type HTMLAttributes, type ReactNode } from "react";
import type { El } from "../../../../paper/parts.tsx";
import { V1Boundary } from "../../V1Boundary.tsx";
import { Tooltip, TooltipPopup, TooltipProvider, TooltipTrigger } from "../../../components/ui/tooltip.tsx";

export type RailTriggerProps = El & { ref?: React.Ref<any> };

const TriggerBridge = forwardRef<HTMLElement, HTMLAttributes<HTMLElement> & { renderRail: (props: RailTriggerProps) => ReactNode }>(
  function TriggerBridge({ renderRail, ...props }, ref) {
    return <>{renderRail({ ...props, ref, "data-rail-hover-target": "" } as RailTriggerProps)}</>;
  },
);

export function RailDestinationTooltip({ label, children }: { label: ReactNode; children: (props: RailTriggerProps) => ReactNode }) {
  return <V1Boundary style={{ display: "contents" }}>
    <TooltipProvider delay={0}><Tooltip>
      <TooltipTrigger render={<TriggerBridge renderRail={children} />} />
      <TooltipPopup side="right">{label}</TooltipPopup>
    </Tooltip></TooltipProvider>
  </V1Boundary>;
}
