import {
  GOAT_BOT_HEAD_EYES_ORIGIN,
  GOAT_BOT_HEAD_PATH,
  GOAT_BOT_HEAD_SLEEP_MARK_PATH,
  GOAT_BOT_HEAD_SLEEP_MARK_STROKE_WIDTH,
  GOAT_BOT_HEAD_STROKE_WIDTH,
  GOAT_BOT_HEAD_VIEWBOX,
  goatBotHeadArt,
  type GoatBotFaceState,
} from "@goat2/client/bot-face-head";
import type { FaceMotion } from "@goat2/client/bot-face-motion";
import { useState } from "react";

import { cn } from "~/lib/utils";

/** The face spans 20 grid units, so one unit is 5% of the eyes layer's width. */
// Both layers fill the face box; ! beats icon-size rules such as the rail's [&_svg]:size-5.
const PERCENT_PER_UNIT = 5;
const EYES_ORIGIN = { transformOrigin: GOAT_BOT_HEAD_EYES_ORIGIN };
const BODY_ORIGIN = { transformOrigin: "50% 62%" };

/**
 * The bot's solid head in the current ink, with eyes in the eye colour that show what the bot is
 * doing. Both head and eyes are their own compositor-only layers (`transform` only, zero filter or
 * paint churn).
 */
export function GoatBotFace({
  state,
  motion = null,
  phaseDelayMs = 0,
  className,
}: {
  readonly state: GoatBotFaceState;
  /** The eye and body motion this face runs now; null holds it still. */
  readonly motion?: FaceMotion | null;
  /** Optional negative start delay in ms so multiple faces stay naturally out of phase. */
  readonly phaseDelayMs?: number | undefined;
  readonly className?: string;
}) {
  // Fade only on a change, never when the face first appears.
  const [firstState] = useState(state);
  const [changed, setChanged] = useState(false);
  if (!changed && state !== firstState) setChanged(true);
  const art = goatBotHeadArt(state);
  const delay = phaseDelayMs > 0 && motion ? -(phaseDelayMs % motion.cycleMs) : 0;
  const animateBody = (body: HTMLSpanElement | null) => {
    if (body === null || motion === null || !motion.bodyFrames || motion.bodyFrames.length < 2) return;
    const animation = body.animate(
      motion.bodyFrames.map((frame) => ({
        offset: frame.at,
        transform: `translate3d(${frame.tx * PERCENT_PER_UNIT}%, ${frame.ty * PERCENT_PER_UNIT}%, 0) rotate(${frame.rotateDeg}deg) scale(${frame.scaleX}, ${frame.scaleY})`,
      })),
      { duration: motion.cycleMs, delay, iterations: Infinity, easing: "ease-in-out" },
    );
    return () => animation.cancel();
  };
  const animateEyes = (eyes: HTMLSpanElement | null) => {
    if (eyes === null || motion === null) return;
    const animation = eyes.animate(
      motion.frames.map((frame) => ({
        offset: frame.at,
        transform: `translate3d(${frame.x * PERCENT_PER_UNIT}%, ${(frame.y ?? 0) * PERCENT_PER_UNIT}%, 0) scaleY(${frame.scaleY})`,
      })),
      { duration: motion.cycleMs, delay, iterations: Infinity, easing: "linear" },
    );
    return () => animation.cancel();
  };
  return (
    <span
      key={state}
      data-face={state}
      className={cn(
        "relative inline-block",
        changed &&
          "transition-opacity duration-150 starting:opacity-0 motion-reduce:transition-none",
        className,
      )}
    >
      <span ref={animateBody} data-face-body style={BODY_ORIGIN} className="absolute inset-0">
        <svg
          aria-hidden
          viewBox={GOAT_BOT_HEAD_VIEWBOX}
          fill="none"
          xmlns="http://www.w3.org/2000/svg"
          className="absolute inset-0 size-full!"
        >
          <path d={GOAT_BOT_HEAD_PATH} fill="currentColor" />
          {art.sleepMark ? (
            <path
              d={GOAT_BOT_HEAD_SLEEP_MARK_PATH}
              stroke="currentColor"
              strokeWidth={GOAT_BOT_HEAD_SLEEP_MARK_STROKE_WIDTH}
              strokeLinecap="round"
              strokeLinejoin="round"
            />
          ) : null}
        </svg>
        <span
          ref={animateEyes}
          data-face-eyes
          style={EYES_ORIGIN}
          className="absolute inset-0 text-goat-face-eyes"
        >
          <svg
            aria-hidden
            viewBox={GOAT_BOT_HEAD_VIEWBOX}
            fill="none"
            xmlns="http://www.w3.org/2000/svg"
            className="size-full!"
          >
            {art.eyes === "" ? null : <path d={art.eyes} fill="currentColor" />}
            {art.strokes === "" ? null : (
              <path
                d={art.strokes}
                stroke="currentColor"
                strokeWidth={GOAT_BOT_HEAD_STROKE_WIDTH}
                strokeLinecap="round"
              />
            )}
            {art.accent ? (
              <path
                d={art.accent}
                stroke="currentColor"
                strokeWidth={1.05}
                strokeLinecap="round"
                opacity={0.9}
              />
            ) : null}
          </svg>
        </span>
      </span>
    </span>
  );
}
