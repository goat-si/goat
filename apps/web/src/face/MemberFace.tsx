// A member bot's still face: its shape in its colour, with the eyes every bot shares.
import type { GoatBotFaceState } from "@goat2/client/bot-face-head";
import { useId } from "react";

import { EdgeLight, isNearBlack } from "./edgeLight.tsx";
import { MEMBER_BODY_TRANSFORM, memberBody, memberEyes, memberShapeId } from "./memberShapes.ts";
import { MEMBER_SLEEP } from "./sleepArt.ts";
import { goatBotSplitEyeArt } from "@goat2/client/bot-face-head";
import { FLAT_MAX_PX, SleepingEyes, StillEyes, StillFace } from "./StillFace.tsx";

const INK = "var(--goat2-bot-face-eyes, #FFFFFF)";
const HIGHLIGHT = "var(--g3d-member-highlight, rgb(255 255 255))";
const SHADE = "var(--g3d-member-shade, rgb(0 0 0))";

export function MemberFace({ shape, color, state, size }: {
  readonly shape: string;
  readonly color: string;
  readonly state: GoatBotFaceState;
  readonly size: number;
}) {
  const uid = useId();
  const id = memberShapeId(shape);
  const centres = memberEyes(id, state);
  const body = memberBody(id);
  const flat = size <= FLAT_MAX_PX;
  const [head, leftLid, rightLid, nod] = MEMBER_SLEEP[id];
  const asleep = state === "sleeping";
  const edge = isNearBlack(color) ? <EdgeLight id={`${uid}-edge`} /> : null;
  return (
    <StillFace
      state={state}
      size={size}
      groundId={`${uid}-ground`}
      groundY={21}
      groundRadii={[6, 1.25]}
      className="size-full"
      defs={flat ? edge : (
        <>
          {edge}
          <radialGradient id={`${uid}-dome`} cx="38%" cy="30%" r="68%" fx="36%" fy="26%">
            <stop offset="0%" stopColor={HIGHLIGHT} stopOpacity="0.2" />
            <stop offset="48%" stopColor={HIGHLIGHT} stopOpacity="0" />
            <stop offset="100%" stopColor={SHADE} stopOpacity="0.22" />
          </radialGradient>
          <radialGradient id={`${uid}-sheen`} cx="62%" cy="86%" r="54%">
            <stop offset="0%" stopColor={HIGHLIGHT} stopOpacity="0.1" />
            <stop offset="100%" stopColor={HIGHLIGHT} stopOpacity="0" />
          </radialGradient>
        </>
      )}
    >
      <g transform={asleep ? `matrix(${head})` : undefined}>
        <g transform={asleep ? `matrix(${nod}) ${MEMBER_BODY_TRANSFORM}` : MEMBER_BODY_TRANSFORM}>
          <path d={body} fill={color} data-part="body" />
          {flat ? null : (
            <>
              <path d={body} fill={`url(#${uid}-dome)`} />
              <path d={body} fill={`url(#${uid}-sheen)`} />
            </>
          )}
          {edge === null ? null : <path d={body} fill={`url(#${uid}-edge)`} />}
        </g>
        {state === "sleeping"
          ? <SleepingEyes lids={[leftLid, rightLid]} ink={INK} />
          : <StillEyes art={goatBotSplitEyeArt(state, centres)} ink={INK} />}
      </g>
    </StillFace>
  );
}
