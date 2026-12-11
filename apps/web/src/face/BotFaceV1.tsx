// GOAT 2 seam (lane F, face engine; owner FACE FINAL, PRD goat2-design b794ff3 "얼굴 결정 최종"): one GOAT 1 face engine
// for every bot. The state is v1's (face.ts goatBotFace with its hold, faceHoldStep) from the bot's activity
// (faceShell.ts); the motion is v1's (faceMotion.ts keyframes on the eyes layer only, one moving face per page). The GOAT
// bot draws v1's own face (components/goatBot/GoatBotFace.tsx, lifted verbatim: GOAT_BOT_HEAD_PATH, its two short horns
// part of the silhouette). A member bot draws its packages/bot-face shape (no horns, tuft or snout) in the same 20-unit
// box with the same eyes, states and timings: GoatBotFace's markup (GoatBotFace.tsx:47-105) with the shape's body and
// v1's eye drawing at the shape's eye centres (faceArt.ts). No circle or plate behind any face. A waiting face carries
// GOAT 2's blue needs-you dot (structure/71 §5 colour, as in the owner's reference).
import type { GoatBotFaceInput } from "~/runtime-overrides/client-runtime/goatBot/index.ts";
import type { FaceMotion } from "@goat2/client/bot-face-motion";
import type { GoatBotFaceState } from "@goat2/client/bot-face-head";
import { goatBotRowReadingUntil } from "~/runtime-overrides/client-runtime/goatBot/index.ts";
import { botFacePhaseDelayMs, FACE_MOTION_RANK } from "@goat2/client/bot-face-motion";
import {
  GOAT_BOT_HEAD_SLEEP_MARK_PATH,
  GOAT_BOT_HEAD_SLEEP_MARK_STROKE_WIDTH,
  GOAT_BOT_HEAD_STROKE_WIDTH,
  GOAT_BOT_HEAD_VIEWBOX,
  goatBotFaceLabel,
} from "@goat2/client/bot-face-head";
import { normalizeBotAvatarCrop, resolveFaceColorHex, resolveFaceColorKey, SHAPES } from "@goat2/bot-face";
import { memo, useState } from "react";
import { useBotAvatarSrc } from "../bot-home/botAvatarApi.ts";
import { GoatBotFace } from "../components/goatBot/GoatBotFace";
import { cn } from "../lib/utils";
import { faceArt } from "./faceArt.ts";
import { MEMBER_BODY_TRANSFORM, memberBody, memberEyes, memberShapeId } from "./memberShapes.ts";
import { useDeadlinePassed, useGoatBotFaceMotion, useGoatBotFaceState } from "./useBotFace.ts";
import { botFaceInput } from "./faceShell.ts";
import type { Goat2SidebarCard } from "../sidebar/cardShell.ts";

/** The face spans 20 grid units, so one unit is 5% of the eyes layer's width (GoatBotFace.tsx:16-18). */
const PERCENT_PER_UNIT = 5;
const MEMBER_EYES_INK = "var(--goat2-bot-face-eyes, #FFFFFF)";
const NEEDS_YOU = "var(--goat2-accent-blue, #0169CC)";
const BODY_ORIGIN = { transformOrigin: "50% 62%" };

function cropBorderRadius(crop: string | null | undefined): string {
  const normalized = normalizeBotAvatarCrop(crop);
  if (normalized === "square") return "10%";
  if (normalized === "rounded") return "24%";
  return "9999px";
}

function isNeutralMainColor(color: string): boolean {
  const trimmed = color.trim().toLowerCase();
  return trimmed === "" || trimmed === "zinc" || trimmed === "#0169cc" || trimmed === "#18181b";
}

// The lifted GoatBotFace starts its eye animation from a ref callback made in render; memo keeps a re-render with the
// same state and motion from restarting it (the motion objects are faceMotion.ts constants).
const StillGoatBotFace = memo(GoatBotFace);

