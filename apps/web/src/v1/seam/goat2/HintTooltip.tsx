// A plain text hint on one element with the app Tooltip (components/ui/tooltip.tsx), the replacement for a native
// HTML title attribute (goat/no-native-title-tooltip ratchet). An empty label keeps the same tree with the tooltip
// disabled, so a trigger whose hint comes and goes keeps its focus and DOM node. GOAT 2 code imports it as
// @v1/hint-tooltip (hintTooltip.types.ts).
import { Tooltip, TooltipPopup, TooltipTrigger } from "../../components/ui/tooltip.tsx";
import type * as Api from "./hintTooltip.types.ts";

export const HintTooltip: typeof Api.HintTooltip = function HintTooltip({ label, children, side = "top", describe = false }) {
  const empty = label === null || label === undefined || label === false || label === "";
  // Only set when there is one, so a trigger's own aria-description is never overwritten with undefined.
  const description = describe && typeof label === "string" && label !== "" ? { "aria-description": label } : null;
  return (
    <Tooltip disabled={empty}>
      <TooltipTrigger render={children} {...description} />
      <TooltipPopup side={side}>{label}</TooltipPopup>
    </Tooltip>
  );
};
