// GOAT 2 seam (lane F -> Phase 13-14 Recessed Precision): unified 3D obsidian/porcelain GOAT Bot &
// borderless velvet-dome member bots with independent left/right spherical eye projection compositor layers,
// single-owner WAAPI arbiter (<= 1 moving face/runtime screen), zero medallion backing, 0px outer stroke.
import type { GoatBotFaceInput } from "@goat2/client/runtime/goatBot/face";
import type { FaceMotion } from "@goat2/client/bot-face-motion";
import type { GoatBotFaceState } from "@goat2/client/bot-face-head";
import { goatBotRowReadingUntil } from "@goat2/client/runtime/goatBot/face";
import {
  botFacePhaseDelayMs,
  FACE_MOTION_RANK,
  projectSphericalEyes,
} from "@goat2/client/bot-face-motion";
import {
  GOAT_BOT_HEAD_SLEEP_MARK_PATH,
  GOAT_BOT_HEAD_SLEEP_MARK_STROKE_WIDTH,
  GOAT_BOT_HEAD_STROKE_WIDTH,
  GOAT_BOT_HEAD_VIEWBOX,
  goatBotFaceLabel,
} from "@goat2/client/bot-face-head";
import { isNeutralMainFaceColor, normalizeBotAvatarCrop, resolveFaceColorHex, resolveFaceColorKey, SHAPES } from "@goat2/bot-face";
import { memo, useId, useState, useSyncExternalStore } from "react";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { useBotAvatarSrc } from "../bot-home/botAvatarApi.ts";
import { GoatBotFace } from "../components/goatBot/GoatBotFace";
import { cn } from "../lib/utils";
import "./botFace3d.css";
import { faceSplitEyeArt } from "./faceArt.ts";
import { MEMBER_BODY_TRANSFORM, memberBody, memberEyes, memberShapeId } from "./memberShapes.ts";
import { useDeadlinePassed } from "../hooks/useDeadline.ts";
import { useGoatBotFaceMotion, useGoatBotFaceState } from "./useBotFace.ts";
import { botFaceInput } from "./faceShell.ts";
import type { Goat2SidebarCard } from "../sidebar/cardShell.ts";

/** The face spans 20 grid units, so one unit is 5% of the eyes layer's width (GoatBotFace.tsx:16-18). */
const PERCENT_PER_UNIT = 5;
const MEMBER_EYES_INK = "var(--goat2-bot-face-eyes, #FFFFFF)";
const NEEDS_YOU = "var(--signal-needs, var(--goat2-accent-blue, #115EA6))";
const BODY_ORIGIN = { transformOrigin: "50% 60%" };
const noSubscribe = () => () => {};

function cropBorderRadius(crop: string | null | undefined): string {
  const normalized = normalizeBotAvatarCrop(crop);
  if (normalized === "square") return "10%";
  if (normalized === "rounded") return "24%";
  return "9999px";
}

// The lifted GoatBotFace starts its eye animation from a ref callback made in render; memo keeps a re-render with the
// same state and motion from restarting it (the motion objects are faceMotion.ts constants).
const StillGoatBotFace = memo(GoatBotFace);

