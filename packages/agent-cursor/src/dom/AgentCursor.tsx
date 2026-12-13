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
  /** Localized semantic verb shown in the mirroring badge (e.g. "Looking", "Clicking", "Typing"). */
  readonly actionLabel?: string | null;
  /** Active per-run model display name paired with actionLabel in the mirroring badge. */
  readonly modelLabel?: string | null;
}

function formatActionBadge(
  modelLabel: string | null | undefined,
  actionLabel: string | null | undefined,
): string | null {
  const action = actionLabel?.trim() || "";
  if (!action) return null;
  const model = modelLabel?.trim() || "";
  return model ? `${model} · ${action}` : action;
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
    actionLabel = null,
    modelLabel = null,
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
  const actionKind = snapshot?.action ?? null;
  const shouldRipple = phase === "acting" || actionKind === "clicking" || actionKind === "swiping";

  // One ring per click/tap/swipe report, off under reduced motion.
  useEffect(() => {
    const node = rippleRing.current;
    if (node === null || !shouldRipple || reducedMotion || typeof node.animate !== "function") return;
    const animation = node.animate(
      [
        { opacity: ripple.fromOpacity, transform: "scale(1)" },
        { opacity: 0, transform: `scale(${ripple.toScale})` },
      ],
      { duration: ripple.durationMs, easing: "linear" },
    );
    return () => animation.cancel();
  }, [shouldRipple, seed, reducedMotion, drawable]);

  if (snapshot === null || look === null || !look.visible) return null;

  const needsYou = snapshot.needsYou === true;
  const accent = needsYou ? arrow.needsYouFill : arrow.fill;
  const badgeText = formatActionBadge(modelLabel, actionLabel);

  // Positionless active phases (e.g. initial Navigating / Looking before the first pointer action)
  // still surface the compact recessed model+action badge without inventing a cursor coordinate.
  if (point === null) {
    if (badgeText === null) return null;
    return (
      <div
        aria-hidden="true"
        data-agent-cursor-status-pill=""
        data-phase={snapshot.phase}
        data-action={actionKind ?? undefined}
        style={{
          position: "absolute",
          left: 10,
          top: 10,
          zIndex: 40,
          pointerEvents: "none",
          display: "inline-flex",
          alignItems: "center",
          gap: 6,
          height: 22,
          maxWidth: 220,
          padding: "0 8px",
          borderRadius: 999,
          border: "1px solid rgba(255, 255, 255, 0.16)",
          background: "rgba(17, 17, 19, 0.86)",
          boxShadow: "0 2px 8px rgba(0, 0, 0, 0.24)",
          color: "#FFFFFF",
          fontFamily: "system-ui, -apple-system, sans-serif",
          fontSize: 11,
          fontWeight: 500,
          lineHeight: "20px",
          whiteSpace: "nowrap",
          overflow: "hidden",
          textOverflow: "ellipsis",
          opacity: look.opacity,
        }}
      >
        <span
          style={{
            width: 6,
            height: 6,
            borderRadius: "50%",
            background: accent,
            flexShrink: 0,
          }}
        />
        <span style={{ overflow: "hidden", textOverflow: "ellipsis" }}>{badgeText}</span>
      </div>
    );
  }

  const tag = snapshot.label !== undefined && (showLabel || needsYou) ? snapshot.label : null;
  const rippleBox = ripple.radiusPx * 2 + ripple.strokeWidthPx;
  const hasSurfaceSize = size.width > 0 && size.height > 0;
  const boundsBox =
    hasSurfaceSize && snapshot.targetBounds
      ? {
          left: snapshot.targetBounds.fx * size.width,
          top: snapshot.targetBounds.fy * size.height,
          width: snapshot.targetBounds.fw * size.width,
          height: snapshot.targetBounds.fh * size.height,
        }
      : null;
  const trailPoints =
    hasSurfaceSize && snapshot.swipeTrail
      ? {
          from: pointToPixels(snapshot.swipeTrail.from, size),
          to: pointToPixels(snapshot.swipeTrail.to, size),
        }
      : null;
  const validTrail =
    trailPoints !== null && trailPoints.from !== null && trailPoints.to !== null
      ? { from: trailPoints.from, to: trailPoints.to }
      : null;
  const actionBadgeTop =
    label.offsetPx.y + (labelStackIndex + (tag !== null ? 1 : 0)) * label.stackStepPx;
  const flipBadgeLeft = hasSurfaceSize && size.width - point.x < 190 && point.x > 120;
  const flipBadgeAbove =
    hasSurfaceSize && size.height - point.y < actionBadgeTop + 28 && point.y > 36;
  const resolvedBadgeTop = flipBadgeAbove ? -24 : actionBadgeTop;

  return (
    <>
      {boundsBox !== null ? (
        <div
          aria-hidden="true"
          data-agent-cursor-target-bounds=""
          style={{
            position: "absolute",
            left: boundsBox.left,
            top: boundsBox.top,
            width: boundsBox.width,
            height: boundsBox.height,
            zIndex: 38,
            pointerEvents: "none",
            boxSizing: "border-box",
            borderRadius: 6,
            border: `1.5px solid ${withAlpha(accent, 0.85)}`,
            background: withAlpha(accent, 0.1),
            opacity: look.opacity,
          }}
        />
      ) : null}
      {validTrail !== null ? (
        <svg
          aria-hidden="true"
          data-agent-cursor-swipe-trail=""
          width={size.width}
          height={size.height}
          viewBox={`0 0 ${size.width} ${size.height}`}
          style={{
            position: "absolute",
            left: 0,
            top: 0,
            zIndex: 39,
            pointerEvents: "none",
            overflow: "visible",
            opacity: look.opacity,
          }}
        >
          <circle
            cx={validTrail.from.x}
            cy={validTrail.from.y}
            r={4}
            fill={withAlpha(accent, 0.25)}
            stroke={accent}
            strokeWidth={1.5}
          />
          <line
            x1={validTrail.from.x}
            y1={validTrail.from.y}
            x2={validTrail.to.x}
            y2={validTrail.to.y}
            stroke={accent}
            strokeWidth={2}
            strokeLinecap="round"
            strokeDasharray={reducedMotion ? undefined : "4 4"}
          />
          <circle cx={validTrail.to.x} cy={validTrail.to.y} r={3} fill={accent} />
        </svg>
      ) : null}
      <div
        ref={element}
        aria-hidden="true"
        data-agent-cursor
        data-phase={snapshot.phase}
        data-action={actionKind ?? undefined}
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
          {badgeText !== null ? (
            <span
              data-agent-cursor-action-badge=""
              data-action={actionKind ?? undefined}
              data-edge-flipped-x={flipBadgeLeft ? "left" : undefined}
              data-edge-flipped-y={flipBadgeAbove ? "above" : undefined}
              style={{
                position: "absolute",
                left: flipBadgeLeft ? -6 : label.offsetPx.x,
                top: resolvedBadgeTop,
                transform: flipBadgeLeft ? "translateX(-100%)" : undefined,
                height: 20,
                maxWidth: 220,
                boxSizing: "border-box",
                padding: "0 7px",
                borderRadius: 999,
                border: "1px solid rgba(255, 255, 255, 0.16)",
                background: "rgba(17, 17, 19, 0.86)",
                boxShadow: "0 2px 6px rgba(0, 0, 0, 0.22)",
                color: "#FFFFFF",
                fontFamily: "system-ui, -apple-system, sans-serif",
                fontSize: 10.5,
                fontWeight: 500,
                lineHeight: "18px",
                whiteSpace: "nowrap",
                overflow: "hidden",
                textOverflow: "ellipsis",
              }}
            >
              {badgeText}
            </span>
          ) : null}
        </div>
      </div>
    </>
  );
}
