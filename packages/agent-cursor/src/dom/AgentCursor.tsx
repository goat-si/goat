// The agent cursor drawn as a DOM layer over a surface (in-app browser panel, mirrors, phone
// stream). Lifted from GOAT v1 apps/web/src/components/preview/AgentBrowserCursor.tsx:61-111
// (AgentCursorMark) @ 916b5ccc1b2: pointer-events none, absolute at (0,0) with a translate3d
// transform, aria-hidden, a data attribute for tests, the halo behind the arrow, nothing drawn when
// hidden or yielded. GOAT 2 changes (PRD part3/cursor.md 3-2 to 3-6): the arrow, label, ripple and
// timings come from cursorSpec.json; the point is the host's fraction mapped onto this surface; the
// phase is the host's (a surface never invents one); human input dims per the spec.
import type { AgentCursorSnapshot } from "@goat2/contracts-rs";
import { useEffect, useRef, type CSSProperties } from "react";
import { cursorSpec, phaseLook, type CursorSurface } from "../spec.ts";
import { pointToPixels, snapshotSeed, type TargetSize } from "../snapshot.ts";
import { usePrefersReducedMotion, useAgentCursorMotion } from "./useAgentCursorMotion.ts";

const arrow = cursorSpec.arrow;
const arrowScale = arrow.sizePx / arrow.viewBox.width;
const label = cursorSpec.label;

export interface AgentCursorProps {
  readonly snapshot: AgentCursorSnapshot | null;
  /** This surface's drawing size in CSS pixels; the snapshot's fraction maps onto it. */
  readonly size: TargetSize;
  readonly surface?: CursorSurface;
  /** A person is using this surface right now. */
  readonly humanInput?: boolean;
  /** Show the name tag (PRD 6: when two or more agents share the surface); always shown when the agent needs you. */
  readonly showLabel?: boolean;
  /**
   * This tag's place among the name tags drawn on the surface; each further tag sits one
   * stackStepPx lower (PRD 3-3). The layer ignores the pointer, so a caller that tracks the person's
   * pointer over the cursor passes showLabel for the hover case (goat-cu minimal).
   */
  readonly labelStackIndex?: number;
}

export function AgentCursor(props: AgentCursorProps) {
  const {
    snapshot,
    size,
    surface = "browser",
    humanInput = false,
    showLabel = false,
    labelStackIndex = 0,
  } = props;
  const reducedMotion = usePrefersReducedMotion();
  const look = snapshot ? phaseLook(snapshot.phase, { surface, humanInput }) : null;
  const point = snapshot?.point && look?.visible ? pointToPixels(snapshot.point, size) : null;
  const seed = snapshot ? snapshotSeed(snapshot) : "";
  const phase = snapshot?.phase ?? "hidden";
  const { element, body, arrow: arrowEl, halo } = useAgentCursorMotion(point, seed, phase, reducedMotion);
  const ripple = useRef<HTMLSpanElement>(null);
  const drawable = point !== null;

  // One ripple per acting report (PRD 3-4), none under reduced motion.
  useEffect(() => {
    const node = ripple.current;
    if (node === null || phase !== "acting" || reducedMotion || typeof node.animate !== "function") return;
    const r = cursorSpec.phases.acting.ripple;
    const animation = node.animate(
      [
        { opacity: 1, transform: `scale(${r.fromScale})` },
        { opacity: 0, transform: `scale(${r.toScale})` },
      ],
      { duration: r.durationMs, easing: r.easing },
    );
    return () => animation.cancel();
  }, [phase, seed, reducedMotion, drawable]);

  if (snapshot === null || look === null || point === null) return null;
  const needsYou = snapshot.needsYou === true;
  const tag = snapshot.label !== undefined && (showLabel || needsYou) ? snapshot.label : null;
  const breathe = cursorSpec.phases.thinking.breathe;
  const dot = (diameter: number, color: string, opacity: number): CSSProperties => ({
    position: "absolute",
    left: -diameter / 2,
    top: -diameter / 2,
    width: diameter,
    height: diameter,
    borderRadius: "50%",
    background: color,
    opacity,
  });

  return (
    <div
      ref={element}
      aria-hidden="true"
      data-agent-cursor
      data-phase={snapshot.phase}
      style={{
        position: "absolute",
        left: 0,
        top: 0,
        zIndex: 40,
        pointerEvents: "none",
        opacity: look.opacity,
        transform: `translate3d(${point.x}px, ${point.y}px, 0)`,
      }}
    >
      <div ref={body}>
      <span ref={halo} style={dot(breathe.diameterPx, breathe.color, phase === "thinking" ? breathe.opacityFrom : 0)} />
      <span
        ref={ripple}
        key={seed}
        style={dot(cursorSpec.phases.acting.ripple.diameterPx, cursorSpec.phases.acting.ripple.color, 0)}
      />
      <svg
        ref={arrowEl}
        width={arrow.sizePx}
        height={arrow.sizePx}
        viewBox={`${arrow.viewBox.x} ${arrow.viewBox.y} ${arrow.viewBox.width} ${arrow.viewBox.height}`}
        style={{
          position: "absolute",
          left: -arrow.hotspot.x * arrowScale,
          top: -arrow.hotspot.y * arrowScale,
          overflow: "visible",
          transformOrigin: `${arrow.hotspot.x * arrowScale}px ${arrow.hotspot.y * arrowScale}px`,
          filter: `drop-shadow(${arrow.shadow})`,
        }}
      >
        <path
          d={arrow.path}
          fill={arrow.fill}
          stroke={arrow.stroke}
          strokeWidth={arrow.strokeWidthPx / arrowScale}
          strokeLinejoin={arrow.strokeLinejoin as "round"}
        />
      </svg>
      {tag !== null ? (
        <span
          data-agent-cursor-label
          style={{
            position: "absolute",
            left: label.offsetPx.x,
            top: label.offsetPx.y + labelStackIndex * label.stackStepPx,
            height: label.heightPx,
            borderRadius: label.radiusPx,
            padding: `0 ${label.paddingXPx}px`,
            background: label.background,
            color: label.color,
            fontSize: label.fontSizePx,
            fontWeight: label.fontWeight,
            lineHeight: `${label.heightPx}px`,
            whiteSpace: "nowrap",
            display: "inline-flex",
            alignItems: "center",
            gap: 4,
          }}
        >
          {needsYou ? (
            <span
              data-needs-you
              style={{
                width: label.needsYouDot.sizePx,
                height: label.needsYouDot.sizePx,
                borderRadius: "50%",
                background: label.needsYouDot.color,
              }}
            />
          ) : null}
          {tag}
        </span>
      ) : null}
      </div>
    </div>
  );
}