const MemberFace = memo(function MemberFace({
  shape,
  color,
  state,
  motion,
  size,
  phaseDelayMs = 0,
}: {
  readonly shape: string;
  readonly color: string;
  readonly state: GoatBotFaceState;
  readonly motion: FaceMotion | null;
  readonly size: number;
  readonly phaseDelayMs?: number | undefined;
}) {
  // Fade only on a change, never when the face first appears.
  const [firstState] = useState(state);
  const [changed, setChanged] = useState(false);
  if (!changed && state !== firstState) setChanged(true);

  const uid = useId();
  const domeId = `${uid}-mdome`;
  const sheenId = `${uid}-msheen`;
  const groundId = `${uid}-mground`;

  const id = memberShapeId(shape);
  const eyesAt = memberEyes(id);
  const art = faceSplitEyeArt(state, eyesAt);
  const isFlat = size <= 20;
  const showGround = size >= 56;
  const halfSep = Math.max(0.5, (eyesAt.right - eyesAt.left) / 2);

  const origin = { transformOrigin: `${(((eyesAt.left + eyesAt.right) / 2 - 2) / 20) * 100}% ${((eyesAt.y - 2) / 20) * 100}%` };
  const leftOrigin = { transformOrigin: `${((eyesAt.left - 2) / 20) * 100}% ${((eyesAt.y - 2) / 20) * 100}%` };
  const rightOrigin = { transformOrigin: `${((eyesAt.right - 2) / 20) * 100}% ${((eyesAt.y - 2) / 20) * 100}%` };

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
        const proj = frame.yawDeg !== undefined ? projectSphericalEyes(frame.yawDeg, halfSep) : null;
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
    if (body === null || timingBase === null || !motion?.bodyFrames || motion.bodyFrames.length < 2) return;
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

  const bodyPath = memberBody(id);

  return (
    <span
      key={state}
      data-face={state}
      data-face-tier={isFlat ? "solid" : showGround ? "hero" : "velvet"}
      className={cn("relative inline-block size-full", changed && "transition-opacity duration-150 starting:opacity-0 motion-reduce:transition-none")}
    >
      {showGround ? (
        <svg aria-hidden viewBox={GOAT_BOT_HEAD_VIEWBOX} fill="none" xmlns="http://www.w3.org/2000/svg" className="pointer-events-none absolute inset-0 size-full!" overflow="visible" data-face-ground="">
          <defs>
            <radialGradient id={groundId} cx="50%" cy="50%" r="50%">
              <stop offset="0%" stopColor="var(--g3d-ground, rgb(0 0 0 / 0.14))" />
              <stop offset="100%" stopColor="transparent" />
            </radialGradient>
          </defs>
          <ellipse cx="12" cy="21" rx="6.0" ry="1.25" fill={`url(#${groundId})`} stroke="none" />
        </svg>
      ) : null}
      <span ref={animateBody} data-face-body style={BODY_ORIGIN} className="absolute inset-0">
        <svg aria-hidden viewBox={GOAT_BOT_HEAD_VIEWBOX} fill="none" xmlns="http://www.w3.org/2000/svg" className="absolute inset-0 size-full!" overflow="visible">
          {!isFlat ? (
            <defs>
              <radialGradient id={domeId} cx="38%" cy="30%" r="68%" fx="36%" fy="26%">
                <stop offset="0%" stopColor="var(--g3d-member-highlight, rgb(255 255 255))" stopOpacity="0.2" />
                <stop offset="48%" stopColor="var(--g3d-member-highlight, rgb(255 255 255))" stopOpacity="0" />
                <stop offset="100%" stopColor="var(--g3d-member-shade, rgb(0 0 0))" stopOpacity="0.22" />
              </radialGradient>
              <radialGradient id={sheenId} cx="62%" cy="86%" r="54%">
                <stop offset="0%" stopColor="var(--g3d-member-highlight, rgb(255 255 255))" stopOpacity="0.1" />
                <stop offset="100%" stopColor="var(--g3d-member-highlight, rgb(255 255 255))" stopOpacity="0" />
              </radialGradient>
            </defs>
          ) : null}
          <path d={bodyPath} transform={MEMBER_BODY_TRANSFORM} fill={color} stroke="none" data-part="body" />
          {!isFlat ? (
            <>
              <path d={bodyPath} transform={MEMBER_BODY_TRANSFORM} fill={`url(#${domeId})`} stroke="none" data-part="velvet-dome" />
              <path d={bodyPath} transform={MEMBER_BODY_TRANSFORM} fill={`url(#${sheenId})`} stroke="none" data-part="velvet-sheen" />
            </>
          ) : null}
          {art.sleepMark ? (
            <path d={GOAT_BOT_HEAD_SLEEP_MARK_PATH} stroke={color} strokeWidth={GOAT_BOT_HEAD_SLEEP_MARK_STROKE_WIDTH} strokeLinecap="round" strokeLinejoin="round" />
          ) : null}
        </svg>
        <span
          ref={animateEyes}
          data-face-eyes
          style={{
            ...origin,
            ...(art.eyesOpacity !== undefined ? { opacity: art.eyesOpacity } : {}),
          }}
          className="absolute inset-0"
        >
          <span ref={animateLeftEye} data-face-eye="left" style={leftOrigin} className="absolute inset-0">
            <svg aria-hidden viewBox={GOAT_BOT_HEAD_VIEWBOX} fill="none" xmlns="http://www.w3.org/2000/svg" className="size-full!">
              {art.left.fill === "" ? null : <path d={art.left.fill} fill={MEMBER_EYES_INK} stroke="none" />}
              {art.left.stroke === "" ? null : <path d={art.left.stroke} stroke={MEMBER_EYES_INK} strokeWidth={GOAT_BOT_HEAD_STROKE_WIDTH} strokeLinecap="round" />}
            </svg>
          </span>
          <span ref={animateRightEye} data-face-eye="right" style={rightOrigin} className="absolute inset-0">
            <svg aria-hidden viewBox={GOAT_BOT_HEAD_VIEWBOX} fill="none" xmlns="http://www.w3.org/2000/svg" className="size-full!">
              {art.right.fill === "" ? null : <path d={art.right.fill} fill={MEMBER_EYES_INK} stroke="none" />}
              {art.right.stroke === "" ? null : <path d={art.right.stroke} stroke={MEMBER_EYES_INK} strokeWidth={GOAT_BOT_HEAD_STROKE_WIDTH} strokeLinecap="round" />}
            </svg>
          </span>
          {art.accent ? (
            <svg aria-hidden viewBox={GOAT_BOT_HEAD_VIEWBOX} fill="none" xmlns="http://www.w3.org/2000/svg" className="pointer-events-none absolute inset-0 size-full!">
              <path d={art.accent} stroke={MEMBER_EYES_INK} strokeWidth={1.05} strokeLinecap="round" opacity={0.9} />
            </svg>
          ) : null}
        </span>
      </span>
    </span>
  );
});

