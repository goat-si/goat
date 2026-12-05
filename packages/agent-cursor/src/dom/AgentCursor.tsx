// The agent cursor as a non-interactive DOM overlay above a surface (the right-panel browser, the browser card and the
// app picture card). Every visual and motion value comes from cursorSpec.json: GOAT 1's helper arrow, think ring, glide
// and window colours (apps/desktop/native/computer-use-helper/Overlay.swift:24-31,132-154,256-306 @ 916b5ccc1b2), the
// web mark's dims (agentBrowserCursorLogic.ts:3-6), the recording click ring (recordingCompositor.ts:157-183) and
// GOAT 2's native name pill. Maps the host's fraction (fx, fy) onto this surface's CSS pixels; never touches the page.
import type { AgentCursorSnapshot } from "@goat2/contracts-rs";
import { useEffect, useRef } from "react";
import { arrowPath, cursorSpec, phaseLook, withAlpha, type CursorSurface } from "../spec.ts";
import { pointToPixels, snapshotSeed, type TargetSize } from "../snapshot.ts";
import { usePrefersReducedMotion, useAgentCursorMotion } from "./useAgentCursorMotion.ts";

const arrow = cursorSpec.arrow;
const label = cursorSpec.label;
const think = cursorSpec.think;
const ripple = cursorSpec.ripple;
const ARROW_PATH = arrowPath();
const SHADOW = `drop-shadow(${arrow.shadow.offsetXPx}px ${arrow.shadow.offsetYPx}px ${arrow.shadow.blurPx}px ${arrow.shadow.color})`;

export interface AgentCursorProps {
  readonly snapshot: AgentCursorSnapshot | null;
  /** This surface's drawing size in CSS pixels; the snapshot's fraction maps onto it. */
  readonly size: TargetSize;
  readonly surface?: CursorSurface;
  /** A person is using this surface right now. */
  readonly humanInput?: boolean;
  /** Show the name pill (when two or more agents share the surface or label mode is always); always shown when needsYou is true. */
  readonly showLabel?: boolean;
  /** This pill's place among the name pills drawn on the surface; each further pill sits one stackStepPx lower. */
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
  const { element, body, think: thinkRing } = useAgentCursorMotion(point, seed, phase, reducedMotion);
  const rippleRing = useRef<HTMLSpanElement>(null);
  const drawable = point !== null;

  // One ring per click report, off under reduced motion.
  useEffect(() => {
    const node = rippleRing.current;
    if (node === null || phase !== "acting" || reducedMotion || typeof node.animate !== "function") return;
    const animation = node.animate(
      [
        { opacity: ripple.fromOpacity, transform: "scale(1)" },
        { opacity: 0, transform: `scale(${ripple.toScale})` },
      ],
      { duration: ripple.durationMs, easing: "linear" },
    );
    return () => animation.cancel();
  }, [phase, seed, reducedMotion, drawable]);

  if (snapshot === null || look === null || point === null) return null;
  const needsYou = snapshot.needsYou === true;
  const accent = needsYou ? arrow.needsYouFill : arrow.fill;
  const tag = snapshot.label !== undefined && (showLabel || needsYou) ? snapshot.label : null;
  const rippleBox = ripple.radiusPx * 2 + ripple.strokeWidthPx;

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
        transform: `translate3d(${point.x}px, ${point.y}px, 0)`,
      }}
    >
      <div ref={body}>
        {phase === "thinking" && !reducedMotion ? (
          <span
            ref={thinkRing}
            data-agent-cursor-think=""
            style={{
              position: "absolute",
              left: -think.diameterPx / 2,
              top: -think.diameterPx / 2,
              width: think.diameterPx,
              height: think.diameterPx,
              boxSizing: "border-box",
              borderRadius: "50%",
              border: `${think.strokeWidthPx}px solid ${withAlpha(accent, think.strokeAlpha)}`,
              opacity: think.opacityFrom,
            }}
          />
        ) : null}
        <span
          ref={rippleRing}
          key={seed}
          data-agent-cursor-ripple=""
          style={{
            position: "absolute",
            left: -rippleBox / 2,
            top: -rippleBox / 2,
            width: rippleBox,
            height: rippleBox,
            boxSizing: "border-box",
            borderRadius: "50%",
            border: `${ripple.strokeWidthPx}px solid ${accent}`,
            background: withAlpha(accent, ripple.fillAlpha),
            opacity: 0,
          }}
        />
        <svg
          data-agent-cursor-arrow=""
          width={arrow.widthPx}
          height={arrow.heightPx}
          viewBox={`0 0 ${arrow.widthPx} ${arrow.heightPx}`}
          style={{ position: "absolute", left: 0, top: 0, overflow: "visible", filter: SHADOW }}
        >
          <path
            d={ARROW_PATH}
            fill={accent}
            stroke={arrow.stroke}
            strokeWidth={arrow.strokeWidthPx}
            strokeLinejoin={arrow.strokeLinejoin as "miter"}
          />
        </svg>
        {tag !== null ? (
          <span
            data-agent-cursor-label
            data-needs-you={needsYou ? "" : undefined}
            style={{
              position: "absolute",
              left: label.offsetPx.x,
              top: label.offsetPx.y + labelStackIndex * label.stackStepPx,
              height: label.heightPx,
              minWidth: label.minWidthPx,
              maxWidth: label.maxWidthPx,
              boxSizing: "border-box",
              padding: `0 ${label.paddingXPx}px`,
              borderRadius: label.radiusPx,
              border: `${label.borderWidthPx}px solid ${label.border}`,
              background: needsYou ? label.needsYouBackground : label.background,
              boxShadow: label.shadow,
              color: label.color,
              fontFamily: "system-ui, -apple-system, sans-serif",
              fontSize: label.fontSizePx,
              fontWeight: label.fontWeight,
              lineHeight: `${label.heightPx - 2 * label.borderWidthPx}px`,
              textAlign: "center",
              whiteSpace: "nowrap",
              overflow: "hidden",
              textOverflow: "ellipsis",
            }}
          >
            {tag}
          </span>
        ) : null}
      </div>
    </div>
  );
}
