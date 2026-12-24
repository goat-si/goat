// GOAT's still head: obsidian in light, porcelain in dark, or the person's colour (docs/MOTION.md sections 1 and 2).
import { GOAT_BOT_UNIFIED_CONTOUR, goatBotSplitEyeArt, type GoatBotFaceState } from "@goat2/client/bot-face-head";
import { useId } from "react";

import { EdgeLight } from "../../face/edgeLight.tsx";
import { FLAT_MAX_PX, SleepingEyes, StillEyes, StillFace } from "../../face/StillFace.tsx";
import { GOAT_SLEEP, GOAT_SLEEP_BODY } from "../../face/sleepArt.ts";

/** The light on the head and the sheen under it, in face units, so every pose of the head gets the same ones. */
const DOME = { gradientUnits: "userSpaceOnUse", cx: 0, cy: 0, r: 1, fx: -0.03, fy: -0.06, gradientTransform: "translate(9.75 8.55) scale(12.7 11.2)" } as const;
const SHEEN = { gradientUnits: "userSpaceOnUse", cx: 0, cy: 0, r: 1, gradientTransform: "translate(14.22 17.79) scale(9.99 8.91)" } as const;
/** The edge light lies on the head, and the horns and ears beyond it get all of it. */
const EDGE = "translate(12 13) scale(6.5 7.1)";

export function GoatBotFace({ state, size = 32, customColor = false, nearBlack = false, className }: {
  readonly state: GoatBotFaceState;
  readonly size?: number | undefined;
  /** True when the person picked a colour. It arrives as currentColor. */
  readonly customColor?: boolean | undefined;
  /** True when that colour needs light on its edge to stand out from a dark page. */
  readonly nearBlack?: boolean | undefined;
  readonly className?: string;
}) {
  const uid = useId();
  const flat = size <= FLAT_MAX_PX;
  const edge = nearBlack ? <EdgeLight id={`${uid}-edge`} box={EDGE} /> : null;
  const asleep = state === "sleeping";
  const contour = asleep ? GOAT_SLEEP_BODY : GOAT_BOT_UNIFIED_CONTOUR;
  const ink = customColor ? "#FFFFFF" : "var(--g3d-eye, #FFFFFF)";
  const fill = customColor ? "currentColor" : flat ? "var(--g3d-solid, #0B0C0E)" : `url(#${uid}-dome)`;
  return (
    <StillFace
      state={state}
      size={size}
      groundId={`${uid}-ground`}
      groundY={21.2}
      groundRadii={[6.2, 1.3]}
      className={className}
      defs={flat ? edge : (
        <>
          {edge}
          <radialGradient id={`${uid}-dome`} {...DOME}>
            {customColor ? (
              <>
                <stop offset="0%" stopColor="#FFFFFF" stopOpacity="0.18" />
                <stop offset="48%" stopColor="#FFFFFF" stopOpacity="0" />
                <stop offset="100%" stopColor="#000000" stopOpacity="0.22" />
              </>
            ) : (
              <>
                <stop offset="0%" stopColor="var(--g3d-velvet-hi, #2B2D32)" />
                <stop offset="48%" stopColor="var(--g3d-velvet-mid, #121316)" />
                <stop offset="100%" stopColor="var(--g3d-velvet-core, #08090B)" />
              </>
            )}
          </radialGradient>
          <radialGradient id={`${uid}-sheen`} {...SHEEN}>
            <stop offset="0%" stopColor="var(--g3d-sheen, rgb(255 255 255 / 0.06))" />
            <stop offset="100%" stopColor="transparent" />
          </radialGradient>
        </>
      )}
    >
      <g transform={asleep ? `matrix(${GOAT_SLEEP[0]})` : undefined}>
        <path d={contour} fill={fill} data-face-contour="unified" />
        {!flat && customColor ? <path d={contour} fill={`url(#${uid}-dome)`} /> : null}
        {flat ? null : <path d={contour} fill={`url(#${uid}-sheen)`} />}
        {edge === null ? null : <path d={contour} fill={`url(#${uid}-edge)`} />}
        {asleep
          ? <SleepingEyes lids={[GOAT_SLEEP[1], GOAT_SLEEP[2]]} ink={ink} />
          : <StillEyes art={goatBotSplitEyeArt(state)} ink={ink} />}
      </g>
    </StillFace>
  );
}