export type BotFacePlace = keyof typeof FACE_MOTION_RANK;

/**
 * A bot's face held still: the same art with no motion, observer or timer, for cards, menu rows and chips where many
 * faces can be on screen beside the page's one moving face. The name next to it says who it is, so it is decorative.
 */
export const StillBotFace = memo(function StillBotFace(props: {
  readonly face: { readonly shape: string; readonly color: string; readonly imageUrl?: string | null | undefined; readonly imageCrop?: string | null | undefined };
  readonly main: boolean;
  readonly size: number;
  readonly machineId?: string | null | undefined;
  readonly className?: string | undefined;
}) {
  const { shape, color, imageUrl, imageCrop } = props.face;
  const image = useBotAvatarSrc(imageUrl, props.machineId);
  const [failedImage, setFailedImage] = useState<string | null>(null);
  const goatHead = shape === "goat" || (props.main && !Object.hasOwn(SHAPES, shape));
  const neutral = isNeutralMainFaceColor(color) && resolveFaceColorKey(color) !== "goat";
  const hex = resolveFaceColorHex(color);
  return (
    <span
      aria-hidden
      data-v1=""
      data-still-bot-face=""
      className={cn("relative inline-block shrink-0", props.className)}
      style={{ width: props.size, height: props.size, ...(goatHead && !neutral ? { color: hex } : {}) }}
    >
      {image !== null && failedImage !== image ? (
        <img
          src={image}
          alt=""
          referrerPolicy="no-referrer"
          draggable={false}
          onError={() => setFailedImage(image)}
          className="block size-full object-cover"
          style={{ borderRadius: cropBorderRadius(imageCrop) }}
        />
      ) : goatHead ? (
        <StillGoatBotFace state="idle" size={props.size} customColor={!neutral} className="size-full" />
      ) : (
        <MemberFace shape={shape} color={hex} state="idle" motion={null} size={props.size} />
      )}
    </span>
  );
});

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
  const [initialState] = useState(state);
  const [stateChanged, setStateChanged] = useState(false);
  if (!stateChanged && state !== initialState) setStateChanged(true);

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
  const isNeutralMain = isNeutralMainFaceColor(props.color) && resolveFaceColorKey(props.color) !== "goat";
  const goatColor = drawGoatHead ? (isNeutralMain ? undefined : hex) : undefined;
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
            opacity: state === "sleeping" ? 0.68 : state === "connecting" ? 0.72 : 1,
          }}
        />
      ) : drawGoatHead ? (
        <StillGoatBotFace
          state={state}
          motion={motion}
          phaseDelayMs={phaseDelayMs}
          size={props.size}
          customColor={!isNeutralMain}
          className="size-full"
        />
      ) : (
        <MemberFace
          shape={props.shape}
          color={hex}
          state={state}
          motion={motion}
          size={props.size}
          phaseDelayMs={phaseDelayMs}
        />
      )}
      {state === "waiting" ? (
        <svg aria-hidden viewBox={GOAT_BOT_HEAD_VIEWBOX} className="pointer-events-none absolute inset-0 size-full!" overflow="visible" data-needs-you-dot="">
          <circle
            cx="20.2"
            cy="5.2"
            r="1.7"
            fill={NEEDS_YOU}
            stroke="var(--face-surface, var(--goat2-surface, #FFFFFF))"
            strokeWidth="0.8"
            className={stateChanged ? "g3d-needs-dot-enter" : undefined}
          />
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
  readonly connecting?: boolean;
  readonly title?: string;
  readonly seed?: string | null | undefined;
  readonly machineId?: string | null | undefined;
}) {
  const client = useOptionalHostClient();
  const hostConnection = useSyncExternalStore(
    client?.subscribe ?? noSubscribe,
    () => client?.getSnapshot().connection ?? "open",
  );
  const isConnecting = props.connecting ?? hostConnection === "connecting";
  const cardAt = props.card ? Date.parse(props.card.updatedAt) : Number.NaN;
  const queuedAt = props.card?.status === "queued" ? props.card.updatedAt : null;
  const readingUntil = queuedAt === null ? null : goatBotRowReadingUntil({ waitingCount: 0, latest: { at: queuedAt, author: "person" } });
  const readingEnded = useDeadlinePassed(readingUntil);
  const queuedReading = readingUntil !== null && !readingEnded;
  const input = botFaceInput(
    props.card,
    props.workers,
    props.waitingCount,
    (props.reading ?? false) || queuedReading,
    isConnecting,
  );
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
