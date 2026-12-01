// Agent cursor rendered as a non-interactive DOM overlay above a surface (right-panel browser,
// mirrors, or streams). Reads all visual, motion, ripple, halo, and label tokens from
// cursorSpec.json; maps normalized host coordinates (fx, fy) onto surface CSS pixels and reflects
// the host's authoritative cursor phase without injecting into guest pages.
import type { AgentCursorSnapshot } from "@goat2/contracts-rs";
import { useEffect, useRef, type CSSProperties } from "react";
import { cursorSpec, phaseLook, type CursorSurface } from "../spec.ts";
import { pointToPixels, snapshotSeed, type TargetSize } from "../snapshot.ts";
import { usePrefersReducedMotion, useAgentCursorMotion } from "./useAgentCursorMotion.ts";

const arrow = cursorSpec.arrow;
const arrowScale = arrow.sizePx / arrow.viewBox.width;
const label = cursorSpec.label;
const ambientHalo = cursorSpec.halo;

export interface AgentCursorProps {
  readonly snapshot: AgentCursorSnapshot | null;
  /** This surface's drawing size in CSS pixels; the snapshot's fraction maps onto it. */
  readonly size: TargetSize;
  readonly surface?: CursorSurface;
  /** A person is using this surface right now. */
  readonly humanInput?: boolean;
  /** Show the name tag (when two or more agents share the surface or label mode is always); always shown when needsYou is true. */
  readonly showLabel?: boolean;
  /**
   * This tag's place among the name tags drawn on the surface; each further tag sits one
   * stackStepPx lower.
   */
  readonly labelStackIndex?: number;
  /** Explicit reduced-motion override; falls back to OS prefers-reduced-motion when omitted. */
  readonly reducedMotion?: boolean;
}

export function AgentCursor(props: AgentCursorProps) {
  const {
    snapshot,
    size,
    surface = "browser",
    humanInput = false,
    showLabel = false,
    labelStackIndex = 0,
    reducedMotion: reducedMotionOverride,
  } = props;
  const osReducedMotion = usePrefersReducedMotion();
  const reducedMotion = reducedMotionOverride ?? osReducedMotion;
  const look = snapshot ? phaseLook(snapshot.phase, { surface, humanInput }) : null;
  const point = snapshot?.point && look?.visible ? pointToPixels(snapshot.point, size) : null;
  const seed = snapshot ? snapshotSeed(snapshot) : "";
  const phase = snapshot?.phase ?? "hidden";
  const { element, body, floatBody, arrow: arrowEl, halo } = useAgentCursorMotion(point, seed, phase, reducedMotion);
  const ripple = useRef<HTMLSpanElement>(null);
  const drawable = point !== null;

  // One ripple per acting report, disabled under reduced motion.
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
  const showAmbientHalo = phase === "moving" || phase === "acting" || phase === "thinking";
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
      data-human-input={humanInput ? "true" : undefined}
      style={{
        position: "absolute",
        left: 0,
        top: 0,
        zIndex: 40,
        pointerEvents: "none",
        opacity: look.opacity,
        transition: `opacity ${reducedMotion ? cursorSpec.reducedMotion.fadeMs : 150}ms ease-out`,
        transform: `translate3d(${point.x}px, ${point.y}px, 0)`,
      }}
    >
      <div ref={body}>
        <div ref={floatBody}>
          <span
            data-agent-cursor-halo=""
            style={{
              ...dot(ambientHalo.radiusPt * 2, ambientHalo.color, showAmbientHalo ? ambientHalo.peakAlpha : 0),
              background: `radial-gradient(circle, ${ambientHalo.color} 0%, transparent 72%)`,
            }}
          />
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
    </div>
  );
}
