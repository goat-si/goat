// The parts of a still face that GOAT and the member shapes share: the box, the ground shadow and the eyes. A still face
// is one plain SVG with no layers of its own and no engine. The canvas of the one moving face (liveFace.ts) covers it.
import type { GoatBotFaceState, GoatBotSplitEyeArt } from "@goat2/client/bot-face-head";
import { GOAT_BOT_HEAD_STROKE_WIDTH, GOAT_BOT_HEAD_VIEWBOX } from "@goat2/client/bot-face-head";
import type { ReactNode } from "react";

import { cn } from "../lib/utils";
import { SLEEP_LID, SLEEP_LID_WIDTH } from "./sleepArt.ts";

/** One flat colour up to this size. */
export const FLAT_MAX_PX = 20;
/** From this size a face stands on a soft shadow and takes touch. */
export const HERO_MIN_PX = 56;

export function StillFace({ state, size, groundId, groundY, groundRadii, defs, className, children }: {
  readonly state: GoatBotFaceState;
  readonly size: number;
  readonly groundId: string;
  readonly groundY: number;
  readonly groundRadii: readonly [number, number];
  readonly defs: ReactNode;
  readonly className?: string | undefined;
  readonly children: ReactNode;
}) {
  const hero = size >= HERO_MIN_PX;
  return (
    <span data-face={state} data-face-tier={size <= FLAT_MAX_PX ? "solid" : hero ? "hero" : "velvet"} className={cn("relative inline-block", className)}>
      {/* ! beats icon-size rules such as the rail's [&_svg]:size-5. */}
      <svg aria-hidden viewBox={GOAT_BOT_HEAD_VIEWBOX} fill="none" xmlns="http://www.w3.org/2000/svg" className="absolute inset-0 size-full!" overflow="visible">
        {defs === null && !hero ? null : (
          <defs>
            {defs}
            {hero ? (
              <radialGradient id={groundId}>
                <stop offset="0%" stopColor="var(--g3d-ground, rgb(0 0 0 / 0.14))" />
                <stop offset="100%" stopColor="transparent" />
              </radialGradient>
            ) : null}
          </defs>
        )}
        {hero ? <ellipse cx="12" cy={groundY} rx={groundRadii[0]} ry={groundRadii[1]} fill={`url(#${groundId})`} data-face-ground="" /> : null}
        {children}
      </svg>
    </span>
  );
}

export function StillEyes({ art, ink }: { readonly art: GoatBotSplitEyeArt; readonly ink: string }) {
  const { left, right, accent, eyesOpacity } = art;
  return (
    <g data-face-eyes="" opacity={eyesOpacity} stroke={ink} strokeLinecap="round">
      {left.fill + right.fill === "" ? null : <path d={left.fill + right.fill} fill={ink} stroke="none" />}
      {left.stroke + right.stroke === "" ? null : <path d={left.stroke + right.stroke} strokeWidth={GOAT_BOT_HEAD_STROKE_WIDTH} />}
      {accent === undefined ? null : <path d={accent} strokeWidth={1.05} opacity={0.9} />}
    </g>
  );
}

/** Two closed lids that curve down, each the shared line under an SVG matrix or an outline of its own. */
export function SleepingEyes({ lids, ink }: { readonly lids: readonly [string, string]; readonly ink: string }) {
  return (
    <g data-face-eyes="" stroke={ink} strokeWidth={SLEEP_LID_WIDTH} strokeLinecap="round">
      {lids.map((lid) => lid.startsWith("M")
        ? <path key={lid} d={lid} fill={ink} stroke="none" />
        : <path key={lid} d={SLEEP_LID} transform={`matrix(${lid})`} />)}
    </g>
  );
}
