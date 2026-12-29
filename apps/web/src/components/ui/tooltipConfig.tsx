import { createContext, type ReactNode } from "react";

export interface TooltipDefaults {
  readonly delay?: number | undefined;
  readonly closeDelay?: number | undefined;
  readonly timeout?: number | undefined;
}

export const DEFAULT_TOOLTIP_CONFIG: TooltipDefaults = {
  delay: 120,
  closeDelay: 0,
  timeout: 400,
};

/** Share only delay values across panes so hovering in one pane cannot shorten tooltip delays in another. */
export const TooltipDefaultsContext = createContext<TooltipDefaults>(DEFAULT_TOOLTIP_CONFIG);

export function ShellTooltipProvider({
  delay = DEFAULT_TOOLTIP_CONFIG.delay,
  closeDelay = DEFAULT_TOOLTIP_CONFIG.closeDelay,
  timeout = DEFAULT_TOOLTIP_CONFIG.timeout,
  children,
}: TooltipDefaults & { readonly children?: ReactNode }) {
  const value =
    delay === DEFAULT_TOOLTIP_CONFIG.delay &&
    closeDelay === DEFAULT_TOOLTIP_CONFIG.closeDelay &&
    timeout === DEFAULT_TOOLTIP_CONFIG.timeout
      ? DEFAULT_TOOLTIP_CONFIG
      : { delay, closeDelay, timeout };
  return <TooltipDefaultsContext value={value}>{children}</TooltipDefaultsContext>;
}
