// Provider components also feed the surfaces barrel, so importing the tooltip through it would create a cycle.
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

export declare const HintTooltip: ComponentType<HintTooltipProps>;
