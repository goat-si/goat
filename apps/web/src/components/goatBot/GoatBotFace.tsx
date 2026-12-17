import {
  GOAT_BOT_HEAD_EYES_ORIGIN,
  GOAT_BOT_HEAD_SLEEP_MARK_PATH,
  GOAT_BOT_HEAD_SLEEP_MARK_STROKE_WIDTH,
  GOAT_BOT_HEAD_STROKE_WIDTH,
  GOAT_BOT_HEAD_VIEWBOX,
  GOAT_BOT_LEFT_EYE_ORIGIN,
  GOAT_BOT_RIGHT_EYE_ORIGIN,
  GOAT_BOT_UNIFIED_CONTOUR,
  goatBotSplitEyeArt,
  type GoatBotFaceState,
} from "@goat2/client/bot-face-head";
import {
  GOAT_EYE_HALF_SEP,
  projectSphericalEyes,
  type FaceMotion,
} from "@goat2/client/bot-face-motion";
import { useId, useState } from "react";

import "../../face/botFace3d.css";
import { cn } from "~/lib/utils";

/** The face spans 20 grid units, so one unit is 5% of the eyes layer's width. */
// Both layers fill the face box; ! beats icon-size rules such as the rail's [&_svg]:size-5.
const PERCENT_PER_UNIT = 5;
const EYES_ORIGIN = { transformOrigin: GOAT_BOT_HEAD_EYES_ORIGIN };
const LEFT_EYE_ORIGIN = { transformOrigin: GOAT_BOT_LEFT_EYE_ORIGIN };
const RIGHT_EYE_ORIGIN = { transformOrigin: GOAT_BOT_RIGHT_EYE_ORIGIN };
const BODY_ORIGIN = { transformOrigin: "50% 60%" };

/**
 * Unified Seamless Obsidian/Porcelain 3D GOAT Bot (docs/MOTION.md §1–§2):
 * - Single closed union contour (GOAT_BOT_UNIFIED_CONTOUR), 0px outer stroke, zero medallion, zero CSS filter.
 * - <= 20px: crisp flat solid (--g3d-solid).
 * - >= 28px: static SVG radial velvet dome + subtle lower ambient sheen.
 * - >= 56px: soft L0 ground contact ellipse under hero figure.
 * - Independent left/right eye compositor layers (eye-l, eye-r) running exact unit-sphere foreshortening.
 */
