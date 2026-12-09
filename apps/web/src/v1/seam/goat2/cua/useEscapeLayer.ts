import { useEffect } from "react";
import { useLatestRef } from "../../../../lib/useLatest";
import { registerEscapeLayer, type EscapeTier } from "./escapeCoordinator.ts";

/** Keeps one Escape layer registered while `enabled`; the callbacks may change every render. */
export function useEscapeLayer(options: {
  readonly tier: EscapeTier;
  readonly enabled: boolean;
  readonly claims: (event: KeyboardEvent) => boolean;
  readonly onEscape: (event: KeyboardEvent) => void;
  readonly duringComposition?: boolean;
}): void {
  const claimsRef = useLatestRef(options.claims);
  const onEscapeRef = useLatestRef(options.onEscape);
  const { tier, enabled, duringComposition = false } = options;
  // oxlint-disable-next-line goat/react-effect-budget -- registers an Escape layer with the window-level coordinator while enabled
  useEffect(() => {
    if (!enabled) return;
    return registerEscapeLayer({
      tier,
      duringComposition,
      claims: (event) => claimsRef.current(event),
      onEscape: (event) => onEscapeRef.current(event),
    });
  }, [tier, enabled, duringComposition]);
}
