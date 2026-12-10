// Seam replacement for v1 apps/web/src/components/AnimatedHeight.tsx (scripts/v1-lift.d/motion.txt):
// preserves WizardPanel arbitrary height transitions and holdHeight pixel locking without the old
// double-rAF scrollHeight read storm, and disables height transitions under OS or in-app reduced motion.
import { MOTION_TOKENS } from "@goat2/client/motion";
import { type ReactNode, useEffect, useLayoutEffect, useRef, useState } from "react";
import { observeResize } from "../../lib/observeResize.ts";
import { isDocumentReducedMotion } from "../goat2/motion/index.ts";

const HEIGHT_TRANSITION_FALLBACK_MS = MOTION_TOKENS.durations.disclosureMs + 70;

export function AnimatedHeight({
  children,
  holdHeight = false,
}: {
  readonly children: ReactNode;
  readonly holdHeight?: boolean;
}) {
  const contentRef = useRef<HTMLDivElement>(null);
  const [heightState, setHeightState] = useState<{
    readonly height: number | null;
    readonly isClipping: boolean;
  }>({ height: null, isClipping: false });

  // oxlint-disable-next-line goat/react-effect-budget -- releases clip overflow if the CSS height transition is skipped or interrupted
  useEffect(() => {
    if (!heightState.isClipping) return;
    const timeoutId = window.setTimeout(() => {
      setHeightState((currentState) =>
        currentState.isClipping ? { ...currentState, isClipping: false } : currentState,
      );
    }, HEIGHT_TRANSITION_FALLBACK_MS);
    return () => window.clearTimeout(timeoutId);
  }, [
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- restarting a height transition extends the clip timeout
    heightState.height,
    heightState.isClipping,
  ]);

  // oxlint-disable-next-line goat/react-effect-budget -- measures wizard step height via shared observeResize while not holding height
  useLayoutEffect(() => {
    if (holdHeight) return;
    const element = contentRef.current;
    if (!element) return;

    const updateHeight = () => {
      const nextHeight = Math.ceil(element.getBoundingClientRect().height);
      const reduced = isDocumentReducedMotion();
      setHeightState((currentState) => {
        if (currentState.height === nextHeight) return currentState;
        return {
          height: nextHeight,
          isClipping: !reduced && currentState.height !== null,
        };
      });
    };

    updateHeight();
    return observeResize(element, updateHeight);
  }, [holdHeight]);

  const reducedMotion = isDocumentReducedMotion();

  return (
    <div
      data-slot="animated-height"
      className={
        reducedMotion
          ? "[overflow-clip-margin:2px]"
          : "transition-[height] duration-180 ease-out motion-reduce:transition-none [overflow-clip-margin:2px]"
      }
      style={
        heightState.height === null
          ? undefined
          : {
              height: heightState.height,
              overflow: holdHeight || heightState.isClipping ? "clip" : "visible",
            }
      }
      onTransitionEnd={(event) => {
        if (event.target !== event.currentTarget || event.propertyName !== "height") return;
        setHeightState((currentState) =>
          currentState.isClipping ? { ...currentState, isClipping: false } : currentState,
        );
      }}
    >
      <div ref={contentRef} style={holdHeight ? { height: "100%" } : undefined}>
        {children}
      </div>
    </div>
  );
}
