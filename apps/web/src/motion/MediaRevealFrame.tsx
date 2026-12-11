import "./motion.css";
import {
  resolveMediaAspectRatio,
  resolveMediaRevealState,
  type MediaRevealPhase,
} from "@goat2/client/motion";
import { observeVisibleAnimation } from "../uiHelpersEntry.ts";
import type { CSSProperties, ReactNode } from "react";
import { isDocumentReducedMotion } from "./motionClock.ts";

export interface MediaRevealFrameProps {
  readonly phase: MediaRevealPhase;
  readonly aspectRatio?: string | null | undefined;
  readonly label?: string | undefined;
  readonly partialSrc?: string | null | undefined;
  readonly className?: string | undefined;
  readonly style?: CSSProperties | undefined;
  readonly children?: ReactNode | undefined;
  readonly "data-markdown-media-state"?: string | undefined;
  readonly "data-markdown-copy"?: string | undefined;
}

/**
 * Inline-safe (`<span>`) media loading and reveal container that reserves exact aspect ratio
 * (zero CLS), gates its stepped compositor-only shimmer through `observeVisibleAnimation`,
 * supports static partial blur previews, and snaps instantly under reduced motion.
 */
export function MediaRevealFrame({
  phase,
  aspectRatio,
  label,
  partialSrc,
  className,
  style,
  children,
  "data-markdown-media-state": mediaState,
  "data-markdown-copy": markdownCopy,
}: MediaRevealFrameProps) {
  const reducedMotion = isDocumentReducedMotion();
  const resolvedAspect = resolveMediaAspectRatio(aspectRatio);
  const presentation = resolveMediaRevealState(phase, reducedMotion);
  const mergedStyle: CSSProperties = {
    ...style,
    aspectRatio: style?.aspectRatio ?? resolvedAspect.css,
  };

  return (
    <span
      role={phase === "loading" || phase === "partial" ? "status" : undefined}
      aria-label={label}
      data-goat-media-frame={phase}
      data-markdown-media-state={mediaState}
      data-markdown-copy={markdownCopy}
      className={className}
      style={mergedStyle}
    >
      {presentation.showPartialBlur && partialSrc ? (
        <img
          src={partialSrc}
          alt=""
          aria-hidden="true"
          draggable={false}
          data-goat-media-partial=""
        />
      ) : null}
      {presentation.showShimmer ? (
        <span
          ref={observeVisibleAnimation}
          aria-hidden="true"
          data-goat-media-shimmer=""
          data-goat-ambient-motion=""
        />
      ) : null}
      {children ? (
        <span
          data-goat-media-layer=""
          style={
            presentation.transitionMs === 0
              ? { transition: "none" }
              : undefined
          }
        >
          {children}
        </span>
      ) : label && (phase === "loading" || phase === "partial") ? (
        <span className="relative z-10">{label}</span>
      ) : null}
    </span>
  );
}