export function GoatBotFace({
  state,
  motion = null,
  phaseDelayMs = 0,
  size = 32,
  customColor = false,
  className,
}: {
  readonly state: GoatBotFaceState;
  /** The eye and body motion this face runs now; null holds it still. */
  readonly motion?: FaceMotion | null;
  /** Optional negative start delay in ms so multiple faces stay naturally out of phase. */
  readonly phaseDelayMs?: number | undefined;
  /** Rendered pixel size controlling flat (<= 20px), velvet dome (>= 28px), and hero ground (>= 56px). */
  readonly size?: number | undefined;
  /** True when the user picked an explicit non-neutral color instead of default obsidian/porcelain. */
  readonly customColor?: boolean | undefined;
  readonly className?: string;
}) {
  // Fade only on a change, never when the face first appears.
  const [firstState] = useState(state);
  const [changed, setChanged] = useState(false);
  if (!changed && state !== firstState) setChanged(true);

  const uid = useId();
  const domeId = `${uid}-dome`;
  const sheenId = `${uid}-sheen`;
  const customDomeId = `${uid}-cdome`;
  const groundId = `${uid}-ground`;

  const art = goatBotSplitEyeArt(state);
  const isFlat = size <= 20;
  const showGround = size >= 56;
  const iterations = motion?.iterations ?? Infinity;
  const isOneShot = iterations === 1;
  const delay = !isOneShot && phaseDelayMs > 0 && motion ? -(phaseDelayMs % motion.cycleMs) : 0;
  const timingBase = motion
    ? {
        duration: motion.cycleMs,
        delay,
        iterations,
        ...(isOneShot ? { fill: "forwards" as const } : {}),
      }
    : null;

  const projectedFrames = motion
    ? motion.frames.map((frame) => {
        const proj =
          frame.yawDeg !== undefined
            ? projectSphericalEyes(frame.yawDeg, GOAT_EYE_HALF_SEP)
            : null;
        return {
          at: frame.at,
          meanX: proj ? proj.meanDx : frame.x,
          y: frame.y ?? 0,
          scaleY: frame.scaleY,
          leftDx: proj ? proj.leftOffset : 0,
          rightDx: proj ? proj.rightOffset : 0,
          leftScaleX: proj ? proj.left.scaleX : 1,
          rightScaleX: proj ? proj.right.scaleX : 1,
        };
      })
    : null;

  const animateBody = (body: HTMLSpanElement | null) => {
    if (body === null || timingBase === null || !motion?.bodyFrames || motion.bodyFrames.length < 2) {
      return;
    }
    const animation = body.animate(
      motion.bodyFrames.map((frame) => ({
        offset: frame.at,
        transform: `translate3d(${frame.tx * PERCENT_PER_UNIT}%, ${frame.ty * PERCENT_PER_UNIT}%, 0) rotate(${frame.rotateDeg}deg) scale(${frame.scaleX}, ${frame.scaleY})`,
      })),
      { ...timingBase, easing: "ease-in-out" },
    );
    return () => animation.cancel();
  };

  const animateEyes = (eyes: HTMLSpanElement | null) => {
    if (eyes === null || timingBase === null || projectedFrames === null) return;
    const animation = eyes.animate(
      projectedFrames.map((frame) => ({
        offset: frame.at,
        transform: `translate3d(${frame.meanX * PERCENT_PER_UNIT}%, ${frame.y * PERCENT_PER_UNIT}%, 0) scaleY(${frame.scaleY})`,
      })),
      { ...timingBase, easing: "linear" },
    );
    return () => animation.cancel();
  };

  const animateLeftEye = (eye: HTMLSpanElement | null) => {
    if (eye === null || timingBase === null || projectedFrames === null) return;
    const animation = eye.animate(
      projectedFrames.map((frame) => ({
        offset: frame.at,
        transform: `translate3d(${frame.leftDx * PERCENT_PER_UNIT}%, 0, 0) scaleX(${frame.leftScaleX})`,
      })),
      { ...timingBase, easing: "linear" },
    );
    return () => animation.cancel();
  };

  const animateRightEye = (eye: HTMLSpanElement | null) => {
    if (eye === null || timingBase === null || projectedFrames === null) return;
    const animation = eye.animate(
      projectedFrames.map((frame) => ({
        offset: frame.at,
        transform: `translate3d(${frame.rightDx * PERCENT_PER_UNIT}%, 0, 0) scaleX(${frame.rightScaleX})`,
      })),
      { ...timingBase, easing: "linear" },
    );
    return () => animation.cancel();
  };

  const eyeColor = customColor ? "#FFFFFF" : "var(--g3d-eye, #FFFFFF)";
  const sleepMarkColor = customColor ? "currentColor" : "var(--g3d-solid, currentColor)";

  return (
    <span
      key={state}
      data-face={state}
      data-face-tier={isFlat ? "solid" : showGround ? "hero" : "velvet"}
      className={cn(
        "relative inline-block",
        changed &&
          "transition-opacity duration-150 starting:opacity-0 motion-reduce:transition-none",
        className,
      )}
    >
      {showGround ? (
        <svg
          aria-hidden
          viewBox={GOAT_BOT_HEAD_VIEWBOX}
          fill="none"
          xmlns="http://www.w3.org/2000/svg"
          className="pointer-events-none absolute inset-0 size-full!"
          overflow="visible"
          data-face-ground=""
        >
          <defs>
            <radialGradient id={groundId} cx="50%" cy="50%" r="50%">
              <stop offset="0%" stopColor="var(--g3d-ground, rgb(0 0 0 / 0.14))" />
              <stop offset="100%" stopColor="transparent" />
            </radialGradient>
          </defs>
          <ellipse cx="12" cy="21.2" rx="6.2" ry="1.3" fill={`url(#${groundId})`} stroke="none" />
        </svg>
      ) : null}
      <span ref={animateBody} data-face-body style={BODY_ORIGIN} className="absolute inset-0">
        <svg
          aria-hidden
          viewBox={GOAT_BOT_HEAD_VIEWBOX}
          fill="none"
          xmlns="http://www.w3.org/2000/svg"
          className="absolute inset-0 size-full!"
        >
          {!isFlat ? (
            <defs>
              {!customColor ? (
                <radialGradient id={domeId} cx="38%" cy="30%" r="68%" fx="36%" fy="26%">
                  <stop offset="0%" stopColor="var(--g3d-velvet-hi, #2B2D32)" />
                  <stop offset="48%" stopColor="var(--g3d-velvet-mid, #121316)" />
                  <stop offset="100%" stopColor="var(--g3d-velvet-core, #08090B)" />
                </radialGradient>
              ) : (
                <radialGradient id={customDomeId} cx="38%" cy="30%" r="68%" fx="36%" fy="26%">
                  <stop offset="0%" stopColor="#FFFFFF" stopOpacity="0.18" />
                  <stop offset="48%" stopColor="#FFFFFF" stopOpacity="0" />
                  <stop offset="100%" stopColor="#000000" stopOpacity="0.22" />
                </radialGradient>
              )}
              <radialGradient id={sheenId} cx="62%" cy="86%" r="54%">
                <stop offset="0%" stopColor="var(--g3d-sheen, rgb(255 255 255 / 0.06))" />
                <stop offset="100%" stopColor="transparent" />
              </radialGradient>
            </defs>
          ) : null}
          <path
            d={GOAT_BOT_UNIFIED_CONTOUR}
            fill={
              isFlat
                ? customColor
                  ? "currentColor"
                  : "var(--g3d-solid, #0B0C0E)"
                : customColor
                  ? "currentColor"
                  : `url(#${domeId})`
            }
            stroke="none"
            data-face-contour="unified"
          />
          {!isFlat && customColor ? (
            <path d={GOAT_BOT_UNIFIED_CONTOUR} fill={`url(#${customDomeId})`} stroke="none" />
          ) : null}
          {!isFlat ? <path d={GOAT_BOT_UNIFIED_CONTOUR} fill={`url(#${sheenId})`} stroke="none" /> : null}
          {art.sleepMark ? (
            <path
              d={GOAT_BOT_HEAD_SLEEP_MARK_PATH}
              stroke={sleepMarkColor}
              strokeWidth={GOAT_BOT_HEAD_SLEEP_MARK_STROKE_WIDTH}
              strokeLinecap="round"
              strokeLinejoin="round"
            />
          ) : null}
        </svg>
        <span
          ref={animateEyes}
          data-face-eyes
          style={{
            ...EYES_ORIGIN,
            color: eyeColor,
            ...(art.eyesOpacity !== undefined ? { opacity: art.eyesOpacity } : {}),
          }}
          className="absolute inset-0"
        >
          <span
            ref={animateLeftEye}
            data-face-eye="left"
            style={LEFT_EYE_ORIGIN}
            className="absolute inset-0"
          >
            <svg
              aria-hidden
              viewBox={GOAT_BOT_HEAD_VIEWBOX}
              fill="none"
              xmlns="http://www.w3.org/2000/svg"
              className="size-full!"
            >
              {art.left.fill === "" ? null : <path d={art.left.fill} fill={eyeColor} stroke="none" />}
              {art.left.stroke === "" ? null : (
                <path
                  d={art.left.stroke}
                  stroke={eyeColor}
                  strokeWidth={GOAT_BOT_HEAD_STROKE_WIDTH}
                  strokeLinecap="round"
                />
              )}
            </svg>
          </span>
          <span
            ref={animateRightEye}
            data-face-eye="right"
            style={RIGHT_EYE_ORIGIN}
            className="absolute inset-0"
          >
            <svg
              aria-hidden
              viewBox={GOAT_BOT_HEAD_VIEWBOX}
              fill="none"
              xmlns="http://www.w3.org/2000/svg"
              className="size-full!"
            >
              {art.right.fill === "" ? null : <path d={art.right.fill} fill={eyeColor} stroke="none" />}
              {art.right.stroke === "" ? null : (
                <path
                  d={art.right.stroke}
                  stroke={eyeColor}
                  strokeWidth={GOAT_BOT_HEAD_STROKE_WIDTH}
                  strokeLinecap="round"
                />
              )}
            </svg>
          </span>
          {art.accent ? (
            <svg
              aria-hidden
              viewBox={GOAT_BOT_HEAD_VIEWBOX}
              fill="none"
              xmlns="http://www.w3.org/2000/svg"
              className="pointer-events-none absolute inset-0 size-full!"
            >
              <path
                d={art.accent}
                stroke={eyeColor}
                strokeWidth={1.05}
                strokeLinecap="round"
                opacity={0.9}
              />
            </svg>
          ) : null}
        </span>
      </span>
    </span>
  );
}