const MemberFace = memo(function MemberFace({
  shape,
  color,
  state,
  motion,
  phaseDelayMs = 0,
}: {
  readonly shape: string;
  readonly color: string;
  readonly state: GoatBotFaceState;
  readonly motion: FaceMotion | null;
  readonly phaseDelayMs?: number | undefined;
}) {
  // Fade only on a change, never when the face first appears.
  const [firstState] = useState(state);
  const [changed, setChanged] = useState(false);
  if (!changed && state !== firstState) setChanged(true);
  const id = memberShapeId(shape);
  const eyesAt = memberEyes(id);
  const art = faceArt(state, eyesAt);
  const origin = { transformOrigin: `${(((eyesAt.left + eyesAt.right) / 2 - 2) / 20) * 100}% ${((eyesAt.y - 2) / 20) * 100}%` };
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
    <span key={state} data-face={state} className={cn("relative inline-block size-full", changed && "transition-opacity duration-150 starting:opacity-0 motion-reduce:transition-none")}>
      <span ref={animateBody} data-face-body style={BODY_ORIGIN} className="absolute inset-0">
        <svg aria-hidden viewBox={GOAT_BOT_HEAD_VIEWBOX} fill="none" xmlns="http://www.w3.org/2000/svg" className="absolute inset-0 size-full!" overflow="visible">
          <path d={memberBody(id)} transform={MEMBER_BODY_TRANSFORM} fill={color} data-part="body" />
          {art.sleepMark ? (
            <path d={GOAT_BOT_HEAD_SLEEP_MARK_PATH} stroke={color} strokeWidth={GOAT_BOT_HEAD_SLEEP_MARK_STROKE_WIDTH} strokeLinecap="round" strokeLinejoin="round" />
          ) : null}
        </svg>
        <span ref={animateEyes} data-face-eyes style={origin} className="absolute inset-0">
          <svg aria-hidden viewBox={GOAT_BOT_HEAD_VIEWBOX} fill="none" xmlns="http://www.w3.org/2000/svg" className="size-full!">
            {art.eyes === "" ? null : <path d={art.eyes} fill={MEMBER_EYES_INK} />}
            {art.strokes === "" ? null : <path d={art.strokes} stroke={MEMBER_EYES_INK} strokeWidth={GOAT_BOT_HEAD_STROKE_WIDTH} strokeLinecap="round" />}
            {art.accent ? <path d={art.accent} stroke={MEMBER_EYES_INK} strokeWidth={1.05} strokeLinecap="round" opacity={0.9} /> : null}
          </svg>
        </span>
      </span>
    </span>
  );
});

export type BotFacePlace = keyof typeof FACE_MOTION_RANK;

interface FaceLook {
  readonly shape: string;
  readonly color: string;
  readonly imageUrl?: string | null | undefined;
  readonly imageCrop?: string | null | undefined;
  /** The GOAT bot (role main) defaults to the GOAT head when shape is "goat", or renders a chosen shape/image. */
  readonly main: boolean;
  readonly size: number;
  /** Where the face sits: the page's one moving face goes to the header first, then a list, then the rail. */
  readonly place: BotFacePlace;
  /** The bot's name, said with what the face shows. */
  readonly title?: string | undefined;
  /** Stable per-bot seed for deterministic animation phase & variant variety. */
  readonly seed?: string | null | undefined;
  /** Live preview mode (Face Picker / Gallery): animates when visible & reduced motion is off. */
  readonly alwaysAnimate?: boolean | undefined;
  /** Owning machine ID when rendering a remote machine's bot avatar over Pen 2. */
  readonly machineId?: string | null | undefined;
}

export function BotFaceV1(props: FaceLook & { readonly input: GoatBotFaceInput; readonly readingSince?: number | null; readonly workSince?: number | null }) {
  const state = useGoatBotFaceState(props.input);
  // Which work started last decides which of several working faces moves (v1 useGoatBotFace.ts:96-103).
  const since = state === "reading" && props.readingSince != null ? props.readingSince : (props.workSince ?? null);
  return (
    <BotFaceDrawing
      shape={props.shape}
      color={props.color}
      imageUrl={props.imageUrl}
      imageCrop={props.imageCrop}
      main={props.main}
      size={props.size}
      place={props.place}
      title={props.title}
      seed={props.seed}
      alwaysAnimate={props.alwaysAnimate}
      machineId={props.machineId}
      state={state}
      since={since}
    />
  );
}

