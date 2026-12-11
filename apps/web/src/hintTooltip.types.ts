// The typed contract of HintTooltip.tsx, the one seam component GOAT 2 code imports outside the surfaces barrel: GOAT 2
// files that seam code itself imports (providers/ui.tsx, providers/ModelChip.tsx) cannot import the barrel without an
// import cycle through it. HintTooltip.tsx implements these declarations. Declarations only.
import type { ComponentType, ReactElement, ReactNode } from "react";

export interface HintTooltipProps {
  /** The hint; null, undefined, false or "" turns the tooltip off. */
  readonly label: ReactNode;
  /** The trigger element; it receives the tooltip's props and ref, so it must be a DOM element or forward both. */
  readonly children: ReactElement;
  readonly side?: "top" | "bottom" | "left" | "right";
  /** Also expose a string label as the trigger's accessible description, as a native title did. Use it when the hint
   * says more than the element's name or text (a disabled reason, a description, a shortcut). */
  readonly describe?: boolean;
}

/** A plain text hint on one element with the app Tooltip, the replacement for a native HTML title attribute. */
export declare const HintTooltip: ComponentType<HintTooltipProps>;
