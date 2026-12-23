// Every bot face on web and desktop: the still SVG (GoatBotFace, MemberFace), the needs-you dot, and a seat on the page's
// stage (faceStage.ts), where the one moving face draws the 3D engine's frames on a canvas over its still picture.
import type { GoatBotFaceInput } from "@goat2/client/runtime/goatBot/face";
import type { GoatBotFaceState } from "@goat2/client/bot-face-head";
import { goatBotRowReadingUntil } from "@goat2/client/runtime/goatBot/face";
import { FACE_MOTION_RANK } from "@goat2/client/bot-face-motion";
import { GOAT_BOT_HEAD_VIEWBOX, goatBotFaceLabel } from "@goat2/client/bot-face-head";
import { isNeutralMainFaceColor, normalizeBotAvatarCrop, resolveFaceColorHex, resolveFaceColorKey, SHAPES } from "@goat2/bot-face";
import { memo, useState, useSyncExternalStore } from "react";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { useBotAvatarSrc } from "../bot-home/botAvatarApi.ts";
import { GoatBotFace } from "../components/goatBot/GoatBotFace";
import "./botFace3d.css";
import { MemberFace } from "./MemberFace.tsx";
import { memberShapeId } from "./memberShapes.ts";
import { FLAT_MAX_PX } from "./StillFace.tsx";
import { cn } from "../lib/utils";
import { useDeadlinePassed } from "../hooks/useDeadline.ts";
import { useFaceSeat, useGoatBotFaceState } from "./useBotFace.ts";
import { botFaceInput } from "./faceShell.ts";
import type { Goat2SidebarCard } from "../sidebar/cardShell.ts";

const NEEDS_YOU = "var(--signal-needs, var(--goat2-accent-blue, #115EA6))";
const noSubscribe = () => () => {};

function cropBorderRadius(crop: string | null | undefined): string {
  const normalized = normalizeBotAvatarCrop(crop);
  if (normalized === "square") return "10%";
  if (normalized === "rounded") return "24%";
  return "9999px";
}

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
        <GoatBotFace state="idle" size={props.size} customColor={!neutral} className="size-full" />
      ) : (
        <MemberFace shape={shape} color={hex} state="idle" size={props.size} />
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
  /** The bot's id. It decides the order and timing of moves, so two bots do not move together. */
  readonly seed?: string | null | undefined;
  /** A large preview: it moves whenever it is seen, beside the page's one moving face. */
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
  const said = goatBotFaceLabel(state);
  const label = props.title ? (said ? `${props.title}, ${said}` : props.title) : said;
  const hex = resolveFaceColorHex(props.color);
  const drawGoatHead = props.shape === "goat" || (props.main && !Object.hasOwn(SHAPES, props.shape));
  const isNeutralMain = isNeutralMainFaceColor(props.color) && resolveFaceColorKey(props.color) !== "goat";
  const goatColor = drawGoatHead ? (isNeutralMain ? undefined : hex) : undefined;
  const seat = useFaceSeat(
    showCustomImage || props.size <= FLAT_MAX_PX
      ? null
      : {
          rig: drawGoatHead ? "goat" : memberShapeId(props.shape),
          color: drawGoatHead && isNeutralMain ? null : hex,
          seed,
          size: props.size,
          state,
          rank: FACE_MOTION_RANK[props.place],
          since: props.since ?? null,
          preview: props.alwaysAnimate === true,
        },
  );
  return (
    <span
      data-v1=""
      data-bot-face={state}
      data-bot-avatar-image={showCustomImage ? "true" : undefined}
      ref={seat}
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
        <GoatBotFace state={state} size={props.size} customColor={!isNeutralMain} className="size-full" />
      ) : (
        <MemberFace shape={props.shape} color={hex} state={state} size={props.size} />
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