/** A face in a given state (the face gallery, the new-bot preview): drawing and motion, no data behind it. */
export const BotFaceDrawing = memo(function BotFaceDrawing(props: FaceLook & { readonly state: GoatBotFaceState; readonly since?: number | null }) {
  const { state } = props;
  const seed = props.seed ?? `${props.shape}:${props.color}`;
  const resolvedImage = useBotAvatarSrc(props.imageUrl, props.machineId);
  const [failedImage, setFailedImage] = useState<string | null>(null);
  const showCustomImage = resolvedImage !== null && failedImage !== resolvedImage;
  const { watch, motion } = useGoatBotFaceMotion(
    showCustomImage ? undefined : state,
    { rank: FACE_MOTION_RANK[props.place], since: props.since ?? null },
    { seed, alwaysAnimate: props.alwaysAnimate },
  );
  const said = goatBotFaceLabel(state);
  const label = props.title ? (said ? `${props.title}, ${said}` : props.title) : said;
  const hex = resolveFaceColorHex(props.color);
  const drawGoatHead = props.shape === "goat" || (props.main && !Object.hasOwn(SHAPES, props.shape));
  const goatColor = drawGoatHead
    ? (isNeutralMainColor(props.color) && resolveFaceColorKey(props.color) !== "goat"
      ? "color-mix(in srgb, var(--foreground) 82%, transparent)"
      : hex)
    : undefined;
  const phaseDelayMs = motion ? botFacePhaseDelayMs(seed, motion.cycleMs) : 0;
  return (
    <span
      data-v1=""
      data-bot-face={state}
      data-bot-avatar-image={showCustomImage ? "true" : undefined}
      ref={watch}
      role={label ? "img" : undefined}
      aria-label={label ?? undefined}
      aria-hidden={label ? undefined : true}
      style={{
        display: "inline-block",
        position: "relative",
        flexShrink: 0,
        width: props.size,
        height: props.size,
        color: goatColor,
      }}
    >
      {showCustomImage ? (
        <img
          src={resolvedImage}
          alt=""
          aria-hidden="true"
          referrerPolicy="no-referrer"
          draggable={false}
          onError={() => setFailedImage(resolvedImage)}
          style={{
            display: "block",
            width: "100%",
            height: "100%",
            objectFit: "cover",
            borderRadius: cropBorderRadius(props.imageCrop),
            opacity: state === "sleeping" ? 0.68 : 1,
          }}
        />
      ) : drawGoatHead ? (
        <StillGoatBotFace state={state} motion={motion} phaseDelayMs={phaseDelayMs} className="size-full" />
      ) : (
        <MemberFace shape={props.shape} color={hex} state={state} motion={motion} phaseDelayMs={phaseDelayMs} />
      )}
      {state === "waiting" ? (
        <svg aria-hidden viewBox={GOAT_BOT_HEAD_VIEWBOX} className="absolute inset-0 size-full!" overflow="visible" data-needs-you-dot="">
          <circle cx="20.2" cy="5.2" r="1.7" fill={NEEDS_YOU} stroke="var(--goat2-surface, #FFFFFF)" strokeWidth="0.8" />
        </svg>
      ) : null}
    </span>
  );
});

// GOAT 2 bot faces from v1's face engine (lane F; owner FACE FINAL): the bot's session card, its workers and what waits on
// the person become v1's face input (face/faceShell.ts). A queued card is the person's message waiting for the bot, which
// v1 shows as reading until GOAT_BOT_READING_LIMIT_MS (v1 goatBotRowFaceSignals, face.ts:94-120); the card's time stands in
// for the message time. v1 ranks working faces by the run's start, which never changes during the run; a card carries no
// start, and its time moves with every log line, so the face holds the first time it saw while the work goes on.
function useHeldSince(active: boolean, at: number | null): number | null {
  const [held, setHeld] = useState<number | null>(null);
  if (active && held === null && at !== null) setHeld(at);
  if (!active && held !== null) setHeld(null);
  return active ? (held ?? at) : null;
}

export function V1BotFaceForCards(props: {
  readonly face: { readonly shape: string; readonly color: string; readonly imageUrl?: string | null | undefined; readonly imageCrop?: string | null | undefined };
  readonly main: boolean;
  readonly size: number;
  readonly place: BotFacePlace;
  readonly card: Goat2SidebarCard | null;
  readonly workers: ReadonlyArray<Goat2SidebarCard>;
  readonly waitingCount: number;
  readonly reading?: boolean;
  readonly title?: string;
  readonly seed?: string | null | undefined;
  readonly machineId?: string | null | undefined;
}) {
  const cardAt = props.card ? Date.parse(props.card.updatedAt) : Number.NaN;
  const queuedAt = props.card?.status === "queued" ? props.card.updatedAt : null;
  const readingUntil = queuedAt === null ? null : goatBotRowReadingUntil({ waitingCount: 0, latest: { at: queuedAt, author: "person" } });
  const readingEnded = useDeadlinePassed(readingUntil);
  const queuedReading = readingUntil !== null && !readingEnded;
  const input = botFaceInput(props.card, props.workers, props.waitingCount, (props.reading ?? false) || queuedReading);
  const readingSince = queuedReading && Number.isFinite(cardAt) ? cardAt : null;
  const runSince = useHeldSince(props.card?.status === "running", Number.isFinite(cardAt) ? cardAt : null);
  const taskSince = useHeldSince((input.tasks?.active ?? 0) > 0, input.tasks?.activeSince ?? null);
  return (
    <BotFaceV1
      shape={props.face.shape}
      color={props.face.color}
      imageUrl={props.face.imageUrl}
      imageCrop={props.face.imageCrop}
      main={props.main}
      size={props.size}
      place={props.place}
      input={input}
      title={props.title}
      seed={props.seed}
      machineId={props.machineId}
      readingSince={readingSince}
      workSince={taskSince ?? runSince}
    />
  );
}
